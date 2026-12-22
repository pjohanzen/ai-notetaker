//! Converts imported media files to AAC `.m4a` using macOS AVFoundation.

use std::path::Path;

use crate::contracts::{AppError, AppResult, BoxFuture};

pub(crate) fn convert_to_m4a<'a>(
    source: &'a Path,
    dest: &'a Path,
) -> BoxFuture<'a, AppResult<i64>> {
    let source = source.to_path_buf();
    let dest = dest.to_path_buf();
    Box::pin(async move {
        #[cfg(target_os = "macos")]
        {
            tokio::task::spawn_blocking(move || convert_macos(&source, &dest))
                .await
                .map_err(|error| {
                    AppError::Audio(format!("Audio conversion task failed: {error}"))
                })?
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = (source, dest);
            Err(AppError::Audio(
                "Audio import requires macOS AVFoundation.".into(),
            ))
        }
    })
}

#[cfg(target_os = "macos")]
fn convert_macos(source: &Path, dest: &Path) -> AppResult<i64> {
    use std::sync::{Arc, Mutex, mpsc};

    use block2::RcBlock;
    use objc2::rc::autoreleasepool;
    use objc2_av_foundation::{
        AVAsset, AVAssetExportPresetAppleM4A, AVAssetExportSession, AVAssetExportSessionStatus,
        AVAssetTrack, AVFileTypeAppleM4A, AVMediaTypeAudio, AVURLAsset,
        AVURLAssetPreferPreciseDurationAndTimingKey,
    };
    use objc2_core_media::CMTimeFlags;
    use objc2_foundation::{NSArray, NSDictionary, NSError, NSNumber, NSString, NSURL};

    if !source.exists() {
        return Err(AppError::NotFound(
            "The source audio file could not be found.".into(),
        ));
    }
    let source_str = source
        .to_str()
        .ok_or_else(|| AppError::InvalidInput("The source file path is not valid UTF-8.".into()))?;
    let dest_str = dest.to_str().ok_or_else(|| {
        AppError::InvalidInput("The destination file path is not valid UTF-8.".into())
    })?;
    if let Some(parent) = dest.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent).map_err(|error| {
            AppError::Storage(format!("Could not prepare output directory: {error}"))
        })?;
    }
    // AVAssetExportSession refuses to overwrite an existing output file.
    let _ = std::fs::remove_file(dest);

    struct PartialOutputGuard<'a> {
        path: &'a Path,
        keep: bool,
    }
    impl Drop for PartialOutputGuard<'_> {
        fn drop(&mut self) {
            if !self.keep {
                let _ = std::fs::remove_file(self.path);
            }
        }
    }
    let mut guard = PartialOutputGuard {
        path: dest,
        keep: false,
    };

    let result = autoreleasepool(|_| unsafe {
        let source_url = NSURL::fileURLWithPath(&NSString::from_str(source_str));
        let dest_url = NSURL::fileURLWithPath(&NSString::from_str(dest_str));

        let key = AVURLAssetPreferPreciseDurationAndTimingKey;
        let val = NSNumber::numberWithBool(true);
        let options = NSDictionary::from_slices(&[key], &[val.as_ref()]);
        let asset = AVURLAsset::URLAssetWithURL_options(&source_url, Some(&options));

        let audio_type = AVMediaTypeAudio.ok_or_else(|| {
            AppError::Audio("macOS audio media type constant is unavailable.".into())
        })?;
        let output_type = AVFileTypeAppleM4A.ok_or_else(|| {
            AppError::Audio("macOS M4A file type constant is unavailable.".into())
        })?;

        // Load audio tracks asynchronously so unreadable files and video-only files fail cleanly.
        let (tracks_tx, tracks_rx) = mpsc::channel::<Result<bool, String>>();
        let tracks_tx = Arc::new(Mutex::new(Some(tracks_tx)));
        let tracks_block_tx = tracks_tx.clone();
        let tracks_block = RcBlock::new(
            move |tracks: *mut NSArray<AVAssetTrack>, error: *mut NSError| {
                let outcome = if !error.is_null() {
                    Err((*error).localizedDescription().to_string())
                } else if tracks.is_null() {
                    Ok(false)
                } else {
                    Ok(!(*tracks).is_empty())
                };
                if let Ok(mut slot) = tracks_block_tx.lock()
                    && let Some(tx) = slot.take()
                {
                    let _ = tx.send(outcome);
                }
            },
        );
        asset.loadTracksWithMediaType_completionHandler(audio_type, &tracks_block);

        let has_audio = tracks_rx
            .recv()
            .map_err(|_| AppError::InvalidInput("macOS could not inspect this file.".into()))?
            .map_err(|msg| {
                AppError::InvalidInput(format!("macOS could not read this audio file: {msg}"))
            })?;
        if !has_audio {
            return Err(AppError::InvalidInput(
                "This file does not contain an audio track.".into(),
            ));
        }

        let duration = asset.duration();
        let duration_ms = if duration.flags.contains(CMTimeFlags::Valid)
            && !duration.flags.contains(CMTimeFlags::Indefinite)
        {
            let secs = duration.seconds();
            if secs.is_finite() && secs > 0.0 {
                (secs * 1_000.0).round() as i64
            } else {
                0
            }
        } else {
            0
        };

        let asset_ref: &AVAsset = asset.as_ref();
        let session = AVAssetExportSession::exportSessionWithAsset_presetName(
            asset_ref,
            AVAssetExportPresetAppleM4A,
        )
        .ok_or_else(|| {
            AppError::InvalidInput("macOS cannot convert this file to M4A audio.".into())
        })?;

        let supported = session.supportedFileTypes();
        let supports_m4a = supported.iter().any(|ft| ft.isEqualToString(output_type));
        if !supports_m4a {
            return Err(AppError::InvalidInput(
                "macOS cannot export this file as M4A audio.".into(),
            ));
        }

        session.setOutputURL(Some(&dest_url));
        session.setOutputFileType(Some(output_type));

        let (done_tx, done_rx) = mpsc::channel::<()>();
        let done_tx = Arc::new(Mutex::new(Some(done_tx)));
        let done_block_tx = done_tx.clone();
        let done_block = RcBlock::new(move || {
            if let Ok(mut slot) = done_block_tx.lock()
                && let Some(tx) = slot.take()
            {
                let _ = tx.send(());
            }
        });
        session.exportAsynchronouslyWithCompletionHandler(&done_block);

        done_rx
            .recv()
            .map_err(|_| AppError::Audio("Audio conversion did not finish cleanly.".into()))?;

        match session.status() {
            AVAssetExportSessionStatus::Completed => Ok(duration_ms),
            AVAssetExportSessionStatus::Cancelled => {
                Err(AppError::Audio("Audio conversion was cancelled.".into()))
            }
            AVAssetExportSessionStatus::Failed => {
                let detail = session
                    .error()
                    .map(|err| err.localizedDescription().to_string())
                    .unwrap_or_else(|| "unknown error".into());
                Err(AppError::InvalidInput(format!(
                    "Could not convert this file to M4A: {detail}"
                )))
            }
            _ => Err(AppError::Audio(
                "Audio conversion ended in an unexpected state.".into(),
            )),
        }
    });

    if result.is_ok() {
        guard.keep = true;
    }
    result
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;
    use std::process::Command;

    fn run_afconvert(args: &[&str], input: &Path, output: &Path) {
        let status = Command::new("/usr/bin/afconvert")
            .args(args)
            .arg(input)
            .arg(output)
            .status()
            .expect("afconvert should be available on macOS");
        assert!(status.success(), "afconvert failed for args {args:?}");
    }

    fn write_silent_wav(path: &Path, duration_sec: u32) {
        let sample_rate: u32 = 16_000;
        let channels: u16 = 1;
        let bits_per_sample: u16 = 16;
        let num_samples = sample_rate * duration_sec;
        let data_len = num_samples * u32::from(channels) * u32::from(bits_per_sample / 8);
        let byte_rate = sample_rate * u32::from(channels) * u32::from(bits_per_sample / 8);
        let block_align = channels * (bits_per_sample / 8);

        let mut buf = Vec::with_capacity(44 + data_len as usize);
        buf.extend_from_slice(b"RIFF");
        buf.extend_from_slice(&(36 + data_len).to_le_bytes());
        buf.extend_from_slice(b"WAVEfmt ");
        buf.extend_from_slice(&16u32.to_le_bytes());
        buf.extend_from_slice(&1u16.to_le_bytes()); // PCM
        buf.extend_from_slice(&channels.to_le_bytes());
        buf.extend_from_slice(&sample_rate.to_le_bytes());
        buf.extend_from_slice(&byte_rate.to_le_bytes());
        buf.extend_from_slice(&block_align.to_le_bytes());
        buf.extend_from_slice(&bits_per_sample.to_le_bytes());
        buf.extend_from_slice(b"data");
        buf.extend_from_slice(&data_len.to_le_bytes());
        buf.resize(44 + data_len as usize, 0);
        std::fs::write(path, buf).unwrap();
    }

    /// Minimal valid MPEG-1 Layer III (44.1 kHz, mono, 128 kbps, no CRC) silent frames.
    /// Frame size = floor(144 * 128000 / 44100) + padding = 417 bytes.
    fn write_silent_mp3(path: &Path, frames: usize) {
        let header: [u8; 4] = [0xFF, 0xFB, 0x90, 0xC4];
        let mut buf = Vec::with_capacity(frames * 417);
        for _ in 0..frames {
            buf.extend_from_slice(&header);
            buf.resize(buf.len() + 413, 0);
        }
        std::fs::write(path, buf).unwrap();
    }

    #[tokio::test]
    async fn converts_wav_m4a_mp4_and_mp3_to_m4a() {
        let dir = tempfile::tempdir().unwrap();
        let wav = dir.path().join("in.wav");
        let m4a = dir.path().join("in.m4a");
        let mp4 = dir.path().join("in.mp4");
        let mp3 = dir.path().join("in.mp3");

        write_silent_wav(&wav, 1);
        run_afconvert(&["-f", "m4af", "-d", "aac"], &wav, &m4a);
        run_afconvert(&["-f", "mp4f", "-d", "aac"], &wav, &mp4);
        write_silent_mp3(&mp3, 40);

        for (label, input) in [("wav", &wav), ("m4a", &m4a), ("mp4", &mp4), ("mp3", &mp3)] {
            let dest = dir.path().join(format!("out-{label}.m4a"));
            let duration_ms = convert_to_m4a(input, &dest).await.unwrap();
            assert!(dest.exists(), "{label} output missing");
            assert!(
                std::fs::metadata(&dest).unwrap().len() > 0,
                "{label} output empty"
            );
            assert!(duration_ms > 0, "{label} duration was {duration_ms}");
        }
    }

    #[tokio::test]
    async fn unreadable_file_is_invalid_input_and_leaves_no_output() {
        let dir = tempfile::tempdir().unwrap();
        let bad = dir.path().join("corrupt.mp3");
        let dest = dir.path().join("out.m4a");
        std::fs::write(&bad, b"this is definitely not audio").unwrap();

        let err = convert_to_m4a(&bad, &dest).await.unwrap_err();
        assert!(matches!(err, AppError::InvalidInput(_)));
        assert!(!dest.exists());
    }
}
