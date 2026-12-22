//! Provider-agnostic HTTP client for Anthropic, OpenAI-compatible, and Ollama APIs.

use std::time::Duration;

use reqwest::header::{AUTHORIZATION, CONTENT_TYPE, HeaderValue};
use reqwest::{StatusCode, Url};
use serde::{Deserialize, Serialize};

use crate::contracts::{
    ApiKey, AppError, AppResult, BoxFuture, LlmProvider, LlmProviderKind, LlmRequest,
};

const DEFAULT_ANTHROPIC_BASE: &str = "https://api.anthropic.com";
const DEFAULT_OPENAI_BASE: &str = "https://api.openai.com/v1";
const DEFAULT_OLLAMA_BASE: &str = "http://127.0.0.1:11434";
const ANTHROPIC_VERSION: &str = "2023-06-01";
const REQUEST_TIMEOUT: Duration = Duration::from_secs(120);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);

pub(crate) fn provider(kind: LlmProviderKind) -> AppResult<Box<dyn LlmProvider>> {
    let client = build_http_client()?;
    Ok(Box::new(HttpLlmProvider { kind, client }))
}

struct HttpLlmProvider {
    kind: LlmProviderKind,
    client: reqwest::Client,
}

impl LlmProvider for HttpLlmProvider {
    fn complete<'a>(&'a self, request: LlmRequest) -> BoxFuture<'a, AppResult<String>> {
        Box::pin(execute(&self.client, self.kind, request))
    }
}

fn build_http_client() -> AppResult<reqwest::Client> {
    // Best-effort install so standalone tests work outside `lib::run`.
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    crate::privacy::http_client()
        .connect_timeout(CONNECT_TIMEOUT)
        .timeout(REQUEST_TIMEOUT)
        .build()
        .map_err(|e| AppError::Network(format!("Could not initialize HTTP client: {e}")))
}

fn provider_name(kind: LlmProviderKind) -> &'static str {
    match kind {
        LlmProviderKind::Anthropic => "Anthropic",
        LlmProviderKind::OpenaiCompatible => "OpenAI-compatible server",
        LlmProviderKind::Ollama => "Ollama",
    }
}

fn normalized_base(base_url: Option<&str>, default_base: &str) -> AppResult<Url> {
    let raw = base_url
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(default_base)
        .trim_end_matches('/');

    let url = Url::parse(raw).map_err(|_| {
        AppError::InvalidInput("The configured LLM endpoint URL is not valid.".into())
    })?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err(AppError::InvalidInput(
            "The configured LLM endpoint URL must use http:// or https://.".into(),
        ));
    }
    Ok(url)
}

