//! Embedding HTTP clients (`openai_compatible` and `ollama`) and pending-chunk batching.

use std::time::Duration;

use reqwest::header::{AUTHORIZATION, CONTENT_TYPE, HeaderValue};
use reqwest::{StatusCode, Url};
use serde::{Deserialize, Serialize};

use crate::contracts::{
    ApiKey, AppError, AppResult, BoxFuture, EmbeddingProvider, EmbeddingProviderKind,
    EmbeddingRequest,
};
use crate::privacy;
use crate::storage::Store;

use super::{ChunkEmbeddingWrite, EmbeddingConfig};

const DEFAULT_OPENAI_BASE: &str = "https://api.openai.com/v1";
const DEFAULT_OLLAMA_BASE: &str = "http://127.0.0.1:11434";
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(60);
const EMBED_BATCH_SIZE: usize = 32;

pub(super) fn embedding_provider(
    kind: EmbeddingProviderKind,
) -> AppResult<Box<dyn EmbeddingProvider>> {
    if kind == EmbeddingProviderKind::None {
        return Err(AppError::InvalidInput(
            "Semantic search is off. Choose an embedding provider in Settings.".into(),
        ));
    }
    let client = build_http_client()?;
    Ok(Box::new(HttpEmbeddingProvider { kind, client }))
}

struct HttpEmbeddingProvider {
    kind: EmbeddingProviderKind,
    client: reqwest::Client,
}

impl EmbeddingProvider for HttpEmbeddingProvider {
    fn embed<'a>(&'a self, request: EmbeddingRequest) -> BoxFuture<'a, AppResult<Vec<Vec<f32>>>> {
        Box::pin(execute(&self.client, self.kind, request))
    }
}

fn build_http_client() -> AppResult<reqwest::Client> {
    // Best-effort install so standalone tests work outside `lib::run`.
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    privacy::http_client()
        .connect_timeout(CONNECT_TIMEOUT)
        .timeout(REQUEST_TIMEOUT)
        .build()
        .map_err(|e| AppError::Network(format!("Could not initialize HTTP client: {e}")))
}

fn provider_name(kind: EmbeddingProviderKind) -> &'static str {
    match kind {
        EmbeddingProviderKind::OpenaiCompatible => "OpenAI-compatible embeddings server",
        EmbeddingProviderKind::Ollama => "Ollama",
        EmbeddingProviderKind::None => "Embeddings",
    }
}

fn normalized_base(base_url: Option<&str>, default_base: &str) -> AppResult<Url> {
    let raw = base_url
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(default_base)
        .trim_end_matches('/');

    let url = Url::parse(raw).map_err(|_| {
        AppError::InvalidInput("The configured embedding endpoint URL is not valid.".into())
    })?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err(AppError::InvalidInput(
            "The configured embedding endpoint URL must use http:// or https://.".into(),
        ));
    }
    Ok(url)
}

pub(super) fn build_endpoint(
    kind: EmbeddingProviderKind,
    base_url: Option<&str>,
) -> AppResult<String> {
    match kind {
        EmbeddingProviderKind::OpenaiCompatible => {
            let mut url = normalized_base(base_url, DEFAULT_OPENAI_BASE)?;
            let path = url.path().trim_end_matches('/');
            let new_path = if path.is_empty() {
                "/v1/embeddings".to_owned()
            } else if path.ends_with("/embeddings") {
                path.to_owned()
            } else {
                format!("{path}/embeddings")
            };
            url.set_path(&new_path);
            Ok(url.into())
        }
        EmbeddingProviderKind::Ollama => {
            let mut url = normalized_base(base_url, DEFAULT_OLLAMA_BASE)?;
            let path = url.path().trim_end_matches('/');
            let new_path = if path.ends_with("/api/embed") {
                path.to_owned()
            } else {
                format!("{path}/api/embed")
            };
            url.set_path(&new_path);
            Ok(url.into())
        }
        EmbeddingProviderKind::None => {
            Err(AppError::InvalidInput("Semantic search is off.".into()))
        }
    }
}

fn non_empty_key(api_key: Option<&ApiKey>) -> Option<&str> {
    api_key.map(|k| k.expose().trim()).filter(|s| !s.is_empty())
}

fn header_value(value: &str, label: &str) -> AppResult<HeaderValue> {
    HeaderValue::from_str(value).map_err(|_| {
        AppError::InvalidInput(format!(
            "The {label} contains invalid characters for an HTTP header."
        ))
    })
}

