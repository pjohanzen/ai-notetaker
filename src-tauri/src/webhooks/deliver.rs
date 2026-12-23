//! Outbound HTTP delivery with HMAC-SHA256 signing and bounded retries.

use std::time::Duration;

use chrono::Utc;
use reqwest::header::{CONTENT_TYPE, HeaderMap, HeaderName, HeaderValue, USER_AGENT};

use crate::{
    contracts::{
        AppError, AppResult, DeliveryStatus, DeliveryUpdate, WEBHOOK_EVENT_HEADER,
        WEBHOOK_SIGNATURE_HEADER, WEBHOOK_TIMESTAMP_HEADER, WebhookEvent, WebhookHeader,
    },
    privacy,
};

use super::{signing, validate};

/// Timeouts and backoff delays for one delivery run (up to `1 + retry_delays.len()` attempts).
#[derive(Debug, Clone)]
pub(crate) struct DeliveryPolicy {
    pub timeout: Duration,
    pub connect_timeout: Duration,
    pub retry_delays: Vec<Duration>,
}

impl Default for DeliveryPolicy {
    fn default() -> Self {
        Self {
            timeout: Duration::from_secs(10),
            connect_timeout: Duration::from_secs(5),
            retry_delays: vec![Duration::from_secs(2), Duration::from_secs(8)],
        }
    }
}

pub(crate) struct DeliveryRequest<'a> {
    pub url: &'a str,
    pub event: WebhookEvent,
    pub body: &'a [u8],
    pub signing_secret: &'a [u8],
    pub custom_headers: &'a [WebhookHeader],
    pub base_attempts: u32,
}

pub(crate) fn event_header_value(event: WebhookEvent) -> &'static str {
    match event {
        WebhookEvent::MeetingEnhanced => "meeting.enhanced",
        WebhookEvent::RecipeCompleted => "recipe.completed",
        WebhookEvent::Test => "test",
    }
}

/// Checks privacy before any request is sent. If blocked, nothing reaches the network.
#[cfg(test)]
pub(crate) async fn deliver_with_privacy_check<F>(
    privacy_mode: crate::contracts::PrivacyMode,
    content: privacy::WebhookContent,
    allow_cloud: bool,
    request: DeliveryRequest<'_>,
    policy: &DeliveryPolicy,
    on_attempt: F,
) -> AppResult<DeliveryUpdate>
where
    F: FnMut(&DeliveryUpdate),
{
    privacy::check_webhook(privacy_mode, content, request.url, allow_cloud)?;
    Ok(deliver(request, policy, on_attempt).await)
}

