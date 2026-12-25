//! Decides what may leave this Mac. Owned by the architect.
//!
//! Every cloud call passes through here first.

use reqwest::Url;

use crate::contracts::{
    AppError, AppResult, EmbeddingProviderKind, LlmProviderKind, PrivacyMode, RetranscribeEngine,
};

// Defaults match `llm/client.rs`.
const DEFAULT_ANTHROPIC_BASE: &str = "https://api.anthropic.com";
const DEFAULT_OPENAI_BASE: &str = "https://api.openai.com/v1";
const DEFAULT_OLLAMA_BASE: &str = "http://127.0.0.1:11434";

/// HTTP settings for anything that may carry meeting content to a model. The checks below
/// look at the configured address, and a redirect or a proxy could carry a request on from
/// there to somewhere else.
pub fn http_client() -> reqwest::ClientBuilder {
    reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .no_proxy()
}

/// `CloudBlocked` in Local-Only mode. Live audio has no override.
pub fn check_cloud_stt(mode: PrivacyMode) -> AppResult<()> {
    match mode {
        PrivacyMode::CloudFast => Ok(()),
        PrivacyMode::LocalOnly => Err(AppError::CloudBlocked(
            "Cloud transcription is blocked in Local-Only mode. Download a local Whisper model in Settings or switch privacy mode to Cloud Fast.".into(),
        )),
    }
}

/// Transcribing a stored recording again. A Local-Only meeting's audio never goes to the cloud,
/// whatever the app is set to now: `PrivacyLocked`, with no override. In Local-Only mode another
/// meeting gets the same `CloudBlocked` as a new recording.
pub fn check_retranscribe(
    mode: PrivacyMode,
    meeting_local_only: bool,
    engine: &RetranscribeEngine,
) -> AppResult<()> {
    match engine {
        RetranscribeEngine::Local { .. } | RetranscribeEngine::AppleSpeech => Ok(()),
        RetranscribeEngine::Cloud { .. } if meeting_local_only => Err(AppError::PrivacyLocked(
            "This meeting was recorded in Local-Only mode, so its audio never leaves this Mac. Choose a local model.".into(),
        )),
        RetranscribeEngine::Cloud { .. } => check_cloud_stt(mode),
    }
}

/// In Local-Only mode, allows a model that runs on this Mac, or anything when the user
/// overrode this one request. A provider's name is not proof that it is local: Ollama can
/// have a remote `base_url`, and forwards models tagged `cloud` to its own servers.
pub fn check_llm(
    mode: PrivacyMode,
    provider: LlmProviderKind,
    base_url: Option<&str>,
    model: &str,
    allow_cloud: bool,
) -> AppResult<()> {
    if mode == PrivacyMode::CloudFast || allow_cloud {
        return Ok(());
    }

    // Whatever the provider: Ollama also answers on an OpenAI-compatible address.
    if is_ollama_cloud_model(model) {
        return Err(AppError::CloudBlocked(format!(
            "The model \"{}\" runs in the cloud, which is blocked in Local-Only mode. Choose a local model, allow this request once, or switch privacy mode in Settings.",
            model.trim()
        )));
    }

    let default_base = match provider {
        LlmProviderKind::Anthropic => DEFAULT_ANTHROPIC_BASE,
        LlmProviderKind::OpenaiCompatible => DEFAULT_OPENAI_BASE,
        LlmProviderKind::Ollama => DEFAULT_OLLAMA_BASE,
    };

    check_loopback_url(
        base_url,
        default_base,
        "This language model request would leave your Mac, which is blocked in Local-Only mode. Configure a loopback endpoint (localhost, 127.0.0.1, or [::1]), allow this request once, or switch privacy mode in Settings.",
        "The configured language model endpoint URL is invalid, so it was blocked in Local-Only mode. Enter a valid http:// or https:// loopback URL in Settings.",
    )
}

