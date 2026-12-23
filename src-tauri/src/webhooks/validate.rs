//! Validation for webhook drafts, event subscriptions, and custom headers.

use std::collections::HashSet;

use reqwest::header::{HeaderName, HeaderValue};

use crate::{
    contracts::{AppError, AppResult, WebhookDraft, WebhookEvent, WebhookHeader},
    privacy,
};

pub(crate) const WEBHOOK_NAME_MAX_CHARS: usize = 80;
pub(crate) const MAX_WEBHOOK_HEADERS: usize = 10;
pub(crate) const MAX_HEADER_VALUE_BYTES: usize = 4_096;

const FORBIDDEN_HEADER_NAMES: [&str; 6] = [
    "content-type",
    "content-length",
    "host",
    "transfer-encoding",
    "connection",
    "user-agent",
];
const FORBIDDEN_HEADER_PREFIX: &str = "x-ainotetaker-";

#[derive(Debug, Clone)]
pub(crate) struct ValidatedWebhookDraft {
    pub name: String,
    pub url: String,
    pub enabled: bool,
    pub event_types: Vec<WebhookEvent>,
    /// `None` means keep existing headers on update; `Some` replaces them.
    pub headers: Option<Vec<WebhookHeader>>,
}

/// Validates and normalizes a [`WebhookDraft`].
pub(crate) fn validate_draft(draft: &WebhookDraft) -> AppResult<ValidatedWebhookDraft> {
    let name = draft.name.trim();
    let name_len = name.chars().count();
    if name_len == 0 || name_len > WEBHOOK_NAME_MAX_CHARS {
        return Err(AppError::InvalidInput(format!(
            "Webhook name must be between 1 and {WEBHOOK_NAME_MAX_CHARS} characters."
        )));
    }
    if name.chars().any(char::is_control) {
        return Err(AppError::InvalidInput(
            "Webhook name cannot contain control characters.".into(),
        ));
    }

    let url = draft.url.trim();
    privacy::check_webhook_url(url)?;

    let mut event_types = Vec::with_capacity(draft.event_types.len());
    for &event in &draft.event_types {
        if event == WebhookEvent::Test {
            return Err(AppError::InvalidInput(
                "Test events cannot be subscribed to.".into(),
            ));
        }
        if !event_types.contains(&event) {
            event_types.push(event);
        }
    }

    let headers = draft.headers.as_deref().map(validate_headers).transpose()?;

    Ok(ValidatedWebhookDraft {
        name: name.to_owned(),
        url: url.to_owned(),
        enabled: draft.enabled,
        event_types,
        headers,
    })
}

pub(crate) fn is_forbidden_header_name(lowercase_name: &str) -> bool {
    FORBIDDEN_HEADER_NAMES.contains(&lowercase_name)
        || lowercase_name.starts_with(FORBIDDEN_HEADER_PREFIX)
}

