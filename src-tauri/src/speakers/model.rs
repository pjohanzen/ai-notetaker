//! Core ML WeSpeaker ResNet34 runner for the model helper process.

use crate::{
    contracts::{AppError, AppResult},
    helper::Handler,
};

use super::{
    EMBEDDING_DIM, MASK_FRAMES, VoiceRequest, WINDOW_SAMPLES, average_and_normalize,
    encode_embedding,
};

/// Describes one 10 s window to feed into the Core ML model.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Window {
    /// Repeat `samples` from start until the 10 s window is filled.
    Tiled,
    /// Use `samples[start..start + WINDOW_SAMPLES]` verbatim.
    Slice { start: usize },
}

/// Plans 10 s windows over `total_len` samples.
/// Short clips (< 10 s) must be repeated to fill the window because padding with zeros
/// produced wrong-person matches at 0.93.
pub(crate) fn plan_windows(total_len: usize) -> AppResult<Vec<Window>> {
    if total_len == 0 {
        return Err(AppError::LocalModel("Audio clip is empty.".into()));
    }
    if total_len < WINDOW_SAMPLES {
        return Ok(vec![Window::Tiled]);
    }
    let mut windows = Vec::new();
    let mut start = 0;
    while start + WINDOW_SAMPLES <= total_len {
        windows.push(Window::Slice { start });
        start += WINDOW_SAMPLES;
    }
    // Cover a trailing remainder with a full trailing 10 s slice instead of tiling a tiny tail.
    if start < total_len {
        windows.push(Window::Slice {
            start: total_len - WINDOW_SAMPLES,
        });
    }
    Ok(windows)
}

/// Fills row 0 of the `[3, WINDOW_SAMPLES]` waveform buffer, respecting strides.
/// Rows 1 and 2 are left zero.
pub(crate) fn fill_window_into(
    samples: &[f32],
    window: Window,
    dst: &mut [f32],
    row_stride: usize,
    col_stride: usize,
) -> AppResult<()> {
    if samples.is_empty() {
        return Err(AppError::LocalModel("Audio clip is empty.".into()));
    }
    // Zero the entire buffer first so rows 1 and 2 (and any padding) stay clean.
    dst.fill(0.0);
    let max_idx = 0_usize
        .checked_add(
            (WINDOW_SAMPLES - 1)
                .checked_mul(col_stride)
                .ok_or_else(|| AppError::LocalModel("Waveform stride overflow.".into()))?,
        )
        .ok_or_else(|| AppError::LocalModel("Waveform index overflow.".into()))?;
    if max_idx >= dst.len() || row_stride > dst.len() {
        return Err(AppError::LocalModel(
            "Waveform buffer is smaller than expected.".into(),
        ));
    }

    match window {
        Window::Tiled => {
            for i in 0..WINDOW_SAMPLES {
                let sample = samples[i % samples.len()];
                if !sample.is_finite() {
                    return Err(AppError::LocalModel(
                        "Audio clip contains non-finite samples.".into(),
                    ));
                }
                dst[i * col_stride] = sample;
            }
        }
        Window::Slice { start } => {
            let end = start
                .checked_add(WINDOW_SAMPLES)
                .filter(|&e| e <= samples.len())
                .ok_or_else(|| AppError::LocalModel("Audio window is out of bounds.".into()))?;
            for (i, &sample) in samples[start..end].iter().enumerate() {
                if !sample.is_finite() {
                    return Err(AppError::LocalModel(
                        "Audio clip contains non-finite samples.".into(),
                    ));
                }
                dst[i * col_stride] = sample;
            }
        }
    }
    Ok(())
}

/// Fills row 0 of the `[3, MASK_FRAMES]` mask buffer with ones, leaving rows 1 and 2 zero.
/// Row 0 is always all ones, including for tiled short clips.
pub(crate) fn fill_mask_row0(dst: &mut [f32], col_stride: usize) -> AppResult<()> {
    dst.fill(0.0);
    let max_idx = (MASK_FRAMES - 1)
        .checked_mul(col_stride)
        .ok_or_else(|| AppError::LocalModel("Mask stride overflow.".into()))?;
    if max_idx >= dst.len() {
        return Err(AppError::LocalModel(
            "Mask buffer is smaller than expected.".into(),
        ));
    }
    for i in 0..MASK_FRAMES {
        dst[i * col_stride] = 1.0;
    }
    Ok(())
}

