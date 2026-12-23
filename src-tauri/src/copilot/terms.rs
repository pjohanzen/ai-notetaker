//! Local keyword extraction, stop-word filtering, light stemming, and safe FTS5 query building.

use std::collections::HashSet;

pub(crate) const MIN_TERM_CHARS: usize = 3;

/// Sorted ASCII lowercase stop words excluded from agenda matching and recall queries.
const STOP_WORDS: &[&str] = &[
    "about",
    "above",
    "actually",
    "after",
    "again",
    "against",
    "all",
    "also",
    "and",
    "any",
    "are",
    "aren",
    "around",
    "because",
    "been",
    "before",
    "being",
    "below",
    "between",
    "both",
    "but",
    "can",
    "cannot",
    "could",
    "couldn",
    "did",
    "didn",
    "does",
    "doesn",
    "doing",
    "don",
    "done",
    "down",
    "during",
    "each",
    "else",
    "even",
    "ever",
    "few",
    "for",
    "from",
    "further",
    "get",
    "gets",
    "getting",
    "going",
    "good",
    "got",
    "had",
    "hadn",
    "has",
    "hasn",
    "have",
    "haven",
    "having",
    "her",
    "here",
    "hers",
    "herself",
    "him",
    "himself",
    "his",
    "how",
    "into",
    "isn",
    "its",
    "itself",
    "just",
    "know",
    "let",
    "like",
    "make",
    "many",
    "may",
    "might",
    "more",
    "most",
    "much",
    "must",
    "need",
    "nor",
    "not",
    "now",
    "off",
    "okay",
    "once",
    "one",
    "only",
    "other",
    "our",
    "ours",
    "ourselves",
    "out",
    "over",
    "own",
    "really",
    "right",
    "said",
    "same",
    "say",
    "see",
    "she",
    "should",
    "shouldn",
    "some",
    "still",
    "such",
    "sure",
    "take",
    "than",
    "that",
    "the",
    "their",
    "theirs",
    "them",
    "themselves",
    "then",
    "there",
    "these",
    "they",
    "thing",
    "things",
    "think",
    "this",
    "those",
    "through",
    "too",
    "under",
    "until",
    "very",
    "want",
    "was",
    "wasn",
    "way",
    "well",
    "were",
    "weren",
    "what",
    "when",
    "where",
    "which",
    "while",
    "who",
    "whom",
    "whose",
    "why",
    "will",
    "with",
    "won",
    "would",
    "wouldn",
    "yeah",
    "yes",
    "yet",
    "you",
    "your",
    "yours",
    "yourself",
    "yourselves",
];

pub(crate) fn is_stop_word(word: &str) -> bool {
    STOP_WORDS.binary_search(&word).is_ok()
}

/// Extracts deduplicated, lightly stemmed terms for agenda-item matching.
///
/// Terms are lowercase alphanumeric words of 3+ characters, without stop words, with light
/// plural and `-ing`/`-ed` trimming.
pub(crate) fn extract_match_terms(text: &str) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut terms = Vec::new();
    for raw in split_alphanumeric_words(text) {
        if raw.chars().count() < MIN_TERM_CHARS || is_stop_word(&raw) {
            continue;
        }
        let stemmed = light_stem(&raw);
        if stemmed.chars().count() < MIN_TERM_CHARS || is_stop_word(&stemmed) {
            continue;
        }
        if seen.insert(stemmed.clone()) {
            terms.push(stemmed);
        }
    }
    terms
}

/// Extracts un-stemmed lowercase alphanumeric terms (3+ chars, no stop words) for FTS5
/// frequency counting and matching against `chunks_fts` (`unicode61`).
pub(crate) fn extract_recall_terms(text: &str) -> Vec<String> {
    split_alphanumeric_words(text)
        .into_iter()
        .filter(|word| word.chars().count() >= MIN_TERM_CHARS && !is_stop_word(word))
        .collect()
}

/// Builds a safe FTS5 `OR` query from alphanumeric terms, each double-quoted.
/// Returns `None` if no valid terms remain.
pub(crate) fn build_fts_or_query(terms: &[String]) -> Option<String> {
    let quoted: Vec<String> = terms
        .iter()
        .filter(|term| !term.is_empty() && term.chars().all(char::is_alphanumeric))
        .map(|term| format!("\"{term}\""))
        .collect();
    if quoted.is_empty() {
        None
    } else {
        Some(quoted.join(" OR "))
    }
}

pub(crate) fn split_alphanumeric_words(text: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut current = String::new();
    for ch in text.chars() {
        if ch.is_alphanumeric() {
            for lower in ch.to_lowercase() {
                current.push(lower);
            }
        } else if !current.is_empty() {
            words.push(std::mem::take(&mut current));
        }
    }
    if !current.is_empty() {
        words.push(current);
    }
    words
}

/// Light plural and `-ing`/`-ed` trimming for English words, preserving stems of at least
/// 3 characters.
fn light_stem(word: &str) -> String {
    if !word.is_ascii() {
        return word.to_owned();
    }
    if let Some(stem) = word.strip_suffix("ies")
        && stem.len() >= 2
    {
        return format!("{stem}y");
    }
    if let Some(stem) = word.strip_suffix("ing")
        && stem.len() >= 3
    {
        return dedup_trailing_consonant(stem);
    }
    if let Some(stem) = word.strip_suffix("ed")
        && stem.len() >= 3
    {
        return dedup_trailing_consonant(stem);
    }
    if let Some(stem) = word.strip_suffix("es")
        && stem.len() >= 3
        && (stem.ends_with('x')
            || stem.ends_with('z')
            || stem.ends_with("ch")
            || stem.ends_with("sh")
            || stem.ends_with("ss"))
    {
        return stem.to_owned();
    }
    if let Some(stem) = word.strip_suffix('s')
        && stem.len() >= 3
        && !word.ends_with("ss")
    {
        return stem.to_owned();
    }
    word.to_owned()
}

fn dedup_trailing_consonant(stem: &str) -> String {
    let bytes = stem.as_bytes();
    if bytes.len() >= 4
        && bytes[bytes.len() - 1] == bytes[bytes.len() - 2]
        && matches!(
            bytes[bytes.len() - 1],
            b'b' | b'd' | b'g' | b'm' | b'n' | b'p' | b'r' | b't'
        )
    {
        stem[..bytes.len() - 1].to_owned()
    } else {
        stem.to_owned()
    }
}
