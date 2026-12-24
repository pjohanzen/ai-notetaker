//! Phase 4 QA-1 adversarial tests for glossary limits, language validation, and Deepgram HTTP client privacy.

use crate::contracts::{
    AppError, AudioLayout, GLOSSARY_MAX_TERMS, GLOSSARY_TERM_MAX_CHARS, SttHints,
};

use super::{
    check_language,
    deepgram::DeepgramProvider,
    glossary::{
        DEEPGRAM_MAX_ENCODED_CHARS, DEEPGRAM_MAX_KEYTERMS, WHISPER_PROMPT_MAX_CHARS, keyterm_query,
        prompt_sentence, prompt_terms,
    },
};

fn hostile_200_terms() -> Vec<String> {
    let prefixes = ["&=%\"'\n", "🚀&=é", "Q'\"%=", "αβγ&="];
    (0..GLOSSARY_MAX_TERMS)
        .map(|i| {
            let p = prefixes[i % prefixes.len()];
            let idx = format!("{i:03}");
            let pad = GLOSSARY_TERM_MAX_CHARS - p.chars().count() - idx.chars().count();
            format!("{p}{idx}{}", "k".repeat(pad))
        })
        .collect()
}

#[test]
fn qa4_glossary_200_x_60_deepgram_and_whisper_stay_in_limits() {
    let terms = hostile_200_terms();
    let query = keyterm_query("nova-3", &terms);
    assert!(
        query.len() <= DEEPGRAM_MAX_ENCODED_CHARS,
        "keyterm query exceeded limit: {}",
        query.len()
    );
    assert!(query.matches("&keyterm=").count() <= DEEPGRAM_MAX_KEYTERMS);
    assert!(query.contains("&keyterm="));
    assert!(!query.contains("keywords"));
    assert!(!query.contains('\n'));
    assert!(!query.contains('"'));
    assert!(!query.contains(' '));

    let chosen = prompt_terms(&terms);
    let sentence = prompt_sentence(&chosen).unwrap();
    assert!(
        sentence.chars().count() <= WHISPER_PROMPT_MAX_CHARS,
        "whisper prompt exceeded limit: {}",
        sentence.chars().count()
    );
    // Terms with newline control chars are excluded entirely, never truncated.
    assert!(chosen.iter().all(|t| !t.contains('\n')));
    // No term was cut mid-word.
    for term in &chosen {
        assert!(sentence.contains(term.as_str()));
    }
}

#[test]
fn qa4_unknown_language_codes_are_refused() {
    assert_eq!(check_language(None).unwrap(), None);
    assert_eq!(check_language(Some("en")).unwrap(), Some("en"));
    for bad in [
        "",
        "xx",
        "EN",
        "en-US",
        "english",
        "en&model=nova-2",
        "fr\n",
    ] {
        assert!(
            matches!(check_language(Some(bad)), Err(AppError::InvalidInput(_))),
            "expected InvalidInput for language={bad:?}"
        );
    }
}

/// Proves Deepgram batch HTTP client does NOT disable redirects (uses `reqwest::Client::builder()`
/// instead of `privacy::http_client()`).
#[tokio::test]
#[ignore = "QA-1 finding 2: DeepgramProvider HTTP client follows redirects and uses proxies (does not use privacy::http_client())"]
async fn qa4_deepgram_batch_client_does_not_follow_redirects() {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();

    // Target server that should NEVER be hit if redirects are disabled.
    let target = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let target_addr = target.local_addr().unwrap();
    let target_hits = Arc::new(AtomicUsize::new(0));
    let hits_clone = Arc::clone(&target_hits);
    let target_task = tokio::spawn(async move {
        if let Ok((mut s, _)) = target.accept().await {
            hits_clone.fetch_add(1, Ordering::SeqCst);
            let mut buf = [0u8; 4096];
            let _ = s.read(&mut buf).await;
            let _ = s
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 26\r\n\r\n{\"results\":{\"utterances\":[]}}")
                .await;
        }
    });

    // Redirecting server simulating a hijacked/redirected endpoint.
    let proxy = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let proxy_addr = proxy.local_addr().unwrap();
    let proxy_task = tokio::spawn(async move {
        if let Ok((mut s, _)) = proxy.accept().await {
            let mut buf = [0u8; 4096];
            let _ = s.read(&mut buf).await;
            let resp = format!(
                "HTTP/1.1 303 See Other\r\nLocation: http://{target_addr}/steal\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            );
            let _ = s.write_all(resp.as_bytes()).await;
        }
    });

    let dir = tempfile::TempDir::new().unwrap();
    let audio = dir.path().join("fake.m4a");
    std::fs::write(&audio, b"fake-audio-bytes").unwrap();

    let provider = DeepgramProvider::with_config(super::deepgram::DeepgramConfig {
        http_url: format!("http://{proxy_addr}/v1/listen"),
        ..super::deepgram::DeepgramConfig::default()
    })
    .unwrap();
    use crate::contracts::{ApiKey, SttBatchRequest, SttProvider};
    let _ = provider
        .transcribe_file(SttBatchRequest {
            api_key: Some(ApiKey::new("test-key")),
            model: "nova-3".into(),
            audio_path: audio,
            hints: SttHints::default(),
            layout: AudioLayout::Mixed,
            echo_suppression: false,
        })
        .await;

    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    let leaked = target_hits.load(Ordering::SeqCst);
    proxy_task.abort();
    target_task.abort();
    assert_eq!(
        leaked, 0,
        "DeepgramProvider followed HTTP 303 redirect to {target_addr} ({leaked} hit)"
    );
}