fn build_endpoint(kind: LlmProviderKind, base_url: Option<&str>) -> AppResult<String> {
    match kind {
        LlmProviderKind::Anthropic => {
            let mut url = normalized_base(base_url, DEFAULT_ANTHROPIC_BASE)?;
            let path = url.path().trim_end_matches('/');
            let new_path = if path.ends_with("/v1/messages") {
                path.to_owned()
            } else if path.ends_with("/v1") {
                format!("{path}/messages")
            } else {
                format!("{path}/v1/messages")
            };
            url.set_path(&new_path);
            Ok(url.into())
        }
        LlmProviderKind::OpenaiCompatible => {
            let mut url = normalized_base(base_url, DEFAULT_OPENAI_BASE)?;
            let path = url.path().trim_end_matches('/');
            let new_path = if path.is_empty() {
                "/v1/chat/completions".to_owned()
            } else if path.ends_with("/chat/completions") {
                path.to_owned()
            } else {
                format!("{path}/chat/completions")
            };
            url.set_path(&new_path);
            Ok(url.into())
        }
        LlmProviderKind::Ollama => {
            let mut url = normalized_base(base_url, DEFAULT_OLLAMA_BASE)?;
            let path = url.path().trim_end_matches('/');
            let new_path = if path.ends_with("/api/chat") {
                path.to_owned()
            } else {
                format!("{path}/api/chat")
            };
            url.set_path(&new_path);
            Ok(url.into())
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

async fn execute(
    client: &reqwest::Client,
    kind: LlmProviderKind,
    request: LlmRequest,
) -> AppResult<String> {
    let model = request.model.trim();
    if model.is_empty() {
        return Err(AppError::InvalidInput(
            "Choose a model for note enhancement in Settings.".into(),
        ));
    }

    let endpoint = build_endpoint(kind, request.base_url.as_deref())?;
    let name = provider_name(kind);

    let req = match kind {
        LlmProviderKind::Anthropic => {
            let key = non_empty_key(request.api_key.as_ref()).ok_or_else(|| {
                AppError::MissingApiKey("Add an Anthropic API key in Settings.".into())
            })?;
            let key_hdr = header_value(key, "Anthropic API key")?;
            let body = AnthropicRequest {
                model,
                max_tokens: request.max_output_tokens,
                system: &request.system,
                messages: [RoleMessage {
                    role: "user",
                    content: &request.user,
                }],
            };
            client
                .post(&endpoint)
                .header("x-api-key", key_hdr)
                .header("anthropic-version", ANTHROPIC_VERSION)
                .header(CONTENT_TYPE, "application/json")
                .json(&body)
        }
        LlmProviderKind::OpenaiCompatible => {
            let body = OpenAiRequest {
                model,
                max_tokens: request.max_output_tokens,
                messages: [
                    RoleMessage {
                        role: "system",
                        content: &request.system,
                    },
                    RoleMessage {
                        role: "user",
                        content: &request.user,
                    },
                ],
            };
            let mut builder = client
                .post(&endpoint)
                .header(CONTENT_TYPE, "application/json")
                .json(&body);
            if let Some(key) = non_empty_key(request.api_key.as_ref()) {
                let auth_hdr = header_value(&format!("Bearer {key}"), "API key")?;
                builder = builder.header(AUTHORIZATION, auth_hdr);
            }
            builder
        }
        LlmProviderKind::Ollama => {
            let body = OllamaRequest {
                model,
                stream: false,
                options: OllamaOptions {
                    num_predict: request.max_output_tokens,
                },
                messages: [
                    RoleMessage {
                        role: "system",
                        content: &request.system,
                    },
                    RoleMessage {
                        role: "user",
                        content: &request.user,
                    },
                ],
            };
            client
                .post(&endpoint)
                .header(CONTENT_TYPE, "application/json")
                .json(&body)
        }
    };

    let response = req.send().await.map_err(|e| map_network_error(name, e))?;
    let status = response.status();
    let body = response
        .text()
        .await
        .map_err(|e| map_network_error(name, e))?;

    if !status.is_success() {
        return Err(map_http_error(kind, status));
    }

    match kind {
        LlmProviderKind::Anthropic => parse_anthropic_response(&body),
        LlmProviderKind::OpenaiCompatible => parse_openai_response(&body),
        LlmProviderKind::Ollama => parse_ollama_response(&body),
    }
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

/// Never echoes raw response bodies or API keys so secrets cannot leak into UI errors.
fn map_http_error(kind: LlmProviderKind, status: StatusCode) -> AppError {
    let name = provider_name(kind);
    let code = status.as_u16();
    let message = match code {
        401 | 403 => {
            if kind == LlmProviderKind::Ollama {
                format!("{name} rejected the request (HTTP {code}). Check server access settings.")
            } else {
                format!(
                    "{name} rejected authentication (HTTP {code}). Check or add your API key in Settings."
                )
            }
        }
        404 => format!(
            "{name} returned HTTP 404. Check the endpoint URL and that the selected model exists."
        ),
        400 => format!(
            "{name} rejected the request (HTTP 400). Check the model name and request parameters."
        ),
        429 => format!("{name} rate limit reached (HTTP 429). Wait a moment and try again."),
        500..=599 => format!("{name} had a server error (HTTP {code}). Try again shortly."),
        _ => format!("{name} returned HTTP {code}."),
    };
    AppError::Llm(message)
}

// ------------------------------------------------------------ wire formats

#[derive(Serialize)]
struct RoleMessage<'a> {
    role: &'static str,
    content: &'a str,
}

#[derive(Serialize)]
struct AnthropicRequest<'a> {
    model: &'a str,
    max_tokens: u32,
    system: &'a str,
    messages: [RoleMessage<'a>; 1],
}

#[derive(Deserialize)]
struct AnthropicResponse {
    #[serde(default)]
    stop_reason: Option<String>,
    #[serde(default)]
    content: Vec<AnthropicBlock>,
}

#[derive(Deserialize)]
struct AnthropicBlock {
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    text: Option<String>,
}

fn parse_anthropic_response(body: &str) -> AppResult<String> {
    let parsed: AnthropicResponse = serde_json::from_str(body)
        .map_err(|_| AppError::Llm("Anthropic returned an unexpected response format.".into()))?;

    match parsed.stop_reason.as_deref() {
        Some("max_tokens") => {
            return Err(AppError::Llm(
                "The model response was truncated (hit max_tokens limit).".into(),
            ));
        }
        Some("refusal") => {
            return Err(AppError::Llm(
                "The model refused to enhance these notes.".into(),
            ));
        }
        _ => {}
    }

    let text = parsed
        .content
        .into_iter()
        .filter(|block| block.kind == "text")
        .filter_map(|block| block.text)
        .filter(|t| !t.is_empty())
        .collect::<Vec<_>>()
        .join("\n");

    if text.trim().is_empty() {
        return Err(AppError::Llm(
            "The model returned an empty response.".into(),
        ));
    }
    Ok(text)
}

#[derive(Serialize)]
struct OpenAiRequest<'a> {
    model: &'a str,
    max_tokens: u32,
    messages: [RoleMessage<'a>; 2],
}

#[derive(Deserialize)]
struct OpenAiResponse {
    #[serde(default)]
    choices: Vec<OpenAiChoice>,
}

#[derive(Deserialize)]
struct OpenAiChoice {
    #[serde(default)]
    finish_reason: Option<String>,
    #[serde(default)]
    message: Option<OpenAiMessage>,
}

#[derive(Deserialize)]
struct OpenAiMessage {
    #[serde(default)]
    content: Option<String>,
    #[serde(default)]
    refusal: Option<String>,
}

fn parse_openai_response(body: &str) -> AppResult<String> {
    let parsed: OpenAiResponse = serde_json::from_str(body).map_err(|_| {
        AppError::Llm("OpenAI-compatible server returned an unexpected response format.".into())
    })?;

    let choice = parsed
        .choices
        .into_iter()
        .next()
        .ok_or_else(|| AppError::Llm("The model returned no choices.".into()))?;

    match choice.finish_reason.as_deref() {
        Some("length") => {
            return Err(AppError::Llm(
                "The model response was truncated (hit max_tokens limit).".into(),
            ));
        }
        Some("content_filter") => {
            return Err(AppError::Llm(
                "The model response was blocked by a content filter.".into(),
            ));
        }
        _ => {}
    }

    let message = choice
        .message
        .ok_or_else(|| AppError::Llm("The model returned an empty response.".into()))?;

    if message
        .refusal
        .as_deref()
        .is_some_and(|r| !r.trim().is_empty())
    {
        return Err(AppError::Llm(
            "The model refused to enhance these notes.".into(),
        ));
    }

    let content = message
        .content
        .ok_or_else(|| AppError::Llm("The model returned an empty response.".into()))?;

    if content.trim().is_empty() {
        return Err(AppError::Llm(
            "The model returned an empty response.".into(),
        ));
    }
    Ok(content)
}

#[derive(Serialize)]
struct OllamaRequest<'a> {
    model: &'a str,
    stream: bool,
    options: OllamaOptions,
    messages: [RoleMessage<'a>; 2],
}

#[derive(Serialize)]
struct OllamaOptions {
    num_predict: u32,
}

#[derive(Deserialize)]
struct OllamaResponse {
    #[serde(default)]
    done_reason: Option<String>,
    #[serde(default)]
    message: Option<OllamaMessage>,
}

#[derive(Deserialize)]
struct OllamaMessage {
    #[serde(default)]
    content: Option<String>,
}

fn parse_ollama_response(body: &str) -> AppResult<String> {
    let parsed: OllamaResponse = serde_json::from_str(body)
        .map_err(|_| AppError::Llm("Ollama returned an unexpected response format.".into()))?;

    if parsed.done_reason.as_deref() == Some("length") {
        return Err(AppError::Llm(
            "The model response was truncated (hit num_predict limit).".into(),
        ));
    }

    let content = parsed
        .message
        .and_then(|m| m.content)
        .ok_or_else(|| AppError::Llm("The model returned an empty response.".into()))?;

    if content.trim().is_empty() {
        return Err(AppError::Llm(
            "The model returned an empty response.".into(),
        ));
    }
    Ok(content)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::thread;

    struct CapturedRequest {
        method: String,
        path: String,
        headers: HashMap<String, String>,
        body: String,
    }

    /// Spawns a single-request local HTTP/1.1 server without relying on unified tokio features.
    fn spawn_server(
        status: u16,
        response_body: impl Into<String>,
    ) -> (String, thread::JoinHandle<CapturedRequest>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let body = response_body.into();

        let handle = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();

            let mut buf = Vec::new();
            let mut chunk = [0u8; 4096];
            let header_end = loop {
                let n = stream.read(&mut chunk).unwrap();
                assert!(n > 0, "unexpected EOF while reading headers");
                buf.extend_from_slice(&chunk[..n]);
                if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                    break pos + 4;
                }
            };

            let header_str = std::str::from_utf8(&buf[..header_end]).unwrap();
            let mut lines = header_str.split("\r\n");
            let request_line = lines.next().unwrap();
            let mut parts = request_line.split_whitespace();
            let method = parts.next().unwrap().to_owned();
            let path = parts.next().unwrap().to_owned();

            let mut headers = HashMap::new();
            let mut content_length = 0usize;
            for line in lines {
                if line.is_empty() {
                    continue;
                }
                if let Some((k, v)) = line.split_once(':') {
                    let key = k.trim().to_ascii_lowercase();
                    let val = v.trim().to_owned();
                    if key == "content-length" {
                        content_length = val.parse().unwrap();
                    }
                    headers.insert(key, val);
                }
            }

            let mut body_bytes = buf[header_end..].to_vec();
            while body_bytes.len() < content_length {
                let n = stream.read(&mut chunk).unwrap();
                assert!(n > 0, "unexpected EOF while reading body");
                body_bytes.extend_from_slice(&chunk[..n]);
            }
            body_bytes.truncate(content_length);
            let req_body = String::from_utf8(body_bytes).unwrap();

            let response = format!(
                "HTTP/1.1 {status} Status\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            stream.write_all(response.as_bytes()).unwrap();
            stream.flush().unwrap();

            CapturedRequest {
                method,
                path,
                headers,
                body: req_body,
            }
        });

        (format!("http://{addr}"), handle)
    }

    fn base_request(base_url: Option<String>, api_key: Option<&str>, model: &str) -> LlmRequest {
        LlmRequest {
            api_key: api_key.map(ApiKey::new),
            base_url,
            model: model.into(),
            system: "sys prompt".into(),
            user: "user prompt".into(),
            max_output_tokens: 512,
        }
    }

    #[test]
    fn endpoint_normalization_avoids_duplicate_v1() {
        assert_eq!(
            build_endpoint(LlmProviderKind::Anthropic, None).unwrap(),
            "https://api.anthropic.com/v1/messages"
        );
        assert_eq!(
            build_endpoint(LlmProviderKind::Anthropic, Some("https://proxy.test/")).unwrap(),
            "https://proxy.test/v1/messages"
        );
        assert_eq!(
            build_endpoint(LlmProviderKind::Anthropic, Some("https://proxy.test/v1/")).unwrap(),
            "https://proxy.test/v1/messages"
        );

        assert_eq!(
            build_endpoint(LlmProviderKind::OpenaiCompatible, None).unwrap(),
            "https://api.openai.com/v1/chat/completions"
        );
        assert_eq!(
            build_endpoint(
                LlmProviderKind::OpenaiCompatible,
                Some("https://host.example")
            )
            .unwrap(),
            "https://host.example/v1/chat/completions"
        );
        assert_eq!(
            build_endpoint(
                LlmProviderKind::OpenaiCompatible,
                Some("https://host.example/")
            )
            .unwrap(),
            "https://host.example/v1/chat/completions"
        );
        assert_eq!(
            build_endpoint(
                LlmProviderKind::OpenaiCompatible,
                Some("https://host.example/v1/")
            )
            .unwrap(),
            "https://host.example/v1/chat/completions"
        );
        assert_eq!(
            build_endpoint(
                LlmProviderKind::OpenaiCompatible,
                Some("https://host.example/custom/api/")
            )
            .unwrap(),
            "https://host.example/custom/api/chat/completions"
        );
        assert_eq!(
            build_endpoint(
                LlmProviderKind::OpenaiCompatible,
                Some("https://host.example/v1/chat/completions")
            )
            .unwrap(),
            "https://host.example/v1/chat/completions"
        );

        assert_eq!(
            build_endpoint(LlmProviderKind::Ollama, None).unwrap(),
            "http://127.0.0.1:11434/api/chat"
        );
        assert_eq!(
            build_endpoint(LlmProviderKind::Ollama, Some("http://127.0.0.1:11434/")).unwrap(),
            "http://127.0.0.1:11434/api/chat"
        );
    }

    #[tokio::test]
    async fn anthropic_sends_exact_request_and_extracts_text_blocks() {
        let (base, handle) = spawn_server(
            200,
            r#"{"stop_reason":"end_turn","content":[{"type":"thinking","thinking":"..."},{"type":"text","text":"- Point one [00:05]"},{"type":"text","text":"- Point two [00:10]"}]}"#,
        );
        let p = provider(LlmProviderKind::Anthropic).unwrap();
        let out = p
            .complete(base_request(
                Some(format!("{base}/")),
                Some("sk-ant-test-key"),
                "claude-test",
            ))
            .await
            .unwrap();

        assert_eq!(out, "- Point one [00:05]\n- Point two [00:10]");
        let req = handle.join().unwrap();
        assert_eq!(req.method, "POST");
        assert_eq!(req.path, "/v1/messages");
        assert_eq!(
            req.headers.get("x-api-key").map(String::as_str),
            Some("sk-ant-test-key")
        );
        assert_eq!(
            req.headers.get("anthropic-version").map(String::as_str),
            Some("2023-06-01")
        );
        assert_eq!(
            req.headers.get("content-type").map(String::as_str),
            Some("application/json")
        );

        let body: serde_json::Value = serde_json::from_str(&req.body).unwrap();
        assert_eq!(body["model"], "claude-test");
        assert_eq!(body["max_tokens"], 512);
        assert_eq!(body["system"], "sys prompt");
        assert_eq!(body["messages"][0]["role"], "user");
        assert_eq!(body["messages"][0]["content"], "user prompt");
    }

    #[tokio::test]
    async fn anthropic_requires_key_and_rejects_truncation_refusal_and_empty() {
        let p = provider(LlmProviderKind::Anthropic).unwrap();
        assert!(matches!(
            p.complete(base_request(Some("http://127.0.0.1:9".into()), None, "m"))
                .await,
            Err(AppError::MissingApiKey(_))
        ));
        assert!(matches!(
            p.complete(base_request(
                Some("http://127.0.0.1:9".into()),
                Some("   "),
                "m"
            ))
            .await,
            Err(AppError::MissingApiKey(_))
        ));

        for body in [
            r#"{"stop_reason":"max_tokens","content":[{"type":"text","text":"partial"}]}"#,
            r#"{"stop_reason":"refusal","content":[{"type":"text","text":"cannot"}]}"#,
            r#"{"stop_reason":"end_turn","content":[{"type":"text","text":"  "}]}"#,
        ] {
            let (base, handle) = spawn_server(200, body);
            let err = p
                .complete(base_request(Some(base), Some("sk-ant-test"), "m"))
                .await;
            let _ = handle.join().unwrap();
            assert!(
                matches!(err, Err(AppError::Llm(_))),
                "expected Llm for {body}"
            );
        }
    }

    #[tokio::test]
    async fn openai_sends_optional_bearer_and_normalizes_v1() {
        let (base, handle) = spawn_server(
            200,
            r#"{"choices":[{"finish_reason":"stop","message":{"content":"- Enhanced [00:01]"}}]}"#,
        );
        let p = provider(LlmProviderKind::OpenaiCompatible).unwrap();
        let out = p
            .complete(base_request(Some(base), Some("sk-openai-test"), "gpt-test"))
            .await
            .unwrap();
        assert_eq!(out, "- Enhanced [00:01]");
        let req = handle.join().unwrap();
        assert_eq!(req.path, "/v1/chat/completions");
        assert_eq!(
            req.headers.get("authorization").map(String::as_str),
            Some("Bearer sk-openai-test")
        );
        let body: serde_json::Value = serde_json::from_str(&req.body).unwrap();
        assert_eq!(body["model"], "gpt-test");
        assert_eq!(body["max_tokens"], 512);
        assert_eq!(body["messages"][0]["role"], "system");
        assert_eq!(body["messages"][1]["role"], "user");

        // Without API key, Authorization header is omitted and /v1 is not duplicated.
        let (base2, handle2) = spawn_server(
            200,
            r#"{"choices":[{"finish_reason":"stop","message":{"content":"ok"}}]}"#,
        );
        let out2 = p
            .complete(base_request(Some(format!("{base2}/v1/")), None, "local-m"))
            .await
            .unwrap();
        assert_eq!(out2, "ok");
        let req2 = handle2.join().unwrap();
        assert_eq!(req2.path, "/v1/chat/completions");
        assert!(!req2.headers.contains_key("authorization"));
    }

    #[tokio::test]
    async fn openai_rejects_length_content_filter_refusal_and_empty() {
        let p = provider(LlmProviderKind::OpenaiCompatible).unwrap();
        for body in [
            r#"{"choices":[{"finish_reason":"length","message":{"content":"partial"}}]}"#,
            r#"{"choices":[{"finish_reason":"content_filter","message":{"content":"blocked"}}]}"#,
            r#"{"choices":[{"finish_reason":"stop","message":{"content":"","refusal":"nope"}}]}"#,
            r#"{"choices":[{"finish_reason":"stop","message":{"content":"  "}}]}"#,
            r#"{"choices":[]}"#,
        ] {
            let (base, handle) = spawn_server(200, body);
            let err = p.complete(base_request(Some(base), None, "m")).await;
            let _ = handle.join().unwrap();
            assert!(
                matches!(err, Err(AppError::Llm(_))),
                "expected Llm for {body}"
            );
        }
    }

    #[tokio::test]
    async fn ollama_sends_stream_false_num_predict_and_rejects_length() {
        let (base, handle) = spawn_server(
            200,
            r#"{"done_reason":"stop","message":{"content":"- Local [00:02]"}}"#,
        );
        let p = provider(LlmProviderKind::Ollama).unwrap();
        let out = p
            .complete(base_request(Some(base), None, "llama3.2"))
            .await
            .unwrap();
        assert_eq!(out, "- Local [00:02]");

        let req = handle.join().unwrap();
        assert_eq!(req.path, "/api/chat");
        assert!(!req.headers.contains_key("authorization"));
        let body: serde_json::Value = serde_json::from_str(&req.body).unwrap();
        assert_eq!(body["model"], "llama3.2");
        assert_eq!(body["stream"], false);
        assert_eq!(body["options"]["num_predict"], 512);
        assert_eq!(body["messages"][0]["role"], "system");
        assert_eq!(body["messages"][1]["role"], "user");

        let (base2, handle2) = spawn_server(
            200,
            r#"{"done_reason":"length","message":{"content":"cut off"}}"#,
        );
        let err = p
            .complete(base_request(Some(base2), None, "llama3.2"))
            .await;
        let _ = handle2.join().unwrap();
        assert!(matches!(err, Err(AppError::Llm(_))));
    }

    #[tokio::test]
    async fn http_error_codes_map_cleanly_without_leaking_api_key() {
        let secret = "sk-super-secret-value-987654";
        let p = provider(LlmProviderKind::Anthropic).unwrap();
        for status in [401u16, 403, 404, 400, 429, 500] {
            let (base, handle) = spawn_server(
                status,
                format!(r#"{{"error":{{"message":"invalid key {secret}"}}}}"#),
            );
            let err = p
                .complete(base_request(Some(base), Some(secret), "m"))
                .await
                .unwrap_err();
            let _ = handle.join().unwrap();
            let msg = err.to_string();
            assert!(matches!(err, AppError::Llm(_)));
            assert!(
                msg.contains(&status.to_string()),
                "missing status in: {msg}"
            );
            assert!(!msg.contains(secret), "leaked API key in: {msg}");
        }
    }

    #[tokio::test]
    async fn malformed_json_returns_llm_error_without_panicking() {
        for kind in [
            LlmProviderKind::Anthropic,
            LlmProviderKind::OpenaiCompatible,
            LlmProviderKind::Ollama,
        ] {
            let (base, handle) = spawn_server(200, "{not valid json");
            let p = provider(kind).unwrap();
            let err = p.complete(base_request(Some(base), Some("k"), "m")).await;
            let _ = handle.join().unwrap();
            assert!(matches!(err, Err(AppError::Llm(_))));
        }
    }
}
