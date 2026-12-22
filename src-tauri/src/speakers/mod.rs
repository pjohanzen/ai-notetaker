//! Speaker names and local voiceprints. Owned by `voiceprints`.
//!
//! The public signatures below are the contract. Bodies returning `NotImplemented` are
//! the Wave 0 baseline: they fail loudly and never return an invented match.

use std::path::Path;

use crate::{
    contracts::{AppError, AppResult, Speaker, SpeakerTarget},
    helper::{Handler, ModelHelper},
    storage::Store,
};

fn todo<T>(what: &str) -> AppResult<T> {
    Err(AppError::NotImplemented(format!("speakers: {what}")))
}

/// Computes one voice embedding per speaker label on the `others` track of a finished
/// recording and compares each with stored voiceprints. Segments that were never diarized
/// (all labelled "Others") are first split into "Speaker N" by voice. Never changes a label
/// a person confirmed or dismissed. Blocking.
pub fn analyze_meeting(
    _store: &Store,
    _helper: &ModelHelper,
    _model_path: &Path,
    _meeting_id: &str,
) -> AppResult<()> {
    todo("analyze_meeting")
}

/// Runs in the helper process and owns the Core ML model.
pub(crate) fn helper_handler() -> Handler {
    Box::new(|_, _| todo("voice model"))
}

/// Each method that changes a meeting's speakers finishes with [`Store::sync_people`].
impl Store {
    /// By name.
    pub fn list_speakers(&self) -> AppResult<Vec<Speaker>> {
        todo("list_speakers")
    }

    /// Confirms who a voice is. Also stores its voiceprint when there is an embedding with
    /// enough speech behind it; naming works without one.
    pub fn assign_speaker(
        &self,
        _meeting_id: &str,
        _label: &str,
        _target: &SpeakerTarget,
    ) -> AppResult<()> {
        todo("assign_speaker")
    }

    /// Undoes an automatic or confirmed name, and removes any voiceprint this meeting
    /// contributed through it.
    pub fn clear_speaker(&self, _meeting_id: &str, _label: &str) -> AppResult<()> {
        todo("clear_speaker")
    }

    /// Says no to a suggestion.
    pub fn dismiss_speaker(&self, _meeting_id: &str, _label: &str) -> AppResult<()> {
        todo("dismiss_speaker")
    }

    pub fn rename_speaker(&self, _id: &str, _name: &str) -> AppResult<()> {
        todo("rename_speaker")
    }

    /// Moves every meeting and voiceprint of `from` to `into`, then deletes `from`.
    pub fn merge_speakers(&self, _from: &str, _into: &str) -> AppResult<()> {
        todo("merge_speakers")
    }

    /// Forgets the person: name, voiceprints, and their labels in every meeting.
    pub fn delete_speaker(&self, _id: &str) -> AppResult<()> {
        todo("delete_speaker")
    }

    /// Forgets the voice but keeps the name on past meetings. Also clears the embeddings
    /// those meetings hold for this person.
    pub fn delete_voiceprints(&self, _speaker_id: &str) -> AppResult<()> {
        todo("delete_voiceprints")
    }
}