/// IEEE 754 binary16 to binary32 conversion without an extra crate.
pub(crate) fn f16_to_f32(bits: u16) -> f32 {
    let sign = u32::from((bits >> 15) & 1);
    let exp = u32::from((bits >> 10) & 0x1f);
    let frac = u32::from(bits & 0x03ff);

    let f32_bits = if exp == 0 {
        if frac == 0 {
            sign << 31
        } else {
            // Subnormal: shift left until the implicit leading 1 reaches bit 10.
            let mut shift = 0_u32;
            let mut mant = frac;
            while (mant & 0x0400) == 0 {
                mant <<= 1;
                shift += 1;
            }
            let mant = mant & 0x03ff;
            let new_exp = 127 - 15 + 1 - shift;
            (sign << 31) | (new_exp << 23) | (mant << 13)
        }
    } else if exp == 0x1f {
        if frac == 0 {
            (sign << 31) | 0x7f80_0000
        } else {
            (sign << 31) | 0x7fc0_0000 | (frac << 13)
        }
    } else {
        let new_exp = exp + (127 - 15);
        (sign << 31) | (new_exp << 23) | (frac << 13)
    };
    f32::from_bits(f32_bits)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ScalarType {
    Float32,
    Float16,
    Float64,
}

/// Decodes row 0 of a `[>=1, cols]` Core ML output array respecting element type and column stride.
pub(crate) fn decode_row0(
    bytes: &[u8],
    scalar: ScalarType,
    col_stride: usize,
    cols: usize,
) -> AppResult<Vec<f32>> {
    let elem_bytes = match scalar {
        ScalarType::Float32 => 4,
        ScalarType::Float16 => 2,
        ScalarType::Float64 => 8,
    };
    let mut out = Vec::with_capacity(cols);
    for col in 0..cols {
        let offset = col
            .checked_mul(col_stride)
            .and_then(|idx| idx.checked_mul(elem_bytes))
            .ok_or_else(|| AppError::LocalModel("Embedding output stride overflow.".into()))?;
        let end = offset
            .checked_add(elem_bytes)
            .filter(|&e| e <= bytes.len())
            .ok_or_else(|| AppError::LocalModel("Embedding output is truncated.".into()))?;
        let value = match scalar {
            ScalarType::Float32 => {
                let raw: [u8; 4] = bytes[offset..end]
                    .try_into()
                    .map_err(|_| AppError::LocalModel("Bad float32 slice.".into()))?;
                f32::from_ne_bytes(raw)
            }
            ScalarType::Float16 => {
                let raw: [u8; 2] = bytes[offset..end]
                    .try_into()
                    .map_err(|_| AppError::LocalModel("Bad float16 slice.".into()))?;
                f16_to_f32(u16::from_ne_bytes(raw))
            }
            ScalarType::Float64 => {
                let raw: [u8; 8] = bytes[offset..end]
                    .try_into()
                    .map_err(|_| AppError::LocalModel("Bad float64 slice.".into()))?;
                f64::from_ne_bytes(raw) as f32
            }
        };
        if !value.is_finite() {
            return Err(AppError::LocalModel(
                "Voice model returned a non-finite embedding.".into(),
            ));
        }
        out.push(value);
    }
    Ok(out)
}

#[cfg(target_os = "macos")]
pub(crate) fn helper_handler() -> Handler {
    let mut cache: Option<(String, macos::VoiceModel)> = None;
    Box::new(move |json, samples| {
        let request: VoiceRequest = serde_json::from_slice(json)
            .map_err(|error| AppError::LocalModel(format!("Invalid voice request: {error}")))?;
        if request.model_path.trim().is_empty() {
            return Err(AppError::LocalModel("Missing voice model path.".into()));
        }
        let needs_load = cache
            .as_ref()
            .is_none_or(|(path, _)| path != &request.model_path);
        if needs_load {
            let loaded = macos::VoiceModel::load(&request.model_path)?;
            cache = Some((request.model_path.clone(), loaded));
        }
        let (_, model) = cache
            .as_ref()
            .ok_or_else(|| AppError::LocalModel("Voice model was not loaded.".into()))?;
        let embedding = model.embed(samples)?;
        Ok(encode_embedding(&embedding))
    })
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn helper_handler() -> Handler {
    Box::new(|_, _| {
        Err(AppError::LocalModel(
            "Voice recognition requires macOS Core ML.".into(),
        ))
    })
}

#[cfg(target_os = "macos")]
mod macos {
    use std::cell::Cell;
    use std::ffi::c_void;
    use std::path::Path;
    use std::ptr::NonNull;
    use std::slice;

    use block2::StackBlock;
    use objc2::rc::{Retained, autoreleasepool};
    use objc2::runtime::{AnyObject, ProtocolObject};
    use objc2::{AnyThread, msg_send};
    use objc2_core_ml::{
        MLComputeUnits, MLDictionaryFeatureProvider, MLFeatureProvider, MLFeatureValue, MLModel,
        MLModelConfiguration, MLMultiArray, MLMultiArrayDataType,
    };
    use objc2_foundation::{NSArray, NSDictionary, NSError, NSNumber, NSString, NSURL};

    use super::*;
    use crate::speakers::normalize;

    const BATCH_SIZE: isize = 3;

    pub(super) struct VoiceModel {
        model: Retained<MLModel>,
    }

    impl VoiceModel {
        pub(super) fn load(model_path: &str) -> AppResult<Self> {
            let path = Path::new(model_path);
            if !path.is_dir() {
                return Err(AppError::LocalModel(
                    "Voice model folder is missing or invalid.".into(),
                ));
            }
            autoreleasepool(|_| {
                let ns_path = NSString::from_str(model_path);
                let url = NSURL::fileURLWithPath_isDirectory(&ns_path, true);
                // SAFETY: Standard Core ML configuration init and compute units setter.
                let config = unsafe {
                    let config = MLModelConfiguration::new();
                    config.setComputeUnits(MLComputeUnits::CPUAndNeuralEngine);
                    config
                };
                // SAFETY: Valid URL and configuration; errors are returned as NSError.
                let model =
                    unsafe { MLModel::modelWithContentsOfURL_configuration_error(&url, &config) }
                        .map_err(|error| {
                        AppError::LocalModel(format!(
                            "Could not load voice model: {}",
                            ns_error_message(&error)
                        ))
                    })?;
                Ok(Self { model })
            })
        }

        pub(super) fn embed(&self, samples: &[f32]) -> AppResult<Vec<f32>> {
            let windows = plan_windows(samples.len())?;
            let mut results = Vec::with_capacity(windows.len());
            for window in windows {
                let mut vec = autoreleasepool(|_| self.embed_window(samples, window))?;
                normalize(&mut vec)?;
                results.push((vec, 1.0));
            }
            if results.len() == 1 {
                Ok(results.remove(0).0)
            } else {
                average_and_normalize(&results)
            }
        }

        fn embed_window(&self, samples: &[f32], window: Window) -> AppResult<Vec<f32>> {
            let waveform = make_f32_array(BATCH_SIZE, WINDOW_SAMPLES as isize)?;
            let mask = make_f32_array(BATCH_SIZE, MASK_FRAMES as isize)?;

            let fill_err: Cell<Option<AppError>> = Cell::new(None);
            let wave_block = StackBlock::new(
                |ptr: NonNull<c_void>, size: isize, strides_ptr: NonNull<NSArray<NSNumber>>| {
                    let result = (|| -> AppResult<()> {
                        let len = usize::try_from(size).map_err(|_| {
                            AppError::LocalModel("Negative waveform buffer size.".into())
                        })? / size_of::<f32>();
                        // SAFETY: Core ML guarantees `ptr` is valid for `size` bytes within this block.
                        let dst =
                            unsafe { slice::from_raw_parts_mut(ptr.as_ptr().cast::<f32>(), len) };
                        // SAFETY: `strides_ptr` is valid for the duration of this block.
                        let strides = unsafe { strides_ptr.as_ref() };
                        let (row_stride, col_stride) = read_2d_strides(strides)?;
                        fill_window_into(samples, window, dst, row_stride, col_stride)
                    })();
                    if let Err(err) = result {
                        fill_err.set(Some(err));
                    }
                },
            );
            // SAFETY: Block is invoked synchronously before returning.
            unsafe { waveform.getMutableBytesWithHandler(&wave_block) };
            if let Some(err) = fill_err.take() {
                return Err(err);
            }

            let mask_err: Cell<Option<AppError>> = Cell::new(None);
            let mask_block = StackBlock::new(
                |ptr: NonNull<c_void>, size: isize, strides_ptr: NonNull<NSArray<NSNumber>>| {
                    let result = (|| -> AppResult<()> {
                        let len = usize::try_from(size).map_err(|_| {
                            AppError::LocalModel("Negative mask buffer size.".into())
                        })? / size_of::<f32>();
                        // SAFETY: Core ML guarantees `ptr` is valid for `size` bytes within this block.
                        let dst =
                            unsafe { slice::from_raw_parts_mut(ptr.as_ptr().cast::<f32>(), len) };
                        // SAFETY: `strides_ptr` is valid for the duration of this block.
                        let strides = unsafe { strides_ptr.as_ref() };
                        let (_, col_stride) = read_2d_strides(strides)?;
                        fill_mask_row0(dst, col_stride)
                    })();
                    if let Err(err) = result {
                        mask_err.set(Some(err));
                    }
                },
            );
            // SAFETY: Block is invoked synchronously before returning.
            unsafe { mask.getMutableBytesWithHandler(&mask_block) };
            if let Some(err) = mask_err.take() {
                return Err(err);
            }

            let k_waveform = NSString::from_str("waveform");
            let k_mask = NSString::from_str("mask");
            // SAFETY: Valid MLMultiArray instances.
            let v_waveform = unsafe { MLFeatureValue::featureValueWithMultiArray(&waveform) };
            // SAFETY: Valid MLMultiArray instances.
            let v_mask = unsafe { MLFeatureValue::featureValueWithMultiArray(&mask) };

            let dict = NSDictionary::<NSString, AnyObject>::from_slices(
                &[&*k_waveform, &*k_mask],
                &[&*v_waveform as &AnyObject, &*v_mask as &AnyObject],
            );
            // SAFETY: Dictionary maps NSString keys to MLFeatureValue objects.
            let input = unsafe {
                MLDictionaryFeatureProvider::initWithDictionary_error(
                    MLDictionaryFeatureProvider::alloc(),
                    &dict,
                )
            }
            .map_err(|error| {
                AppError::LocalModel(format!(
                    "Could not prepare voice model inputs: {}",
                    ns_error_message(&error)
                ))
            })?;

            let input_provider = ProtocolObject::<dyn MLFeatureProvider>::from_ref(&*input);
            // SAFETY: Valid feature provider for the loaded model.
            let output = unsafe { self.model.predictionFromFeatures_error(input_provider) }
                .map_err(|error| {
                    AppError::LocalModel(format!(
                        "Voice model inference failed: {}",
                        ns_error_message(&error)
                    ))
                })?;

            let out_key = NSString::from_str("embedding");
            // SAFETY: Valid NSString key on the returned provider.
            let feature = unsafe { output.featureValueForName(&out_key) }.ok_or_else(|| {
                AppError::LocalModel("Voice model output is missing 'embedding'.".into())
            })?;
            // SAFETY: Valid MLFeatureValue.
            let array = unsafe { feature.multiArrayValue() }.ok_or_else(|| {
                AppError::LocalModel("Voice model output 'embedding' is not a multi-array.".into())
            })?;

            read_embedding_array(&array)
        }
    }

    fn make_f32_array(rows: isize, cols: isize) -> AppResult<Retained<MLMultiArray>> {
        let shape = NSArray::from_retained_slice(&[
            NSNumber::numberWithInteger(rows),
            NSNumber::numberWithInteger(cols),
        ]);
        // SAFETY: Valid 2D positive shape and float32 data type.
        unsafe {
            MLMultiArray::initWithShape_dataType_error(
                MLMultiArray::alloc(),
                &shape,
                MLMultiArrayDataType::Float32,
            )
        }
        .map_err(|error| {
            AppError::LocalModel(format!(
                "Could not allocate Core ML array: {}",
                ns_error_message(&error)
            ))
        })
    }

    fn read_2d_strides(strides: &NSArray<NSNumber>) -> AppResult<(usize, usize)> {
        if strides.count() != 2 {
            return Err(AppError::LocalModel(format!(
                "Expected 2D Core ML array strides, got {}.",
                strides.count()
            )));
        }
        let r = strides.objectAtIndex(0).integerValue();
        let c = strides.objectAtIndex(1).integerValue();
        let r = usize::try_from(r)
            .map_err(|_| AppError::LocalModel("Invalid row stride from Core ML.".into()))?;
        let c = usize::try_from(c)
            .map_err(|_| AppError::LocalModel("Invalid column stride from Core ML.".into()))?;
        Ok((r, c))
    }

    fn read_embedding_array(array: &MLMultiArray) -> AppResult<Vec<f32>> {
        // SAFETY: Valid MLMultiArray properties.
        let (shape, strides, data_type) =
            unsafe { (array.shape(), array.strides(), array.dataType()) };
        if shape.count() != 2 {
            return Err(AppError::LocalModel(format!(
                "Expected 2D embedding output, got {}D.",
                shape.count()
            )));
        }
        let rows = shape.objectAtIndex(0).integerValue();
        let cols = shape.objectAtIndex(1).integerValue();
        if rows < 1 || cols != EMBEDDING_DIM as isize {
            return Err(AppError::LocalModel(format!(
                "Unexpected embedding shape [{rows}, {cols}]."
            )));
        }
        let (_, col_stride) = read_2d_strides(&strides)?;
        let scalar = match data_type {
            MLMultiArrayDataType::Float32 => ScalarType::Float32,
            MLMultiArrayDataType::Float16 => ScalarType::Float16,
            MLMultiArrayDataType::Double => ScalarType::Float64,
            other => {
                return Err(AppError::LocalModel(format!(
                    "Unsupported embedding data type: {}.",
                    other.0
                )));
            }
        };

        let decoded: Cell<Option<AppResult<Vec<f32>>>> = Cell::new(None);
        let read_block = StackBlock::new(|ptr: NonNull<c_void>, size: isize| {
            let result = (|| -> AppResult<Vec<f32>> {
                let len = usize::try_from(size)
                    .map_err(|_| AppError::LocalModel("Negative embedding buffer size.".into()))?;
                // SAFETY: Core ML guarantees `ptr` is valid for `size` bytes within this block.
                let bytes = unsafe { slice::from_raw_parts(ptr.as_ptr().cast::<u8>(), len) };
                decode_row0(bytes, scalar, col_stride, EMBEDDING_DIM)
            })();
            decoded.set(Some(result));
        });
        // SAFETY: Block runs synchronously before returning.
        unsafe { array.getBytesWithHandler(&read_block) };
        decoded.take().unwrap_or_else(|| {
            Err(AppError::LocalModel(
                "Core ML did not return embedding bytes.".into(),
            ))
        })
    }

    fn ns_error_message(error: &NSError) -> String {
        // SAFETY: `localizedDescription` always returns a valid NSString.
        let desc: Retained<NSString> = unsafe { msg_send![error, localizedDescription] };
        desc.to_string()
    }
}
