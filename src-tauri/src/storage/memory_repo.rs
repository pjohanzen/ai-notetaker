//! Queries for memory chunks and commitments. Owned by `memory-index`.
//!
//! The public signatures below are the contract. Bodies returning `NotImplemented` are
//! the Wave 0 baseline: they fail loudly and never return invented data.

use crate::contracts::{
    AppError, AppResult, Commitment, CommitmentDraft, CommitmentFilter, CommitmentStatus,
};

use super::Store;

fn todo<T>(what: &str) -> AppResult<T> {
    Err(AppError::NotImplemented(format!("memory: {what}")))
}

impl Store {
    /// Open ones first, then newest first.
    pub fn list_commitments(&self, _filter: &CommitmentFilter) -> AppResult<Vec<Commitment>> {
        todo("list_commitments")
    }

    /// One a person wrote. Blank text is `InvalidInput`.
    pub fn create_commitment(
        &self,
        _meeting_id: &str,
        _draft: &CommitmentDraft,
    ) -> AppResult<Commitment> {
        todo("create_commitment")
    }

    /// Marks it user-owned, so enhancing again leaves it alone.
    pub fn update_commitment(&self, _id: &str, _draft: &CommitmentDraft) -> AppResult<Commitment> {
        todo("update_commitment")
    }

    /// Also marks it user-owned.
    pub fn set_commitment_status(
        &self,
        _id: &str,
        _status: CommitmentStatus,
    ) -> AppResult<Commitment> {
        todo("set_commitment_status")
    }

    pub fn delete_commitment(&self, _id: &str) -> AppResult<()> {
        todo("delete_commitment")
    }

    /// Replaces what earlier enhancement extracted from this meeting. User-owned rows stay
    /// as they are, and a draft that repeats one of them is skipped.
    pub fn replace_extracted_commitments(
        &self,
        _meeting_id: &str,
        _drafts: &[CommitmentDraft],
    ) -> AppResult<()> {
        todo("replace_extracted_commitments")
    }

    /// Total chunks, and how many are embedded with `model`.
    pub fn memory_counts(&self, _model: Option<&str>) -> AppResult<(u32, u32)> {
        todo("memory_counts")
    }
}