/// Sends a signed webhook POST with bounded retries, invoking `on_attempt` after every attempt.
/// Never reads response bodies and never includes the webhook URL in error strings.
pub(crate) async fn deliver<F>(
    request: DeliveryRequest<'_>,
    policy: &DeliveryPolicy,
    mut on_attempt: F,
) -> DeliveryUpdate
where
    F: FnMut(&DeliveryUpdate),
{
    let client = match privacy::http_client()
        .timeout(policy.timeout)
        .connect_timeout(policy.connect_timeout)
        .build()
    {
        Ok(client) => client,
        Err(_) => {
            let update = DeliveryUpdate {
                status: DeliveryStatus::Failed,
                attempts: request.base_attempts + 1,
                response_status: None,
                error: Some("Could not initialize the HTTP client.".into()),
            };
            on_attempt(&update);
            return update;
        }
    };

    let custom_header_map = match build_custom_headers(request.custom_headers) {
        Ok(map) => map,
        Err(error) => {
            let update = DeliveryUpdate {
                status: DeliveryStatus::Failed,
                attempts: request.base_attempts + 1,
                response_status: None,
                error: Some(error.to_string()),
            };
            on_attempt(&update);
            return update;
        }
    };

    let total_attempts = 1 + policy.retry_delays.len();
    let user_agent = format!("AI-Notetaker/{}", env!("CARGO_PKG_VERSION"));

    let mut last_update = DeliveryUpdate {
        status: DeliveryStatus::Failed,
        attempts: request.base_attempts,
        response_status: None,
        error: Some("Webhook delivery did not run.".into()),
    };

    for attempt_index in 0..total_attempts {
        let attempt_num = request.base_attempts + (attempt_index as u32) + 1;
        let has_retry_left = attempt_index + 1 < total_attempts;

        let timestamp = Utc::now().timestamp();
        let signature = signing::sign(request.signing_secret, timestamp, request.body);

        let mut headers = custom_header_map.clone();
        headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
        if let Ok(ua) = HeaderValue::from_str(&user_agent) {
            headers.insert(USER_AGENT, ua);
        }
        headers.insert(
            HeaderName::from_static("x-ainotetaker-event"),
            HeaderValue::from_static(event_header_value(request.event)),
        );
        if let Ok(ts_val) = HeaderValue::from_str(&timestamp.to_string()) {
            headers.insert(HeaderName::from_static("x-ainotetaker-timestamp"), ts_val);
        }
        if let Ok(sig_val) = HeaderValue::from_str(&signature) {
            headers.insert(HeaderName::from_static("x-ainotetaker-signature"), sig_val);
        }

        // Keep header name constants aligned with contracts.rs.
        debug_assert!(WEBHOOK_EVENT_HEADER.eq_ignore_ascii_case("x-ainotetaker-event"));
        debug_assert!(WEBHOOK_TIMESTAMP_HEADER.eq_ignore_ascii_case("x-ainotetaker-timestamp"));
        debug_assert!(WEBHOOK_SIGNATURE_HEADER.eq_ignore_ascii_case("x-ainotetaker-signature"));

        let outcome = client
            .post(request.url)
            .headers(headers)
            .body(request.body.to_vec())
            .send()
            .await;

        let (update, should_retry) = match outcome {
            Ok(response) => {
                // Never read the response body.
                let code = response.status().as_u16();
                drop(response);
                classify_status(code, attempt_num, has_retry_left)
            }
            Err(error) => classify_error(error, attempt_num, has_retry_left),
        };

        on_attempt(&update);
        last_update = update;

        if !should_retry {
            break;
        }
        if let Some(delay) = policy.retry_delays.get(attempt_index) {
            tokio::time::sleep(*delay).await;
        }
    }

    last_update
}

fn build_custom_headers(headers: &[WebhookHeader]) -> AppResult<HeaderMap> {
    let mut map = HeaderMap::with_capacity(headers.len() + 5);
    for header in headers {
        let name = HeaderName::from_bytes(header.name.trim().as_bytes()).map_err(|_| {
            AppError::InvalidInput(format!(
                "Saved header \"{}\" is not a valid HTTP header name.",
                header.name
            ))
        })?;
        if validate::is_forbidden_header_name(name.as_str()) {
            continue;
        }
        let value = HeaderValue::from_str(&header.value).map_err(|_| {
            AppError::InvalidInput(format!(
                "Saved header \"{}\" has an invalid HTTP header value.",
                header.name
            ))
        })?;
        map.insert(name, value);
    }
    Ok(map)
}

fn classify_status(code: u16, attempts: u32, has_retry_left: bool) -> (DeliveryUpdate, bool) {
    if (200..300).contains(&code) {
        return (
            DeliveryUpdate {
                status: DeliveryStatus::Delivered,
                attempts,
                response_status: Some(code),
                error: None,
            },
            false,
        );
    }

    let retryable = code == 408 || code == 429 || (500..600).contains(&code);
    let error = if (300..400).contains(&code) {
        format!("HTTP {code} (redirects are not followed)")
    } else {
        format!("HTTP {code}")
    };

    let will_retry = retryable && has_retry_left;
    let status = if will_retry {
        DeliveryStatus::Pending
    } else {
        DeliveryStatus::Failed
    };

    (
        DeliveryUpdate {
            status,
            attempts,
            response_status: Some(code),
            error: Some(error),
        },
        will_retry,
    )
}

