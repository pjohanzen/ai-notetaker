//! API keys and webhook secrets in the macOS Keychain. Owned by the architect.

use crate::contracts::{ApiKey, AppError, AppResult, SecretId, SecretsStatus};

const SERVICE: &str = "com.ainotetaker.desktop";
#[cfg(target_os = "macos")]
const ERR_SEC_ITEM_NOT_FOUND: i32 = -25300;

fn account_name(id: SecretId) -> &'static str {
    match id {
        SecretId::Deepgram => "deepgram",
        SecretId::Anthropic => "anthropic",
        SecretId::OpenaiCompatible => "openai_compatible",
        SecretId::Embeddings => "embeddings",
    }
}

const WEBHOOK_ACCOUNT_PREFIX: &str = "webhook.";

/// `Ok(None)` when no key is saved.
pub fn load(id: SecretId) -> AppResult<Option<ApiKey>> {
    load_from(SERVICE, account_name(id))
}

/// Saves or replaces a key. Blank keys are `InvalidInput`.
pub fn save(id: SecretId, key: &ApiKey) -> AppResult<()> {
    save_to(SERVICE, account_name(id), key)
}

/// Succeeds when the key was already absent.
pub fn delete(id: SecretId) -> AppResult<()> {
    delete_from(SERVICE, account_name(id))
}

/// The Keychain account holding a webhook's signing secret. Stored as `signing_secret_ref`.
pub fn webhook_signing_account(webhook_id: &str) -> String {
    format!("{WEBHOOK_ACCOUNT_PREFIX}{webhook_id}.signing")
}

/// The Keychain account holding a webhook's header values, as one JSON object.
pub fn webhook_headers_account(webhook_id: &str) -> String {
    format!("{WEBHOOK_ACCOUNT_PREFIX}{webhook_id}.headers")
}

/// `Ok(None)` when nothing is saved. Only for accounts made by the two functions above.
pub fn load_webhook_secret(account: &str) -> AppResult<Option<ApiKey>> {
    load_from(SERVICE, webhook_account(account)?)
}

pub fn save_webhook_secret(account: &str, value: &ApiKey) -> AppResult<()> {
    save_to(SERVICE, webhook_account(account)?, value)
}

/// Succeeds when it was already absent.
pub fn delete_webhook_secret(account: &str) -> AppResult<()> {
    delete_from(SERVICE, webhook_account(account)?)
}

/// Keeps webhook code away from the API keys.
fn webhook_account(account: &str) -> AppResult<&str> {
    if account.starts_with(WEBHOOK_ACCOUNT_PREFIX) && account.len() > WEBHOOK_ACCOUNT_PREFIX.len() {
        Ok(account)
    } else {
        Err(AppError::InvalidInput(
            "That is not a webhook secret.".into(),
        ))
    }
}

pub fn status() -> AppResult<SecretsStatus> {
    status_from(SERVICE)
}

#[cfg(target_os = "macos")]
fn map_keychain_error(action: &str, error: security_framework::base::Error) -> AppError {
    // Include only the OSStatus code; never include key material or item payloads.
    AppError::Keychain(format!(
        "Could not {action} the secret in macOS Keychain (status {}). Unlock your login keychain and try again.",
        error.code()
    ))
}

#[cfg(target_os = "macos")]
fn load_from(service: &str, account: &str) -> AppResult<Option<ApiKey>> {
    use security_framework::passwords::{PasswordOptions, generic_password};

    let options = PasswordOptions::new_generic_password(service, account);
    match generic_password(options) {
        Ok(bytes) => {
            let value = String::from_utf8(bytes).map_err(|_| {
                AppError::Keychain(
                    "The saved secret is not valid UTF-8. Save it again in Settings.".into(),
                )
            })?;
            Ok(Some(ApiKey::new(value)))
        }
        Err(error) if error.code() == ERR_SEC_ITEM_NOT_FOUND => Ok(None),
        Err(error) => Err(map_keychain_error("read", error)),
    }
}

#[cfg(target_os = "macos")]
fn save_to(service: &str, account: &str, key: &ApiKey) -> AppResult<()> {
    if key.expose().trim().is_empty() {
        return Err(AppError::InvalidInput("API key cannot be blank.".into()));
    }
    security_framework::passwords::set_generic_password(service, account, key.expose().as_bytes())
        .map_err(|error| map_keychain_error("save", error))
}

#[cfg(target_os = "macos")]
fn delete_from(service: &str, account: &str) -> AppResult<()> {
    match security_framework::passwords::delete_generic_password(service, account) {
        Ok(()) => Ok(()),
        Err(error) if error.code() == ERR_SEC_ITEM_NOT_FOUND => Ok(()),
        Err(error) => Err(map_keychain_error("delete", error)),
    }
}

