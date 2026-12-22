//! Speaker names and local voiceprints. Owned by `voiceprints`.
//!
//! The public signatures below are the contract.

mod analyze;
mod grouping;
mod model;
mod store;

#[cfg(test)]
mod tests;

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::{
    contracts::{AppError, AppResult},
    helper::{Handler, ModelHelper},
    storage::Store,
};

pub(crate) const EMBEDDING_DIM: usize = 256;
pub(crate) const WINDOW_SAMPLES: usize = 160_000;
pub(crate) const MASK_FRAMES: usize = 589;
pub(crate) const MAX_VOICEPRINTS_PER_SPEAKER: i64 = 10;
/// Stored in `embedding_model` so vectors from different model versions never mix.
pub(crate) const VOICE_EMBEDDING_MODEL: &str = "wespeaker_v2";

#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct VoiceRequest {
    pub model_path: String,
}

/// Computes one voice embedding per speaker label on the `others` track of a finished
/// recording and compares each with stored voiceprints. Segments that were never diarized
/// (all labelled "Others") are first split into "Speaker N" by voice. Never changes a label
/// a person confirmed or dismissed. Blocking.
pub fn analyze_meeting(
    store: &Store,
    helper: &ModelHelper,
    model_path: &Path,
    meeting_id: &str,
) -> AppResult<()> {
    let model_path_str = model_path
        .to_str()
        .ok_or_else(|| AppError::LocalModel("Voice model path is not valid UTF-8.".into()))?;
    let mut embedder = analyze::HelperEmbedder {
        helper,
        model_path: model_path_str.to_owned(),
    };
    analyze::analyze_meeting_with_embedder(store, &mut embedder, VOICE_EMBEDDING_MODEL, meeting_id)
}

/// Runs in the helper process and owns the Core ML model.
pub(crate) fn helper_handler() -> Handler {
    model::helper_handler()
}

pub(crate) fn normalize(vec: &mut [f32]) -> AppResult<()> {
    if vec.is_empty() {
        return Err(AppError::LocalModel(
            "Voice model returned an empty embedding.".into(),
        ));
    }
    let mut sum_sq = 0.0_f64;
    for &value in vec.iter() {
        if !value.is_finite() {
            return Err(AppError::LocalModel(
                "Voice model returned a non-finite embedding.".into(),
            ));
        }
        let v = f64::from(value);
        sum_sq += v * v;
    }
    let norm = sum_sq.sqrt();
    if norm <= 0.0 || !norm.is_finite() {
        return Err(AppError::LocalModel(
            "Voice model returned a zero embedding.".into(),
        ));
    }
    for value in vec.iter_mut() {
        *value = (f64::from(*value) / norm) as f32;
    }
    Ok(())
}

pub(crate) fn cosine(a: &[f32], b: &[f32]) -> f32 {
    if a.len() != b.len() || a.is_empty() {
        return 0.0;
    }
    let (mut dot, mut na, mut nb) = (0.0_f64, 0.0_f64, 0.0_f64);
    for (&x, &y) in a.iter().zip(b.iter()) {
        let xf = f64::from(x);
        let yf = f64::from(y);
        dot += xf * yf;
        na += xf * xf;
        nb += yf * yf;
    }
    let denom = (na * nb).sqrt();
    if denom <= 0.0 || !denom.is_finite() {
        return 0.0;
    }
    (dot / denom).clamp(-1.0, 1.0) as f32
}

pub(crate) fn encode_embedding(vec: &[f32]) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(vec.len() * 4);
    for &value in vec {
        bytes.extend_from_slice(&value.to_le_bytes());
    }
    bytes
}

pub(crate) fn decode_embedding(bytes: &[u8]) -> Option<Vec<f32>> {
    if bytes.len() != EMBEDDING_DIM * 4 {
        return None;
    }
    let mut vec = Vec::with_capacity(EMBEDDING_DIM);
    for chunk in bytes.as_chunks::<4>().0 {
        let value = f32::from_le_bytes(*chunk);
        if !value.is_finite() {
            return None;
        }
        vec.push(value);
    }
    Some(vec)
}

pub(crate) fn average_and_normalize(weighted: &[(Vec<f32>, f64)]) -> AppResult<Vec<f32>> {
    if weighted.is_empty() {
        return Err(AppError::LocalModel("No embeddings to average.".into()));
    }
    let dim = weighted[0].0.len();
    if dim == 0 {
        return Err(AppError::LocalModel("Empty embedding dimension.".into()));
    }
    let mut acc = vec![0.0_f64; dim];
    for (vec, weight) in weighted {
        if vec.len() != dim || !weight.is_finite() || *weight <= 0.0 {
            continue;
        }
        for (sum, &v) in acc.iter_mut().zip(vec.iter()) {
            if !v.is_finite() {
                return Err(AppError::LocalModel(
                    "Voice model returned a non-finite embedding.".into(),
                ));
            }
            *sum += f64::from(v) * *weight;
        }
    }
    let mut out: Vec<f32> = acc.into_iter().map(|v| v as f32).collect();
    normalize(&mut out)?;
    Ok(out)
}