pub(crate) fn validate_headers(headers: &[WebhookHeader]) -> AppResult<Vec<WebhookHeader>> {
    if headers.len() > MAX_WEBHOOK_HEADERS {
        return Err(AppError::InvalidInput(format!(
            "A webhook can have at most {MAX_WEBHOOK_HEADERS} custom headers."
        )));
    }

    let mut seen = HashSet::with_capacity(headers.len());
    let mut cleaned = Vec::with_capacity(headers.len());

    for header in headers {
        let name = header.name.trim();
        if name.is_empty() {
            return Err(AppError::InvalidInput(
                "Header name cannot be empty.".into(),
            ));
        }
        let parsed_name = HeaderName::from_bytes(name.as_bytes()).map_err(|_| {
            AppError::InvalidInput(format!("\"{name}\" is not a valid HTTP header name."))
        })?;
        let lower = parsed_name.as_str().to_owned();
        if is_forbidden_header_name(&lower) {
            return Err(AppError::InvalidInput(format!(
                "Header \"{name}\" is reserved and cannot be set."
            )));
        }
        if !seen.insert(lower) {
            return Err(AppError::InvalidInput(format!(
                "Duplicate header \"{name}\". Header names must be unique."
            )));
        }

        // Never include the header value in any error message.
        if header.value.is_empty() || header.value.trim().is_empty() {
            return Err(AppError::InvalidInput(format!(
                "Header \"{name}\" value cannot be empty."
            )));
        }
        if header.value.len() > MAX_HEADER_VALUE_BYTES {
            return Err(AppError::InvalidInput(format!(
                "Header \"{name}\" value exceeds the {MAX_HEADER_VALUE_BYTES}-byte limit."
            )));
        }
        HeaderValue::from_str(&header.value).map_err(|_| {
            AppError::InvalidInput(format!(
                "Header \"{name}\" contains characters that are not allowed in an HTTP header value."
            ))
        })?;

        cleaned.push(WebhookHeader {
            name: name.to_owned(),
            value: header.value.clone(),
        });
    }

    Ok(cleaned)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base_draft() -> WebhookDraft {
        WebhookDraft {
            name: "  My Hook  ".into(),
            url: "https://hooks.example.com/notetaker".into(),
            enabled: true,
            event_types: vec![
                WebhookEvent::MeetingEnhanced,
                WebhookEvent::RecipeCompleted,
                WebhookEvent::MeetingEnhanced,
            ],
            headers: Some(vec![WebhookHeader {
                name: "Authorization".into(),
                value: "Bearer tok_123".into(),
            }]),
        }
    }

    #[test]
    fn valid_draft_trims_name_deduplicates_events_and_accepts_headers() {
        let valid = validate_draft(&base_draft()).unwrap();
        assert_eq!(valid.name, "My Hook");
        assert_eq!(
            valid.event_types,
            vec![WebhookEvent::MeetingEnhanced, WebhookEvent::RecipeCompleted]
        );
        assert_eq!(valid.headers.as_ref().unwrap().len(), 1);
    }

    #[test]
    fn rejects_invalid_names_urls_and_test_event_subscription() {
        let mut blank_name = base_draft();
        blank_name.name = "   ".into();
        assert!(matches!(
            validate_draft(&blank_name),
            Err(AppError::InvalidInput(_))
        ));

        let mut long_name = base_draft();
        long_name.name = "x".repeat(WEBHOOK_NAME_MAX_CHARS + 1);
        assert!(matches!(
            validate_draft(&long_name),
            Err(AppError::InvalidInput(_))
        ));

        let mut insecure_url = base_draft();
        insecure_url.url = "http://hooks.example.com/notetaker".into();
        assert!(matches!(
            validate_draft(&insecure_url),
            Err(AppError::InvalidInput(_))
        ));

        let mut test_event = base_draft();
        test_event.event_types = vec![WebhookEvent::Test];
        assert!(matches!(
            validate_draft(&test_event),
            Err(AppError::InvalidInput(_))
        ));
    }

    #[test]
    fn rejects_reserved_duplicate_excess_or_invalid_headers_without_leaking_values() {
        for reserved in [
            "Content-Type",
            "content-length",
            "HOST",
            "Transfer-Encoding",
            "Connection",
            "User-Agent",
            "X-AINotetaker-Signature",
            "x-ainotetaker-custom",
        ] {
            let err = validate_headers(&[WebhookHeader {
                name: reserved.into(),
                value: "secret-val".into(),
            }])
            .unwrap_err();
            assert!(matches!(err, AppError::InvalidInput(_)), "{reserved}");
            assert!(!err.to_string().contains("secret-val"));
        }

        // Case-insensitive duplicates
        let dup = validate_headers(&[
            WebhookHeader {
                name: "X-Custom".into(),
                value: "a".into(),
            },
            WebhookHeader {
                name: "x-custom".into(),
                value: "b".into(),
            },
        ]);
        assert!(matches!(dup, Err(AppError::InvalidInput(_))));

        // More than 10 headers
        let too_many: Vec<WebhookHeader> = (0..=MAX_WEBHOOK_HEADERS)
            .map(|i| WebhookHeader {
                name: format!("X-Header-{i}"),
                value: "v".into(),
            })
            .collect();
        assert!(matches!(
            validate_headers(&too_many),
            Err(AppError::InvalidInput(_))
        ));

        // Empty value, oversized value, and newline-injected value (and no secret leak)
        let bad_val = "secret-token\r\nEvil: yes";
        let err = validate_headers(&[WebhookHeader {
            name: "Authorization".into(),
            value: bad_val.into(),
        }])
        .unwrap_err();
        assert!(matches!(err, AppError::InvalidInput(_)));
        assert!(!err.to_string().contains("secret-token"));

        let oversized = validate_headers(&[WebhookHeader {
            name: "X-Big".into(),
            value: "a".repeat(MAX_HEADER_VALUE_BYTES + 1),
        }]);
        assert!(matches!(oversized, Err(AppError::InvalidInput(_))));

        let empty = validate_headers(&[WebhookHeader {
            name: "X-Empty".into(),
            value: "   ".into(),
        }]);
        assert!(matches!(empty, Err(AppError::InvalidInput(_))));
    }
}
