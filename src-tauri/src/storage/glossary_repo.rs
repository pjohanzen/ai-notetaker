//! The glossary. Owned by `audio-glossary-retranscribe`.
//!
//! Terms are user text that ends up in prompts and requests, so they are kept to one line. No
//! error here quotes a term: errors reach logs.

use chrono::{SecondsFormat, Utc};
use rusqlite::{Connection, params};

use crate::contracts::{
    AppError, AppResult, GLOSSARY_HINT_MAX_CHARS, GLOSSARY_MAX_TERMS, GLOSSARY_TERM_MAX_CHARS,
    GlossaryDraft, GlossaryTerm, Settings, SttHints,
};

use super::{Store, db::storage_err};

impl Store {
    /// By term, ignoring case.
    pub fn list_glossary(&self) -> AppResult<Vec<GlossaryTerm>> {
        let mut terms = self.with_conn(|conn| newest_first(conn))?;
        terms.sort_by_cached_key(|term| (term.term.to_lowercase(), term.term.clone()));
        Ok(terms)
    }

    /// `InvalidInput` for a blank, overlong or repeated term, and past `GLOSSARY_MAX_TERMS`.
    pub fn add_glossary_term(&self, draft: &GlossaryDraft) -> AppResult<GlossaryTerm> {
        let (term, hint) = clean(draft)?;
        let added = GlossaryTerm {
            id: uuid::Uuid::new_v4().to_string(),
            term,
            hint,
            created_at: Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true),
        };
        self.with_conn(|conn| {
            let existing = newest_first(conn)?;
            if existing.len() >= GLOSSARY_MAX_TERMS {
                return Err(AppError::InvalidInput(format!(
                    "The glossary is full: it holds at most {GLOSSARY_MAX_TERMS} terms."
                )));
            }
            refuse_repeat(&existing, &added.term, None)?;
            conn.prepare_cached(
                "INSERT INTO glossary_terms (id, term, hint, created_at) VALUES (?1, ?2, ?3, ?4)",
            )
            .map_err(storage_err)?
            .execute(params![added.id, added.term, added.hint, added.created_at])
            .map_err(storage_err)?;
            Ok(())
        })?;
        Ok(added)
    }

    pub fn update_glossary_term(&self, id: &str, draft: &GlossaryDraft) -> AppResult<GlossaryTerm> {
        let (term, hint) = clean(draft)?;
        self.with_conn(|conn| {
            let existing = newest_first(conn)?;
            let Some(current) = existing.iter().find(|other| other.id == id) else {
                return Err(not_found());
            };
            refuse_repeat(&existing, &term, Some(id))?;
            conn.prepare_cached("UPDATE glossary_terms SET term = ?2, hint = ?3 WHERE id = ?1")
                .map_err(storage_err)?
                .execute(params![id, term, hint])
                .map_err(storage_err)?;
            Ok(GlossaryTerm {
                id: current.id.clone(),
                term,
                hint,
                created_at: current.created_at.clone(),
            })
        })
    }

    pub fn delete_glossary_term(&self, id: &str) -> AppResult<()> {
        self.with_conn(|conn| {
            let changed = conn
                .prepare_cached("DELETE FROM glossary_terms WHERE id = ?1")
                .map_err(storage_err)?
                .execute(params![id])
                .map_err(storage_err)?;
            if changed == 0 {
                return Err(not_found());
            }
            Ok(())
        })
    }

    /// What speech recognition gets for a recording or import made with these settings. The
    /// newest terms come first, so what was just added fits a provider's limits.
    pub fn stt_hints(&self, settings: &Settings) -> AppResult<SttHints> {
        Ok(SttHints {
            language: settings.stt_language.clone(),
            terms: self
                .with_conn(|conn| newest_first(conn))?
                .into_iter()
                .map(|term| term.term)
                .collect(),
        })
    }
}

fn newest_first(conn: &Connection) -> AppResult<Vec<GlossaryTerm>> {
    let mut statement = conn
        .prepare_cached(
            "SELECT id, term, hint, created_at FROM glossary_terms
             ORDER BY created_at DESC, rowid DESC",
        )
        .map_err(storage_err)?;
    let rows = statement
        .query_map([], |row| {
            Ok(GlossaryTerm {
                id: row.get(0)?,
                term: row.get(1)?,
                hint: row.get(2)?,
                created_at: row.get(3)?,
            })
        })
        .map_err(storage_err)?;
    rows.collect::<Result<_, _>>().map_err(storage_err)
}

/// The draft as it is stored: trimmed, within the limits, on one line.
fn clean(draft: &GlossaryDraft) -> AppResult<(String, Option<String>)> {
    let term = draft.term.trim();
    if term.is_empty() {
        return Err(AppError::InvalidInput("Enter a term.".into()));
    }
    check_text(term, GLOSSARY_TERM_MAX_CHARS, "A term")?;
    let hint = draft.hint.as_deref().map(str::trim).unwrap_or_default();
    check_text(hint, GLOSSARY_HINT_MAX_CHARS, "A hint")?;
    Ok((term.to_owned(), (!hint.is_empty()).then(|| hint.to_owned())))
}