fn classify_error(
    error: reqwest::Error,
    attempts: u32,
    has_retry_left: bool,
) -> (DeliveryUpdate, bool) {
    // Strip the URL so hook tokens in query strings or paths never leak into logs or UI.
    let safe = error.without_url();
    let (message, retryable) = if safe.is_timeout() {
        ("Request timed out.".to_owned(), true)
    } else if safe.is_connect() {
        ("Could not connect to the webhook server.".to_owned(), true)
    } else {
        (format!("Webhook request failed: {safe}"), false)
    };

    let will_retry = retryable && has_retry_left;
    let status = if will_retry {
        DeliveryStatus::Pending
    } else {
        DeliveryStatus::Failed
    };

    (
        DeliveryUpdate {
            status,
            attempts,
            response_status: None,
            error: Some(message),
        },
        will_retry,
    )
}

#[cfg(test)]
mod tests {
    use std::{
        collections::HashMap,
        io::{Read, Write},
        net::TcpListener,
        sync::{
            Arc, Mutex,
            atomic::{AtomicUsize, Ordering},
        },
        thread,
    };

    use super::*;
    use crate::{contracts::PrivacyMode, privacy::WebhookContent};

    fn fast_policy() -> DeliveryPolicy {
        DeliveryPolicy {
            timeout: Duration::from_millis(300),
            connect_timeout: Duration::from_millis(300),
            retry_delays: vec![Duration::from_millis(10), Duration::from_millis(10)],
        }
    }

    #[derive(Debug, Clone)]
    struct CapturedRequest {
        method: String,
        path: String,
        headers: HashMap<String, String>,
        body: Vec<u8>,
    }

    /// Reads one HTTP/1.1 request with Content-Length from `stream`.
    fn read_http_request(stream: &mut std::net::TcpStream) -> CapturedRequest {
        let mut buf = Vec::new();
        let mut chunk = [0u8; 4096];
        let header_end;
        loop {
            let n = stream.read(&mut chunk).unwrap();
            assert!(n > 0, "unexpected EOF reading headers");
            buf.extend_from_slice(&chunk[..n]);
            if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                header_end = pos + 4;
                break;
            }
        }

        let header_text = String::from_utf8_lossy(&buf[..header_end - 4]).into_owned();
        let mut lines = header_text.lines();
        let request_line = lines.next().unwrap();
        let mut parts = request_line.split_whitespace();
        let method = parts.next().unwrap().to_owned();
        let path = parts.next().unwrap().to_owned();