#[cfg(not(target_os = "macos"))]
fn load_from(_service: &str, _account: &str) -> AppResult<Option<ApiKey>> {
    Err(AppError::Keychain(
        "macOS Keychain is unavailable on this platform.".into(),
    ))
}

#[cfg(not(target_os = "macos"))]
fn save_to(_service: &str, _account: &str, key: &ApiKey) -> AppResult<()> {
    if key.expose().trim().is_empty() {
        return Err(AppError::InvalidInput("API key cannot be blank.".into()));
    }
    Err(AppError::Keychain(
        "macOS Keychain is unavailable on this platform.".into(),
    ))
}

#[cfg(not(target_os = "macos"))]
fn delete_from(_service: &str, _account: &str) -> AppResult<()> {
    Err(AppError::Keychain(
        "macOS Keychain is unavailable on this platform.".into(),
    ))
}

fn status_from(service: &str) -> AppResult<SecretsStatus> {
    Ok(SecretsStatus {
        deepgram: load_from(service, account_name(SecretId::Deepgram))?.is_some(),
        anthropic: load_from(service, account_name(SecretId::Anthropic))?.is_some(),
        openai_compatible: load_from(service, account_name(SecretId::OpenaiCompatible))?.is_some(),
        embeddings: load_from(service, account_name(SecretId::Embeddings))?.is_some(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blank_key_is_rejected() {
        let err = save_to(
            "com.ainotetaker.test.unused",
            account_name(SecretId::Deepgram),
            &ApiKey::new("   "),
        )
        .unwrap_err();
        assert!(matches!(err, AppError::InvalidInput(_)));
    }

    #[test]
    fn account_names_are_distinct() {
        let names = [
            account_name(SecretId::Deepgram),
            account_name(SecretId::Anthropic),
            account_name(SecretId::OpenaiCompatible),
        ];
        assert_eq!(names.len(), 3);
        assert_ne!(names[0], names[1]);
        assert_ne!(names[0], names[2]);
        assert_ne!(names[1], names[2]);
    }

    #[test]
    fn webhook_accounts_cannot_reach_api_keys() {
        let signing = webhook_signing_account("abc");
        let headers = webhook_headers_account("abc");
        assert_ne!(signing, headers);
        assert!(webhook_account(&signing).is_ok());
        assert!(webhook_account(&headers).is_ok());
        for other in ["anthropic", "deepgram", "webhook.", ""] {
            assert!(matches!(
                webhook_account(other),
                Err(AppError::InvalidInput(_))
            ));
        }
    }

    #[test]
    #[ignore = "accesses the real macOS Keychain"]
    fn keychain_roundtrip_and_cleanup() {
        let service = format!("com.ainotetaker.test.{}", uuid::Uuid::new_v4());
        struct Cleanup(String);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = delete_from(&self.0, account_name(SecretId::Deepgram));
                let _ = delete_from(&self.0, account_name(SecretId::Anthropic));
                let _ = delete_from(&self.0, account_name(SecretId::OpenaiCompatible));
            }
        }
        let _cleanup = Cleanup(service.clone());

        assert!(
            load_from(&service, account_name(SecretId::Deepgram))
                .unwrap()
                .is_none()
        );
        delete_from(&service, account_name(SecretId::Deepgram)).unwrap();

        let status = status_from(&service).unwrap();
        assert!(!status.deepgram);
        assert!(!status.anthropic);
        assert!(!status.openai_compatible);

        let fake_key = ApiKey::new("test-value-not-a-real-key");
        save_to(&service, account_name(SecretId::Deepgram), &fake_key).unwrap();
        assert_eq!(
            load_from(&service, account_name(SecretId::Deepgram))
                .unwrap()
                .as_ref(),
            Some(&fake_key)
        );
        assert!(status_from(&service).unwrap().deepgram);

        let replacement = ApiKey::new("replacement-test-value");
        save_to(&service, account_name(SecretId::Deepgram), &replacement).unwrap();
        assert_eq!(
            load_from(&service, account_name(SecretId::Deepgram))
                .unwrap()
                .as_ref(),
            Some(&replacement)
        );

        delete_from(&service, account_name(SecretId::Deepgram)).unwrap();
        assert!(
            load_from(&service, account_name(SecretId::Deepgram))
                .unwrap()
                .is_none()
        );
        assert!(!status_from(&service).unwrap().deepgram);
    }
}