/// Same rule for embeddings, which run in the background and so have no override.
pub fn check_embeddings(
    mode: PrivacyMode,
    provider: EmbeddingProviderKind,
    base_url: Option<&str>,
    model: &str,
) -> AppResult<()> {
    if mode == PrivacyMode::CloudFast || provider == EmbeddingProviderKind::None {
        return Ok(());
    }

    if is_ollama_cloud_model(model) {
        return Err(AppError::CloudBlocked(format!(
            "The embedding model \"{}\" runs in the cloud, which is blocked in Local-Only mode. Choose a local embedding model or switch privacy mode in Settings.",
            model.trim()
        )));
    }

    let default_base = match provider {
        EmbeddingProviderKind::OpenaiCompatible => DEFAULT_OPENAI_BASE,
        EmbeddingProviderKind::Ollama => DEFAULT_OLLAMA_BASE,
        EmbeddingProviderKind::None => return Ok(()),
    };

    check_loopback_url(
        base_url,
        default_base,
        "This embedding request would leave your Mac, which is blocked in Local-Only mode. Configure a loopback endpoint (localhost, 127.0.0.1, or [::1]) or switch privacy mode in Settings.",
        "The configured embedding endpoint URL is invalid, so it was blocked in Local-Only mode. Enter a valid http:// or https:// loopback URL in Settings.",
    )
}

/// Where a webhook may point: HTTPS anywhere, or plain HTTP to this Mac only. A user name or
/// password in the URL is refused; credentials belong in a header, kept in the Keychain.
pub fn check_webhook_url(raw: &str) -> AppResult<Url> {
    let invalid = || {
        AppError::InvalidInput("Enter the full webhook address, starting with https://.".to_owned())
    };
    let url = Url::parse(raw.trim()).map_err(|_| invalid())?;
    if url.host_str().is_none_or(str::is_empty) {
        return Err(invalid());
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err(AppError::InvalidInput(
            "Put credentials in a header, not in the webhook address.".to_owned(),
        ));
    }
    match url.scheme() {
        "https" => Ok(url),
        "http" if is_loopback_url(&url) => Ok(url),
        "http" => Err(AppError::InvalidInput(
            "Webhooks must use https://. Plain http:// works only for 127.0.0.1, [::1] or localhost."
                .to_owned(),
        )),
        _ => Err(invalid()),
    }
}

/// What a webhook delivery would carry, for [`check_webhook`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WebhookContent {
    /// "Send Test Payload": no meeting content at all.
    Test,
    Meeting {
        local_only: bool,
    },
}

/// A Local-Only meeting is never sent to a webhook: not to this Mac, not with an override.
/// That is `PrivacyLocked`. In Local-Only mode another meeting goes only to a webhook on this
/// Mac, or out once when the user confirmed this one manual send (`allow_cloud`).
/// Automatic sends must pass `allow_cloud: false`. Tests carry no meeting content.
pub fn check_webhook(
    mode: PrivacyMode,
    content: WebhookContent,
    url: &str,
    allow_cloud: bool,
) -> AppResult<()> {
    let url = check_webhook_url(url)?;
    match content {
        WebhookContent::Test => Ok(()),
        WebhookContent::Meeting { local_only: true } => Err(AppError::PrivacyLocked(
            "This meeting is Local-Only, so it is never sent to a webhook.".to_owned(),
        )),
        WebhookContent::Meeting { local_only: false } => {
            if mode == PrivacyMode::CloudFast || allow_cloud || is_loopback_url(&url) {
                Ok(())
            } else {
                Err(AppError::CloudBlocked(
                    "Local-Only mode is on, so this meeting was not sent to the webhook. Send it once, use a webhook on this Mac, or switch privacy mode in Settings.".to_owned(),
                ))
            }
        }
    }
}

fn check_loopback_url(
    base_url: Option<&str>,
    default_base: &str,
    blocked_msg: &str,
    invalid_msg: &str,
) -> AppResult<()> {
    let raw = base_url
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(default_base);

    let url = Url::parse(raw).map_err(|_| AppError::CloudBlocked(invalid_msg.to_owned()))?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err(AppError::CloudBlocked(invalid_msg.to_owned()));
    }

    if is_loopback_url(&url) {
        Ok(())
    } else {
        Err(AppError::CloudBlocked(blocked_msg.to_owned()))
    }
}

fn is_loopback_url(url: &Url) -> bool {
    let Some(host) = url.host_str() else {
        return false;
    };
    if host.eq_ignore_ascii_case("localhost") {
        return true;
    }
    if let Some(ipv6) = host.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
        return ipv6
            .parse::<std::net::Ipv6Addr>()
            .is_ok_and(|addr| addr.is_loopback());
    }
    host.parse::<std::net::Ipv4Addr>()
        .is_ok_and(|addr| addr.is_loopback())
}

