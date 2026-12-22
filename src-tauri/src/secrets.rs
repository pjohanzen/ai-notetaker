//! API keys in the macOS Keychain. Owned by `stt-import`.

use crate::contracts::{ApiKey, AppError, AppResult, SecretId, SecretsStatus};

/// `Ok(None)` when no key is saved.
pub fn load(_id: SecretId) -> AppResult<Option<ApiKey>> {
    Err(AppError::NotImplemented("keychain".into()))
}

/// Saves or replaces a key. Blank keys are `InvalidInput`.
pub fn save(_id: SecretId, _key: &ApiKey) -> AppResult<()> {
    Err(AppError::NotImplemented("keychain".into()))
}

/// Succeeds when the key was already absent.
pub fn delete(_id: SecretId) -> AppResult<()> {
    Err(AppError::NotImplemented("keychain".into()))
}

pub fn status() -> AppResult<SecretsStatus> {
    Err(AppError::NotImplemented("keychain".into()))
}
