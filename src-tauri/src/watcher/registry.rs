//! Process-wide registry of files this app wrote recently, so FSEvents for our own writes never
//! come back as outside edits.

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{LazyLock, Mutex},
    time::{Duration, Instant},
};

use aws_lc_rs::digest::{SHA256, digest};

use crate::contracts::SELF_WRITE_TTL_MS;

const SELF_WRITE_TTL: Duration = Duration::from_millis(SELF_WRITE_TTL_MS);

static REGISTRY: LazyLock<Mutex<SelfWriteRegistry>> =
    LazyLock::new(|| Mutex::new(SelfWriteRegistry::new(SELF_WRITE_TTL)));

/// Canonicalizes `path`'s parent and rejoins its file name so `/var` and `/private/var` (or
/// symlinked folders) produce the same key even before the file exists on disk.
pub(crate) fn canonical_key(path: &Path) -> PathBuf {
    if let (Some(parent), Some(file_name)) = (path.parent(), path.file_name()) {
        let parent_dir = if parent.as_os_str().is_empty() {
            Path::new(".")
        } else {
            parent
        };
        if let Ok(canon_parent) = std::fs::canonicalize(parent_dir) {
            return canon_parent.join(file_name);
        }
    }
    std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

fn hash_bytes(bytes: &[u8]) -> [u8; 32] {
    let d = digest(&SHA256, bytes);
    let mut out = [0u8; 32];
    out.copy_from_slice(d.as_ref());
    out
}

/// Records that this app is about to place `bytes` at `path`.
pub(crate) fn record(path: &Path, bytes: &[u8]) {
    let key = canonical_key(path);
    let hash = hash_bytes(bytes);
    let now = Instant::now();
    let mut reg = REGISTRY
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    reg.record_hash(key, hash, now);
}

/// Returns `true` when `bytes` matches a hash this app wrote to `path` within `SELF_WRITE_TTL_MS`.
pub(crate) fn is_self_write(path: &Path, bytes: &[u8]) -> bool {
    let key = canonical_key(path);
    let hash = hash_bytes(bytes);
    let now = Instant::now();
    let mut reg = REGISTRY
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    reg.contains_hash(&key, &hash, now)
}

/// Forgets what this app wrote to `path`, once the index has taken in an outside edit of it. If
/// the other app then undoes that edit, the file holds our old text again, and that is an outside
/// edit too.
pub(crate) fn forget(path: &Path) {
    REGISTRY
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .entries
        .remove(&canonical_key(path));
}

#[derive(Debug)]
pub(crate) struct SelfWriteRegistry {
    ttl: Duration,
    entries: HashMap<PathBuf, Vec<([u8; 32], Instant)>>,
}

impl SelfWriteRegistry {
    pub(crate) fn new(ttl: Duration) -> Self {
        Self {
            ttl,
            entries: HashMap::new(),
        }
    }

    fn prune(&mut self, now: Instant) {
        let ttl = self.ttl;
        self.entries.retain(|_, list| {
            list.retain(|(_, recorded_at)| now.saturating_duration_since(*recorded_at) <= ttl);
            !list.is_empty()
        });
    }

    pub(crate) fn record_hash(&mut self, key: PathBuf, hash: [u8; 32], now: Instant) {
        self.prune(now);
        let list = self.entries.entry(key).or_default();
        if let Some((_, ts)) = list.iter_mut().find(|(h, _)| *h == hash) {
            *ts = now;
        } else {
            list.push((hash, now));
        }
    }

    pub(crate) fn contains_hash(&mut self, key: &Path, hash: &[u8; 32], now: Instant) -> bool {
        self.prune(now);
        self.entries
            .get(key)
            .is_some_and(|list| list.iter().any(|(h, _)| h == hash))
    }

    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.entries.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_multiple_recent_hashes_and_prunes_after_ttl() {
        let mut reg = SelfWriteRegistry::new(Duration::from_secs(10));
        let path = PathBuf::from("/tmp/vault/meeting.md");
        let h1 = hash_bytes(b"first write");
        let h2 = hash_bytes(b"second write");
        let h3 = hash_bytes(b"outside edit");

        let t0 = Instant::now();
        reg.record_hash(path.clone(), h1, t0);
        reg.record_hash(path.clone(), h2, t0 + Duration::from_millis(200));

        assert!(reg.contains_hash(&path, &h1, t0 + Duration::from_secs(5)));
        assert!(reg.contains_hash(&path, &h2, t0 + Duration::from_secs(5)));
        assert!(!reg.contains_hash(&path, &h3, t0 + Duration::from_secs(5)));

        // After 10.1s from t0, h1 expires while h2 (at t0 + 0.2s) is still alive.
        let t_mid = t0 + Duration::from_millis(10_100);
        assert!(!reg.contains_hash(&path, &h1, t_mid));
        assert!(reg.contains_hash(&path, &h2, t_mid));

        // After both expire, the key is pruned completely.
        let t_after = t0 + Duration::from_secs(12);
        assert!(!reg.contains_hash(&path, &h2, t_after));
        assert_eq!(reg.len(), 0);
    }
}