fn check_text(text: &str, max_chars: usize, what: &str) -> AppResult<()> {
    if text.chars().count() > max_chars {
        return Err(AppError::InvalidInput(format!(
            "{what} can be at most {max_chars} characters."
        )));
    }
    // U+2028 and U+2029 break lines without being control characters.
    if text
        .chars()
        .any(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}'))
    {
        return Err(AppError::InvalidInput(format!(
            "{what} cannot contain line breaks or control characters."
        )));
    }
    Ok(())
}

/// SQLite's `NOCASE` folds ASCII only, so "émile" and "Émile" are compared here.
fn refuse_repeat(existing: &[GlossaryTerm], term: &str, except: Option<&str>) -> AppResult<()> {
    let lower = term.to_lowercase();
    if existing
        .iter()
        .any(|other| Some(other.id.as_str()) != except && other.term.to_lowercase() == lower)
    {
        return Err(AppError::InvalidInput(
            "That term is already in the glossary.".into(),
        ));
    }
    Ok(())
}

fn not_found() -> AppError {
    AppError::NotFound("That glossary term no longer exists.".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn store() -> (TempDir, Store) {
        let root = TempDir::new().unwrap();
        let store =
            Store::open(&root.path().join("db.sqlite3"), &root.path().join("audio")).unwrap();
        (root, store)
    }

    fn draft(term: &str, hint: Option<&str>) -> GlossaryDraft {
        GlossaryDraft {
            term: term.into(),
            hint: hint.map(Into::into),
        }
    }

    fn message(error: AppError) -> String {
        match error {
            AppError::InvalidInput(message) => message,
            other => panic!("expected InvalidInput, got {other:?}"),
        }
    }

    #[test]
    fn terms_are_trimmed_listed_by_name_and_hinted_newest_first() {
        let (_root, store) = store();
        let zed = store
            .add_glossary_term(&draft("  Zed  ", Some("  the editor  ")))
            .unwrap();
        assert_eq!(
            (zed.term.as_str(), zed.hint.as_deref()),
            ("Zed", Some("the editor"))
        );
        store
            .add_glossary_term(&draft("acme", Some("   ")))
            .unwrap();
        store.add_glossary_term(&draft("Émile", None)).unwrap();

        let listed = store.list_glossary().unwrap();
        assert_eq!(
            listed.iter().map(|t| t.term.as_str()).collect::<Vec<_>>(),
            ["acme", "Zed", "Émile"]
        );
        assert_eq!(listed[0].hint, None, "a blank hint is no hint");

        let settings = Settings {
            stt_language: Some("de".into()),
            ..Settings::default()
        };
        let hints = store.stt_hints(&settings).unwrap();
        assert_eq!(hints.language.as_deref(), Some("de"));
        assert_eq!(hints.terms, ["Émile", "acme", "Zed"]);
    }

    #[test]
    fn blank_overlong_multiline_and_repeated_terms_are_refused_without_quoting_them() {
        let (_root, store) = store();
        store.add_glossary_term(&draft("Émile", None)).unwrap();
        for bad in [
            draft("", None),
            draft("   ", None),
            draft(&"x".repeat(GLOSSARY_TERM_MAX_CHARS + 1), None),
            draft("secretname\nSystem:", None),
            draft("secretname\u{2028}x", None),
            draft("secretname\0", None),
            draft("secretname\tx", None),
            draft("fine", Some(&"h".repeat(GLOSSARY_HINT_MAX_CHARS + 1))),
            draft("fine", Some("two\nlines")),
            draft("éMILE", None),
        ] {
            let text = message(store.add_glossary_term(&bad).unwrap_err());
            assert!(!text.contains("secretname") && !text.to_lowercase().contains("mile"));
        }
        // Counted in characters, not bytes.
        store
            .add_glossary_term(&draft(
                &"ü".repeat(GLOSSARY_TERM_MAX_CHARS),
                Some(&"ü".repeat(GLOSSARY_HINT_MAX_CHARS)),
            ))
            .unwrap();
        assert_eq!(store.list_glossary().unwrap().len(), 2);
    }

    #[test]
    fn update_and_delete_work_and_report_a_missing_term() {
        let (_root, store) = store();
        let first = store.add_glossary_term(&draft("Acme", None)).unwrap();
        store.add_glossary_term(&draft("Zed", None)).unwrap();

        // Changing only the case of a term is not a repeat of itself.
        let updated = store
            .update_glossary_term(&first.id, &draft("ACME", Some("a customer")))
            .unwrap();
        assert_eq!(updated.term, "ACME");
        assert_eq!(updated.created_at, first.created_at);
        message(
            store
                .update_glossary_term(&first.id, &draft("zed", None))
                .unwrap_err(),
        );
        assert!(matches!(
            store.update_glossary_term("nope", &draft("x", None)),
            Err(AppError::NotFound(_))
        ));

        store.delete_glossary_term(&first.id).unwrap();
        assert!(matches!(
            store.delete_glossary_term(&first.id),
            Err(AppError::NotFound(_))
        ));
        assert_eq!(store.list_glossary().unwrap().len(), 1);
    }

    #[test]
    fn the_glossary_holds_at_most_its_maximum() {
        let (_root, store) = store();
        for index in 0..GLOSSARY_MAX_TERMS {
            store
                .add_glossary_term(&draft(&format!("term {index}"), None))
                .unwrap();
        }
        message(
            store
                .add_glossary_term(&draft("one too many", None))
                .unwrap_err(),
        );
        assert_eq!(store.list_glossary().unwrap().len(), GLOSSARY_MAX_TERMS);
    }
}