fn is_ollama_cloud_model(model: &str) -> bool {
    let trimmed = model.trim().to_ascii_lowercase();
    let tag = trimmed
        .rsplit_once(':')
        .map_or(trimmed.as_str(), |(_, tag)| tag);
    tag == "cloud" || tag.ends_with("-cloud")
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};

    use super::*;

    #[test]
    fn a_local_only_recording_is_never_transcribed_in_the_cloud_again() {
        let cloud = RetranscribeEngine::Cloud {
            model: "nova-3".into(),
        };
        let local = RetranscribeEngine::Local {
            model: crate::contracts::ModelId::WhisperBase,
        };
        let apple_speech = RetranscribeEngine::AppleSpeech;
        for mode in [PrivacyMode::CloudFast, PrivacyMode::LocalOnly] {
            assert!(matches!(
                check_retranscribe(mode, true, &cloud),
                Err(AppError::PrivacyLocked(_))
            ));
            for local_only in [true, false] {
                assert!(check_retranscribe(mode, local_only, &local).is_ok());
                assert!(check_retranscribe(mode, local_only, &apple_speech).is_ok());
            }
        }
        assert!(check_retranscribe(PrivacyMode::CloudFast, false, &cloud).is_ok());
        assert!(matches!(
            check_retranscribe(PrivacyMode::LocalOnly, false, &cloud),
            Err(AppError::CloudBlocked(_))
        ));
    }

    #[test]
    fn retranscribe_privacy_table_covers_every_engine_mode_and_local_only_flag() {
        let engines = [
            RetranscribeEngine::Cloud {
                model: "nova-3".into(),
            },
            RetranscribeEngine::Local {
                model: crate::contracts::ModelId::WhisperBase,
            },
            RetranscribeEngine::Local {
                model: crate::contracts::ModelId::VoiceEmbedding,
            },
            RetranscribeEngine::AppleSpeech,
        ];
        for mode in [PrivacyMode::CloudFast, PrivacyMode::LocalOnly] {
            for meeting_local_only in [true, false] {
                for engine in &engines {
                    let result = check_retranscribe(mode, meeting_local_only, engine);
                    match engine {
                        RetranscribeEngine::Cloud { .. } if meeting_local_only => {
                            assert!(
                                matches!(result, Err(AppError::PrivacyLocked(_))),
                                "{mode:?} {engine:?} local_only={meeting_local_only}: {result:?}"
                            );
                        }
                        RetranscribeEngine::Cloud { .. } if mode == PrivacyMode::LocalOnly => {
                            assert!(
                                matches!(result, Err(AppError::CloudBlocked(_))),
                                "{mode:?} {engine:?} local_only={meeting_local_only}: {result:?}"
                            );
                        }
                        RetranscribeEngine::Cloud { .. } => {
                            assert!(result.is_ok(), "{mode:?} cloud cloud_fast");
                        }
                        RetranscribeEngine::Local { .. } | RetranscribeEngine::AppleSpeech => {
                            assert!(
                                result.is_ok(),
                                "local engines must always pass: {mode:?} {engine:?} {result:?}"
                            );
                        }
                    }
                }
            }
        }
        // A cloud engine is the only one that can be blocked; Apple Speech never becomes cloud.
        for mode in [PrivacyMode::CloudFast, PrivacyMode::LocalOnly] {
            for local_only in [true, false] {
                assert!(
                    check_retranscribe(mode, local_only, &RetranscribeEngine::AppleSpeech).is_ok()
                );
                assert!(matches!(
                    check_retranscribe(
                        mode,
                        local_only,
                        &RetranscribeEngine::Cloud {
                            model: "nova-3".into()
                        }
                    ),
                    Err(AppError::PrivacyLocked(_)) | Err(AppError::CloudBlocked(_)) | Ok(())
                ));
            }
        }
    }

    #[test]
    fn webhook_privacy_table_covers_every_mode_content_and_override() {
        let urls = [
            "https://hooks.example.com/notes",
            "http://127.0.0.1:5678/hook",
        ];
        for mode in [PrivacyMode::CloudFast, PrivacyMode::LocalOnly] {
            for allow_cloud in [false, true] {
                for url in urls {
                    let local = check_webhook(
                        mode,
                        WebhookContent::Meeting { local_only: true },
                        url,
                        allow_cloud,
                    );
                    assert!(
                        matches!(local, Err(AppError::PrivacyLocked(_))),
                        "local-only meeting must stay hard-blocked: {mode:?} {url} allow={allow_cloud}"
                    );
                    let other = check_webhook(
                        mode,
                        WebhookContent::Meeting { local_only: false },
                        url,
                        allow_cloud,
                    );
                    let loopback = url.contains("127.0.0.1");
                    let expected_ok = mode == PrivacyMode::CloudFast || allow_cloud || loopback;
                    assert_eq!(
                        other.is_ok(),
                        expected_ok,
                        "{mode:?} {url} allow={allow_cloud}: {other:?}"
                    );
                    if !expected_ok {
                        assert!(matches!(other, Err(AppError::CloudBlocked(_))));
                    }
                    assert!(
                        check_webhook(mode, WebhookContent::Test, url, allow_cloud).is_ok(),
                        "test payloads carry no meeting content"
                    );
                }
            }
        }
    }

    #[test]
    fn embedding_privacy_table_covers_every_provider_mode_model_and_endpoint() {
        let models = [
            "text-embedding-3-small",
            "nomic-embed-text",
            "qwen3:cloud",
            "deepseek-v3.1:671b-cloud",
            "some-model-cloud",
            "cloud-local:7b",
        ];
        let bases = [
            None,
            Some("http://127.0.0.1:11434/v1"),
            Some("http://localhost:11434/v1"),
            Some("https://api.example.com/v1"),
        ];
        for mode in [PrivacyMode::CloudFast, PrivacyMode::LocalOnly] {
            for provider in [
                EmbeddingProviderKind::None,
                EmbeddingProviderKind::OpenaiCompatible,
                EmbeddingProviderKind::Ollama,
            ] {
                for model in models {
                    for base in bases {
                        let result = check_embeddings(mode, provider, base, model);
                        if provider == EmbeddingProviderKind::None || mode == PrivacyMode::CloudFast
                        {
                            assert!(
                                result.is_ok(),
                                "{mode:?} {provider:?} {model} {base:?}: {result:?}"
                            );
                            continue;
                        }
                        let trimmed = model.trim().to_ascii_lowercase();
                        let tag = trimmed
                            .rsplit_once(':')
                            .map_or(trimmed.as_str(), |(_, tag)| tag);
                        let cloud_model = tag == "cloud" || tag.ends_with("-cloud");
                        let loopback = base.is_some_and(|url| {
                            url.contains("127.0.0.1") || url.contains("localhost")
                        });
                        let default_loopback =
                            base.is_none() && provider == EmbeddingProviderKind::Ollama;
                        if cloud_model || !(loopback || default_loopback) {
                            assert!(
                                matches!(result, Err(AppError::CloudBlocked(_))),
                                "{mode:?} {provider:?} {model} {base:?}: {result:?}"
                            );
                        } else {
                            assert!(
                                result.is_ok(),
                                "{mode:?} {provider:?} {model} {base:?}: {result:?}"
                            );
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn webhook_urls_need_https_unless_they_stay_on_this_mac() {
        for ok in [
            "https://hooks.example.com/notes",
            "http://127.0.0.1:5678/webhook/abc",
            "http://localhost:5678/webhook",
            "http://[::1]:8080/",
            "https://127.0.0.1/",
        ] {
            assert!(check_webhook_url(ok).is_ok(), "{ok}");
        }
        for bad in [
            "http://hooks.example.com/notes",
            "http://192.168.1.20/hook",
            "http://localhost.example.com/",
            "ftp://example.com/",
            "file:///etc/passwd",
            "https://user:pass@example.com/",
            "not a url",
            "",
        ] {
            assert!(
                matches!(check_webhook_url(bad), Err(AppError::InvalidInput(_))),
                "{bad}"
            );
        }
    }

    #[test]
    fn local_only_meetings_never_reach_a_webhook() {
        let meeting = WebhookContent::Meeting { local_only: true };
        for mode in [PrivacyMode::CloudFast, PrivacyMode::LocalOnly] {
            for allow_cloud in [false, true] {
                for url in ["https://example.com/h", "http://127.0.0.1:5678/h"] {
                    assert!(matches!(
                        check_webhook(mode, meeting, url, allow_cloud),
                        Err(AppError::PrivacyLocked(_))
                    ));
                }
            }
        }
    }

    #[test]
    fn local_only_mode_sends_other_meetings_only_locally_or_once() {
        let meeting = WebhookContent::Meeting { local_only: false };
        let remote = "https://example.com/h";
        let local = "http://127.0.0.1:5678/h";
        assert!(check_webhook(PrivacyMode::CloudFast, meeting, remote, false).is_ok());
        assert!(matches!(
            check_webhook(PrivacyMode::LocalOnly, meeting, remote, false),
            Err(AppError::CloudBlocked(_))
        ));
        assert!(check_webhook(PrivacyMode::LocalOnly, meeting, remote, true).is_ok());
        assert!(check_webhook(PrivacyMode::LocalOnly, meeting, local, false).is_ok());
        assert!(check_webhook(PrivacyMode::LocalOnly, WebhookContent::Test, remote, false).is_ok());
        assert!(matches!(
            check_webhook(
                PrivacyMode::CloudFast,
                WebhookContent::Test,
                "http://example.com",
                false
            ),
            Err(AppError::InvalidInput(_))
        ));
    }

    #[tokio::test]
    async fn a_redirect_is_not_followed() {
        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            let _ = socket.read(&mut [0; 4096]);
            let _ = socket.write_all(
                b"HTTP/1.1 307 Temporary Redirect\r\nLocation: http://127.0.0.1:1/\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            );
        });
        let response = http_client()
            .build()
            .unwrap()
            .post(format!("http://{address}/"))
            .body("a transcript")
            .send()
            .await
            .unwrap();
        assert_eq!(response.status().as_u16(), 307);
    }

    #[test]
    fn cloud_stt_allows_cloud_fast_and_blocks_local_only() {
        assert!(check_cloud_stt(PrivacyMode::CloudFast).is_ok());
        assert!(matches!(
            check_cloud_stt(PrivacyMode::LocalOnly),
            Err(AppError::CloudBlocked(_))
        ));
    }

    #[test]
    fn llm_allows_everything_in_cloud_fast_or_with_override() {
        for provider in [
            LlmProviderKind::Anthropic,
            LlmProviderKind::OpenaiCompatible,
            LlmProviderKind::Ollama,
        ] {
            assert!(check_llm(PrivacyMode::CloudFast, provider, None, "m:cloud", false).is_ok());
            assert!(
                check_llm(
                    PrivacyMode::CloudFast,
                    provider,
                    Some("https://evil.example"),
                    "m",
                    false
                )
                .is_ok()
            );
            assert!(
                check_llm(
                    PrivacyMode::LocalOnly,
                    provider,
                    Some("https://api.example.com"),
                    "m:cloud",
                    true
                )
                .is_ok()
            );
        }
    }

    #[test]
    fn llm_defaults_in_local_only() {
        assert!(matches!(
            check_llm(
                PrivacyMode::LocalOnly,
                LlmProviderKind::Anthropic,
                None,
                "claude-3",
                false
            ),
            Err(AppError::CloudBlocked(_))
        ));
        assert!(matches!(
            check_llm(
                PrivacyMode::LocalOnly,
                LlmProviderKind::OpenaiCompatible,
                None,
                "gpt-4o",
                false
            ),
            Err(AppError::CloudBlocked(_))
        ));
        assert!(matches!(
            check_llm(
                PrivacyMode::LocalOnly,
                LlmProviderKind::OpenaiCompatible,
                Some("   "),
                "gpt-4o",
                false
            ),
            Err(AppError::CloudBlocked(_))
        ));
        assert!(
            check_llm(
                PrivacyMode::LocalOnly,
                LlmProviderKind::Ollama,
                None,
                "llama3.2:latest",
                false
            )
            .is_ok()
        );
    }

    #[test]
    fn accepts_loopback_hosts() {
        for url in [
            "http://localhost:11434",
            "http://LOCALHOST:8080/v1",
            "http://127.0.0.1:11434",
            "http://127.0.0.2:8000",
            "http://127.255.255.254:8000",
            "http://[::1]:11434",
            "https://[::1]/v1",
            "http://[0:0:0:0:0:0:0:1]:11434",
        ] {
            assert!(
                check_llm(
                    PrivacyMode::LocalOnly,
                    LlmProviderKind::OpenaiCompatible,
                    Some(url),
                    "local-model",
                    false
                )
                .is_ok(),
                "expected {url} to be allowed"
            );
            assert!(
                check_embeddings(
                    PrivacyMode::LocalOnly,
                    EmbeddingProviderKind::OpenaiCompatible,
                    Some(url),
                    "local-embed",
                )
                .is_ok(),
                "expected {url} to be allowed for embeddings"
            );
        }
    }

    #[test]
    fn rejects_hostile_and_unparseable_addresses() {
        for url in [
            "http://localhost.evil.com",
            "http://localhost.evil.com:11434",
            "http://127.0.0.1@evil.com",
            "http://127.0.0.1:pass@evil.com:11434",
            "http://evil.com#localhost",
            "http://evil.com?host=127.0.0.1",
            "http://evil.com/localhost",
            "http://10.0.0.5:11434",
            "http://192.168.1.10:11434",
            "http://0.0.0.0:11434",
            "http://[::]:11434",
            "http://127.0.0.1.nip.io",
            "http://sub.localhost",
            "http://[::ffff:127.0.0.1]:11434",
            "ftp://127.0.0.1/model",
            "file:///etc/passwd",
            "localhost:11434",
            "not a url",
            "http://",
        ] {
            assert!(
                matches!(
                    check_llm(
                        PrivacyMode::LocalOnly,
                        LlmProviderKind::Ollama,
                        Some(url),
                        "llama3.2",
                        false
                    ),
                    Err(AppError::CloudBlocked(_))
                ),
                "expected LLM {url} to be blocked"
            );
            assert!(
                matches!(
                    check_embeddings(
                        PrivacyMode::LocalOnly,
                        EmbeddingProviderKind::Ollama,
                        Some(url),
                        "nomic-embed-text"
                    ),
                    Err(AppError::CloudBlocked(_))
                ),
                "expected embeddings {url} to be blocked"
            );
        }
    }

    #[test]
    fn blocks_ollama_cloud_models_even_on_loopback() {
        for model in [
            "deepseek-v3.1:671b-cloud",
            "qwen3-coder:cloud",
            "gpt-oss:120b-CLOUD",
            "model:cloud  ",
            "cloud",
            "some-model-cloud",
        ] {
            assert!(
                matches!(
                    check_llm(
                        PrivacyMode::LocalOnly,
                        LlmProviderKind::Ollama,
                        Some("http://127.0.0.1:11434"),
                        model,
                        false
                    ),
                    Err(AppError::CloudBlocked(_))
                ),
                "expected Ollama LLM {model} to be blocked"
            );
            assert!(
                matches!(
                    check_embeddings(
                        PrivacyMode::LocalOnly,
                        EmbeddingProviderKind::Ollama,
                        Some("http://127.0.0.1:11434"),
                        model
                    ),
                    Err(AppError::CloudBlocked(_))
                ),
                "expected Ollama embeddings {model} to be blocked"
            );
        }

        // Ollama serves the same models on its OpenAI-compatible address.
        assert!(matches!(
            check_llm(
                PrivacyMode::LocalOnly,
                LlmProviderKind::OpenaiCompatible,
                Some("http://127.0.0.1:11434/v1"),
                "gpt-oss:120b-cloud",
                false
            ),
            Err(AppError::CloudBlocked(_))
        ));
        assert!(matches!(
            check_embeddings(
                PrivacyMode::LocalOnly,
                EmbeddingProviderKind::OpenaiCompatible,
                Some("http://127.0.0.1:11434/v1"),
                "embed:cloud"
            ),
            Err(AppError::CloudBlocked(_))
        ));

        // Local models with similar words not ending in `-cloud` or equal to `cloud` pass.
        for model in [
            "llama3.2:latest",
            "cloud-local:7b",
            "mycloud:latest",
            "nomic-embed-text:v1.5",
        ] {
            assert!(
                check_llm(
                    PrivacyMode::LocalOnly,
                    LlmProviderKind::Ollama,
                    None,
                    model,
                    false
                )
                .is_ok(),
                "expected Ollama LLM {model} to pass"
            );
        }
    }

    #[test]
    fn embeddings_none_and_defaults_in_local_only() {
        assert!(
            check_embeddings(
                PrivacyMode::LocalOnly,
                EmbeddingProviderKind::None,
                Some("https://evil.example"),
                "anything:cloud"
            )
            .is_ok()
        );
        assert!(
            check_embeddings(
                PrivacyMode::CloudFast,
                EmbeddingProviderKind::OpenaiCompatible,
                None,
                "text-embedding-3-small"
            )
            .is_ok()
        );
        assert!(matches!(
            check_embeddings(
                PrivacyMode::LocalOnly,
                EmbeddingProviderKind::OpenaiCompatible,
                None,
                "text-embedding-3-small"
            ),
            Err(AppError::CloudBlocked(_))
        ));
        assert!(
            check_embeddings(
                PrivacyMode::LocalOnly,
                EmbeddingProviderKind::Ollama,
                None,
                "nomic-embed-text"
            )
            .is_ok()
        );
    }
}
