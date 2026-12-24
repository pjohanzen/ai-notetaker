//! What the inbox keeps about files, shared with its queries in `storage/inbox_repo.rs`.

use crate::contracts::InboxImportState;

/// A file's size and modification time: what has to stay still, and what says it is unchanged.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Stamp {
    pub size: u64,
    pub modified_ms: i64,
}

/// A file the inbox has looked at. No hash: it was there before the inbox was turned on, and is
/// left alone until the user asks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SeenFile {
    pub stamp: Stamp,
    pub hash: Option<String>,
}

/// A row of `inbox_imports`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ImportRow {
    pub hash: String,
    pub file_name: String,
    pub byte_size: u64,
    /// `None` before the meeting is made, and after it is deleted.
    pub meeting_id: Option<String>,
    pub state: InboxImportState,
}