fn map_network_error(name: &str, err: reqwest::Error) -> AppError {
    if err.is_timeout() {
        AppError::Network(format!(
            "{name} request timed out. Check your connection or server and try again."
        ))
    } else if err.is_connect() {
        AppError::Network(format!(
            "Could not connect to {name}. Check the endpoint URL and your connection."
        ))
    } else {
        AppError::Network(format!("{name} network error: {}", err.without_url()))
    }
}

/// Never echoes response bodies or API keys so secrets cannot leak into errors.
fn map_http_error(kind: EmbeddingProviderKind, status: StatusCode) -> AppError {
    let name = provider_name(kind);
    let code = status.as_u16();
    let message = match code {
        401 | 403 => {
            if kind == EmbeddingProviderKind::Ollama {
                format!("{name} rejected the request (HTTP {code}). Check server access settings.")
            } else {
                format!(
                    "{name} rejected authentication (HTTP {code}). Check or add your embeddings API key in Settings."
                )
            }
        }
        404 => format!(
            "{name} returned HTTP 404. Check the endpoint URL and that the selected embedding model exists."
        ),
        400 => format!(
            "{name} rejected the request (HTTP 400). Check the embedding model name and parameters."
        ),
        429 => format!("{name} rate limit reached (HTTP 429). Wait a moment and try again."),
        500..=599 => format!("{name} had a server error (HTTP {code}). Try again shortly."),
        _ => format!("{name} returned HTTP {code}."),
    };
    AppError::Network(message)
}

#[derive(Serialize)]
struct EmbedRequestBody<'a> {
    model: &'a str,
    input: &'a [String],
}

#[derive(Deserialize)]
struct OpenAiEmbedResponse {
    data: Vec<OpenAiEmbedItem>,
}

#[derive(Deserialize)]
struct OpenAiEmbedItem {
    index: usize,
    embedding: Vec<f32>,
}

#[derive(Deserialize)]
struct OllamaEmbedResponse {
    embeddings: Vec<Vec<f32>>,
}

async fn execute(
    client: &reqwest::Client,
    kind: EmbeddingProviderKind,
    request: EmbeddingRequest,
) -> AppResult<Vec<Vec<f32>>> {
    let model = request.model.trim();
    if model.is_empty() {
        return Err(AppError::InvalidInput(
            "Choose an embedding model in Settings.".into(),
        ));
    }
    if request.inputs.is_empty() {
        return Ok(Vec::new());
    }

    let endpoint = build_endpoint(kind, request.base_url.as_deref())?;
    let name = provider_name(kind);
    let body = EmbedRequestBody {
        model,
        input: &request.inputs,
    };

    let mut builder = client
        .post(&endpoint)
        .header(CONTENT_TYPE, "application/json")
        .json(&body);
    if kind == EmbeddingProviderKind::OpenaiCompatible
        && let Some(key) = non_empty_key(request.api_key.as_ref())
    {
        let auth_hdr = header_value(&format!("Bearer {key}"), "embeddings API key")?;
        builder = builder.header(AUTHORIZATION, auth_hdr);
    }

    let response = builder
        .send()
        .await
        .map_err(|e| map_network_error(name, e))?;
    let status = response.status();
    let text = response
        .text()
        .await
        .map_err(|e| map_network_error(name, e))?;

    if !status.is_success() {
        return Err(map_http_error(kind, status));
    }

    let expected_count = request.inputs.len();
    match kind {
        EmbeddingProviderKind::OpenaiCompatible => parse_openai_embeddings(&text, expected_count),
        EmbeddingProviderKind::Ollama => parse_ollama_embeddings(&text, expected_count),
        EmbeddingProviderKind::None => {
            Err(AppError::InvalidInput("Semantic search is off.".into()))
        }
    }
}

fn parse_openai_embeddings(body: &str, expected_count: usize) -> AppResult<Vec<Vec<f32>>> {
    let parsed: OpenAiEmbedResponse = serde_json::from_str(body).map_err(|_| {
        AppError::Network(
            "OpenAI-compatible embeddings server returned an unexpected response format.".into(),
        )
    })?;
    if parsed.data.len() != expected_count {
        return Err(AppError::Network(format!(
            "Embeddings server returned {} vectors for {expected_count} inputs.",
            parsed.data.len()
        )));
    }

    let mut ordered: Vec<Option<Vec<f32>>> = vec![None; expected_count];
    for item in parsed.data {
        let slot = ordered.get_mut(item.index).ok_or_else(|| {
            AppError::Network("Embeddings server returned an out-of-range vector index.".into())
        })?;
        if slot.is_some() {
            return Err(AppError::Network(
                "Embeddings server returned a duplicate vector index.".into(),
            ));
        }
        *slot = Some(item.embedding);
    }

    let vectors: Vec<Vec<f32>> = ordered
        .into_iter()
        .map(|slot| {
            slot.ok_or_else(|| {
                AppError::Network("Embeddings server omitted a vector index.".into())
            })
        })
        .collect::<AppResult<_>>()?;
    validate_and_normalize_batch(vectors, expected_count)
}

