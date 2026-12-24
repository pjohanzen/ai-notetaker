//! Replacing a transcript as a whole, and who wrote which enhanced line. Owned by
//! `audio-glossary-retranscribe`.

use rusqlite::Connection;

use crate::contracts::{AppError, AppResult, LineOrigin, SegmentDraft};
use crate::llm::EnhancedNotes;

use super::Store;

/// One entry per line of `enhanced`, or none when the origins are not known.
pub(super) fn line_origins(
    _conn: &Connection,
    _meeting_id: &str,
    _enhanced: Option<&str>,
) -> AppResult<Vec<LineOrigin>> {
    Ok(Vec::new())
}

impl Store {
    /// Puts a new transcript in place of the old one: segments, their search rows, the memory
    /// chunks, and the speakers, whose labels no longer mean the same voices. All or nothing. Raw
    /// notes, anchors, enhanced notes, commitments, markers and recipe outputs stay.
    /// `InvalidInput` for an empty one.
    pub fn replace_transcript(
        &self,
        _meeting_id: &str,
        _segments: &[SegmentDraft],
    ) -> AppResult<()> {
        Err(AppError::NotImplemented("replace_transcript".into()))
    }

    /// As `save_enhanced_notes`, and remembers which lines are the user's.
    pub fn save_enhanced(&self, id: &str, enhanced: &EnhancedNotes) -> AppResult<()> {
        self.save_enhanced_notes(id, &enhanced.markdown)
    }
}
