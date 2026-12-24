//! The glossary. Owned by `audio-glossary-retranscribe`.

use crate::contracts::{AppError, AppResult, GlossaryDraft, GlossaryTerm, Settings, SttHints};

use super::Store;

impl Store {
    /// By term, ignoring case.
    pub fn list_glossary(&self) -> AppResult<Vec<GlossaryTerm>> {
        Ok(Vec::new())
    }

    /// `InvalidInput` for a blank, overlong or repeated term, and past `GLOSSARY_MAX_TERMS`.
    pub fn add_glossary_term(&self, _draft: &GlossaryDraft) -> AppResult<GlossaryTerm> {
        Err(AppError::NotImplemented("add_glossary_term".into()))
    }

    pub fn update_glossary_term(
        &self,
        _id: &str,
        _draft: &GlossaryDraft,
    ) -> AppResult<GlossaryTerm> {
        Err(AppError::NotImplemented("update_glossary_term".into()))
    }

    pub fn delete_glossary_term(&self, _id: &str) -> AppResult<()> {
        Err(AppError::NotImplemented("delete_glossary_term".into()))
    }

    /// What speech recognition gets for a recording or import made with these settings.
    pub fn stt_hints(&self, settings: &Settings) -> AppResult<SttHints> {
        Ok(SttHints {
            language: settings.stt_language.clone(),
            terms: self
                .list_glossary()?
                .into_iter()
                .map(|term| term.term)
                .collect(),
        })
    }
}