fn parse_ollama_embeddings(body: &str, expected_count: usize) -> AppResult<Vec<Vec<f32>>> {
    let parsed: OllamaEmbedResponse = serde_json::from_str(body).map_err(|_| {
        AppError::Network("Ollama returned an unexpected embeddings response format.".into())
    })?;
    validate_and_normalize_batch(parsed.embeddings, expected_count)
}

pub(super) fn validate_and_normalize_batch(
    mut vectors: Vec<Vec<f32>>,
    expected_count: usize,
) -> AppResult<Vec<Vec<f32>>> {
    if vectors.len() != expected_count {
        return Err(AppError::Network(format!(
            "Embeddings server returned {} vectors for {expected_count} inputs.",
            vectors.len()
        )));
    }
    let mut dim: Option<usize> = None;
    for vec in &mut vectors {
        if vec.is_empty() {
            return Err(AppError::Network(
                "Embeddings server returned an empty vector.".into(),
            ));
        }
        match dim {
            None => dim = Some(vec.len()),
            Some(expected_dim) if vec.len() != expected_dim => {
                return Err(AppError::Network(
                    "Embeddings server returned vectors with mixed dimensions.".into(),
                ));
            }
            Some(_) => {}
        }
        normalize_in_place(vec)?;
    }
    Ok(vectors)
}

pub(super) fn normalize_in_place(vec: &mut [f32]) -> AppResult<()> {
    if vec.is_empty() {
        return Err(AppError::Network(
            "Embeddings server returned an empty vector.".into(),
        ));
    }
    let mut sum_sq: f64 = 0.0;
    for &x in vec.iter() {
        if !x.is_finite() {
            return Err(AppError::Network(
                "Embeddings server returned a non-finite value.".into(),
            ));
        }
        let xf = f64::from(x);
        sum_sq += xf * xf;
    }
    let norm = sum_sq.sqrt();
    if !norm.is_finite() || norm == 0.0 {
        return Err(AppError::Network(
            "Embeddings server returned a zero-length vector.".into(),
        ));
    }
    for x in vec.iter_mut() {
        let scaled = (f64::from(*x) / norm) as f32;
        if !scaled.is_finite() {
            return Err(AppError::Network(
                "Embeddings server returned a non-finite value.".into(),
            ));
        }
        *x = scaled;
    }
    Ok(())
}

pub(super) fn encode_f32_le(vec: &[f32]) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(vec.len() * 4);
    for &value in vec {
        bytes.extend_from_slice(&value.to_le_bytes());
    }
    bytes
}

pub(super) async fn embed_pending(store: &Store, config: &EmbeddingConfig) -> AppResult<u32> {
    let model = config.model.trim();
    if model.is_empty() {
        return Err(AppError::InvalidInput(
            "Choose an embedding model in Settings.".into(),
        ));
    }

    let mut total_embedded: u32 = 0;
    let mut after_rowid: i64 = 0;

    loop {
        let batch =
            store.next_unembedded_chunks(model, config.local, after_rowid, EMBED_BATCH_SIZE)?;
        if batch.is_empty() {
            break;
        }
        if let Some(last) = batch.last() {
            after_rowid = last.rowid;
        }

        let inputs: Vec<String> = batch.iter().map(|c| c.text.clone()).collect();
        let expected = inputs.len();

        // No database lock is held across the embedding request.
        let vectors = config
            .provider
            .embed(EmbeddingRequest {
                api_key: config.api_key.clone(),
                base_url: config.base_url.clone(),
                model: model.to_owned(),
                inputs,
            })
            .await?;

        let normalized = validate_and_normalize_batch(vectors, expected)?;
        let writes: Vec<ChunkEmbeddingWrite> = batch
            .into_iter()
            .zip(normalized)
            .map(|(chunk, vec)| ChunkEmbeddingWrite {
                id: chunk.id,
                content_hash: chunk.content_hash,
                embedding_le: encode_f32_le(&vec),
            })
            .collect();

        let written = store.write_chunk_embeddings(model, &writes)?;
        total_embedded = total_embedded.saturating_add(written);
    }

    Ok(total_embedded)
}