        let mut headers = HashMap::new();
        for line in lines {
            if let Some((k, v)) = line.split_once(':') {
                headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_owned());
            }
        }

        let content_length: usize = headers
            .get("content-length")
            .and_then(|v| v.parse().ok())
            .unwrap_or(0);

        while buf.len() < header_end + content_length {
            let n = stream.read(&mut chunk).unwrap();
            assert!(n > 0, "unexpected EOF reading body");
            buf.extend_from_slice(&chunk[..n]);
        }

        CapturedRequest {
            method,
            path,
            headers,
            body: buf[header_end..header_end + content_length].to_vec(),
        }
    }

    fn spawn_sequence_server(
        responses: Vec<&'static str>,
    ) -> (String, Arc<Mutex<Vec<CapturedRequest>>>) {
        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let captured = Arc::new(Mutex::new(Vec::new()));
        let captured_clone = Arc::clone(&captured);

        thread::spawn(move || {
            for response in responses {
                let Ok((mut stream, _)) = listener.accept() else {
                    break;
                };
                let req = read_http_request(&mut stream);
                captured_clone.lock().unwrap().push(req);
                let _ = stream.write_all(response.as_bytes());
                let _ = stream.flush();
            }
        });

        (
            format!("http://{addr}/hook?token=super-secret-token"),
            captured,
        )
    }

    #[tokio::test]
    async fn delivers_signed_post_with_all_headers_and_verifies_signature() {
        let (url, captured) = spawn_sequence_server(vec![
            "HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok",
        ]);
        let secret = b"my-test-secret";
        let body = br#"{"id":"d1","event":"meeting.enhanced"}"#;
        let custom = vec![WebhookHeader {
            name: "Authorization".into(),
            value: "Bearer custom-token".into(),
        }];

        let mut updates = Vec::new();
        let final_update = deliver(
            DeliveryRequest {
                url: &url,
                event: WebhookEvent::MeetingEnhanced,
                body,
                signing_secret: secret,
                custom_headers: &custom,
                base_attempts: 0,
            },
            &fast_policy(),
            |u| updates.push(u.clone()),
        )
        .await;

        assert_eq!(final_update.status, DeliveryStatus::Delivered);
        assert_eq!(final_update.attempts, 1);
        assert_eq!(final_update.response_status, Some(200));
        assert_eq!(final_update.error, None);
        assert_eq!(updates.len(), 1);

        let reqs = captured.lock().unwrap();
        assert_eq!(reqs.len(), 1);
        let req = &reqs[0];
        assert_eq!(req.method, "POST");
        assert_eq!(req.path, "/hook?token=super-secret-token");
        assert_eq!(req.body, body);
        assert_eq!(
            req.headers.get("content-type").map(String::as_str),
            Some("application/json")
        );
        assert_eq!(
            req.headers.get("user-agent").map(String::as_str),
            Some(format!("AI-Notetaker/{}", env!("CARGO_PKG_VERSION")).as_str())
        );
        assert_eq!(
            req.headers.get("x-ainotetaker-event").map(String::as_str),
            Some("meeting.enhanced")
        );
        assert_eq!(
            req.headers.get("authorization").map(String::as_str),
            Some("Bearer custom-token")
        );

        let ts: i64 = req
            .headers
            .get("x-ainotetaker-timestamp")
            .unwrap()
            .parse()
            .unwrap();
        let sig = req.headers.get("x-ainotetaker-signature").unwrap();
        assert!(signing::verify(secret, ts, &req.body, sig));
    }

    #[tokio::test]
    async fn retries_503_then_delivers_on_200_after_two_attempts() {
        let (url, captured) = spawn_sequence_server(vec![
            "HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            "HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        ]);

        let mut updates = Vec::new();
        let final_update = deliver(
            DeliveryRequest {
                url: &url,
                event: WebhookEvent::RecipeCompleted,
                body: br#"{"ok":true}"#,
                signing_secret: b"sec",
                custom_headers: &[],
                base_attempts: 0,
            },
            &fast_policy(),
            |u| updates.push(u.clone()),
        )
        .await;

        assert_eq!(updates.len(), 2);
        assert_eq!(updates[0].status, DeliveryStatus::Pending);
        assert_eq!(updates[0].attempts, 1);
        assert_eq!(updates[0].response_status, Some(503));

        assert_eq!(final_update.status, DeliveryStatus::Delivered);
        assert_eq!(final_update.attempts, 2);
        assert_eq!(final_update.response_status, Some(200));
        assert_eq!(final_update.error, None);
        assert_eq!(captured.lock().unwrap().len(), 2);
    }

    #[tokio::test]
    async fn does_not_retry_400_and_fails_307_without_following() {
        let (url_400, captured_400) = spawn_sequence_server(vec![
            "HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        ]);
        let res_400 = deliver(
            DeliveryRequest {
                url: &url_400,
                event: WebhookEvent::Test,
                body: b"{}",
                signing_secret: b"sec",
                custom_headers: &[],
                base_attempts: 0,
            },
            &fast_policy(),
            |_| {},
        )
        .await;
        assert_eq!(res_400.status, DeliveryStatus::Failed);
        assert_eq!(res_400.attempts, 1);
        assert_eq!(res_400.response_status, Some(400));
        assert_eq!(captured_400.lock().unwrap().len(), 1);

        let (url_307, captured_307) = spawn_sequence_server(vec![
            "HTTP/1.1 307 Temporary Redirect\r\nLocation: http://127.0.0.1:1/never\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        ]);
        let res_307 = deliver(
            DeliveryRequest {
                url: &url_307,
                event: WebhookEvent::Test,
                body: b"{}",
                signing_secret: b"sec",
                custom_headers: &[],
                base_attempts: 0,
            },
            &fast_policy(),
            |_| {},
        )
        .await;
        assert_eq!(res_307.status, DeliveryStatus::Failed);
        assert_eq!(res_307.attempts, 1);
        assert_eq!(res_307.response_status, Some(307));
        assert_eq!(captured_307.lock().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn silent_server_times_out_after_three_attempts_without_leaking_url() {
        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let (done_tx, done_rx) = std::sync::mpsc::channel::<()>();

        thread::spawn(move || {
            let mut held = Vec::new();
            let _ = listener.set_nonblocking(true);
            while done_rx.try_recv().is_err() {
                if let Ok((stream, _)) = listener.accept() {
                    held.push(stream);
                }
                thread::sleep(Duration::from_millis(5));
            }
        });

        let url = format!("http://{addr}/hook?secret_query_token=do-not-leak");
        let policy = DeliveryPolicy {
            timeout: Duration::from_millis(80),
            connect_timeout: Duration::from_millis(80),
            retry_delays: vec![Duration::from_millis(10), Duration::from_millis(10)],
        };

        let mut updates = Vec::new();
        let final_update = deliver(
            DeliveryRequest {
                url: &url,
                event: WebhookEvent::Test,
                body: b"{}",
                signing_secret: b"sec",
                custom_headers: &[],
                base_attempts: 0,
            },
            &policy,
            |u| updates.push(u.clone()),
        )
        .await;

        let _ = done_tx.send(());

        assert_eq!(updates.len(), 3);
        assert_eq!(final_update.status, DeliveryStatus::Failed);
        assert_eq!(final_update.attempts, 3);
        assert_eq!(final_update.response_status, None);
        let err_msg = final_update.error.as_deref().unwrap_or("");
        assert!(err_msg.to_lowercase().contains("timed out"));
        assert!(!err_msg.contains("do-not-leak"));
        assert!(!err_msg.contains(&addr.to_string()));
    }

    #[tokio::test]
    async fn local_only_meeting_is_privacy_locked_for_manual_automatic_and_retry_and_never_reaches_server()
     {
        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let hits = Arc::new(AtomicUsize::new(0));
        let hits_clone = Arc::clone(&hits);
        let (stop_tx, stop_rx) = std::sync::mpsc::channel::<()>();

        thread::spawn(move || {
            let _ = listener.set_nonblocking(true);
            while stop_rx.try_recv().is_err() {
                if listener.accept().is_ok() {
                    hits_clone.fetch_add(1, Ordering::SeqCst);
                }
                thread::sleep(Duration::from_millis(5));
            }
        });

        let url = format!("http://{addr}/hook");
        let policy = fast_policy();
        let local_only_content = WebhookContent::Meeting { local_only: true };

        // Manual (even with allow_cloud = true), automatic (allow_cloud = false), and retry
        // (base_attempts > 0, even with allow_cloud = true) all return PrivacyLocked.
        let cases = [
            (PrivacyMode::CloudFast, true, 0),  // manual override
            (PrivacyMode::LocalOnly, true, 0),  // manual override in Local-Only mode
            (PrivacyMode::CloudFast, false, 0), // automatic
            (PrivacyMode::LocalOnly, false, 0), // automatic in Local-Only mode
            (PrivacyMode::CloudFast, true, 2),  // retry
            (PrivacyMode::LocalOnly, false, 1), // retry without override
        ];

        for (mode, allow_cloud, base_attempts) in cases {
            let res = deliver_with_privacy_check(
                mode,
                local_only_content,
                allow_cloud,
                DeliveryRequest {
                    url: &url,
                    event: WebhookEvent::MeetingEnhanced,
                    body: b"{}",
                    signing_secret: b"sec",
                    custom_headers: &[],
                    base_attempts,
                },
                &policy,
                |_| panic!("no attempt callback should run when privacy blocks delivery"),
            )
            .await;

            assert!(
                matches!(res, Err(AppError::PrivacyLocked(_))),
                "expected PrivacyLocked for mode={mode:?}, allow_cloud={allow_cloud}, base_attempts={base_attempts}, got {res:?}"
            );
        }

        let _ = stop_tx.send(());
        assert_eq!(hits.load(Ordering::SeqCst), 0);
    }
}
