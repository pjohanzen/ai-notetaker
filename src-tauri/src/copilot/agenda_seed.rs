//! Derives agenda items from calendar event notes without storing or logging the notes.

use std::collections::HashSet;

use crate::contracts::{AGENDA_ITEM_MAX_CHARS, AGENDA_SEED_MAX_ITEMS};

/// Plain (unstructured) lines longer than this are treated as prose, not agenda items.
const PLAIN_LINE_MAX_CHARS: usize = 120;
const MIN_PHONE_DIGITS: usize = 7;

/// Extracts up to `AGENDA_SEED_MAX_ITEMS` agenda items from calendar event notes.
///
/// Strips simple HTML, skips links and call-joining boilerplate, prefers structured
/// bullets/numbers/checkboxes when present, deduplicates case-insensitively, and never
/// invents items when nothing usable is present.
pub fn agenda_from_notes(notes: &str) -> Vec<String> {
    let plain = strip_html(notes);
    let mut structured = Vec::new();
    let mut plain_lines = Vec::new();

    for raw_line in plain.lines() {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() || is_separator(trimmed) || is_skippable_line(trimmed) {
            continue;
        }
        if let Some(item_text) = strip_structure_marker(trimmed) {
            let cleaned = collapse_whitespace(item_text);
            if !cleaned.is_empty() && !is_separator(&cleaned) && !is_skippable_line(&cleaned) {
                structured.push(cleaned);
            }
        } else {
            let cleaned = collapse_whitespace(trimmed);
            if !cleaned.is_empty() && cleaned.chars().count() <= PLAIN_LINE_MAX_CHARS {
                plain_lines.push(cleaned);
            }
        }
    }

    let chosen = if !structured.is_empty() {
        structured
    } else {
        plain_lines
    };

    let mut seen = HashSet::new();
    let mut result = Vec::new();
    for item in chosen {
        let cut = truncate_at_word(&item, AGENDA_ITEM_MAX_CHARS);
        if cut.is_empty() {
            continue;
        }
        let key = cut.to_lowercase();
        if seen.insert(key) {
            result.push(cut);
            if result.len() >= AGENDA_SEED_MAX_ITEMS {
                break;
            }
        }
    }
    result
}

/// Truncates `text` to at most `max_chars` Unicode scalar values, preferring a word boundary.
pub(crate) fn truncate_at_word(text: &str, max_chars: usize) -> String {
    let trimmed = text.trim();
    if trimmed.chars().count() <= max_chars {
        return trimmed.to_owned();
    }
    let Some((byte_limit, _)) = trimmed.char_indices().nth(max_chars) else {
        return trimmed.to_owned();
    };
    let slice = &trimmed[..byte_limit];
    if let Some(last_ws) = slice.rfind(char::is_whitespace) {
        let candidate = slice[..last_ws].trim_end();
        if !candidate.is_empty() {
            return candidate.to_owned();
        }
    }
    slice.trim_end().to_owned()
}

fn collapse_whitespace(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn is_separator(line: &str) -> bool {
    !line.chars().any(char::is_alphanumeric)
}

/// Strips simple HTML tags (converting block/line-break tags to newlines) and decodes
/// common HTML entities.
fn strip_html(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let bytes = input.as_bytes();
    let mut i = 0;

    while i < bytes.len() {
        if bytes[i] == b'<'
            && let Some(end_offset) = find_html_tag_end(&input[i..])
        {
            let tag_inner = &input[i + 1..i + end_offset];
            if is_block_tag(tag_inner) {
                out.push('\n');
            }
            i += end_offset + 1;
            continue;
        }
        let ch = input[i..].chars().next().unwrap_or('\0');
        out.push(ch);
        i += ch.len_utf8();
    }

    decode_html_entities(&out)
}

/// Finds the closing `>` of a simple HTML tag starting at `slice[0] == '<'`, avoiding false
/// positives on math expressions like `budget < 50k`.
fn find_html_tag_end(slice: &str) -> Option<usize> {
    let mut chars = slice.char_indices();
    let (_, first) = chars.next()?;
    if first != '<' {
        return None;
    }
    let (_, second) = chars.next()?;
    if !(second.is_ascii_alphabetic() || second == '/' || second == '!') {
        return None;
    }
    for (idx, ch) in chars {
        if ch == '>' {
            return Some(idx);
        }
        if ch == '<' || ch == '\n' || ch == '\r' {
            return None;
        }
    }
    None
}

fn is_block_tag(tag_inner: &str) -> bool {
    let trimmed = tag_inner.trim_start_matches('/').trim_start();
    let name: String = trimmed
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_lowercase())
        .collect();
    matches!(
        name.as_str(),
        "br" | "p"
            | "div"
            | "li"
            | "ul"
            | "ol"
            | "tr"
            | "hr"
            | "h1"
            | "h2"
            | "h3"
            | "h4"
            | "h5"
            | "h6"
    )
}

fn decode_html_entities(input: &str) -> String {
    input
        .replace("&nbsp;", " ")
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
}

/// Strips a leading bullet, numbered prefix, or checkbox marker. Returns `Some(rest)` when
/// the line was structured.
fn strip_structure_marker(line: &str) -> Option<&str> {
    if let Some(rest) = strip_checkbox(line) {
        return Some(rest);
    }
    if let Some(after_bullet) = strip_bullet(line) {
        let trimmed = after_bullet.trim_start();
        if let Some(after_checkbox) = strip_checkbox(trimmed) {
            return Some(after_checkbox);
        }
        return Some(trimmed);
    }
    if let Some(after_num) = strip_numbered(line) {
        let trimmed = after_num.trim_start();
        if let Some(after_checkbox) = strip_checkbox(trimmed) {
            return Some(after_checkbox);
        }
        return Some(trimmed);
    }
    None
}

fn strip_checkbox(line: &str) -> Option<&str> {
    let bytes = line.as_bytes();
    if bytes.len() >= 3
        && bytes[0] == b'['
        && matches!(bytes[1], b' ' | b'x' | b'X')
        && bytes[2] == b']'
    {
        let rest = &line[3..];
        if rest.is_empty() || rest.starts_with(char::is_whitespace) {
            return Some(rest.trim_start());
        }
    }
    None
}

fn strip_bullet(line: &str) -> Option<&str> {
    let mut chars = line.chars();
    let first = chars.next()?;
    match first {
        '-' | '*' => {
            let rest = chars.as_str();
            if rest.starts_with(char::is_whitespace) {
                Some(rest.trim_start())
            } else {
                None
            }
        }
        '•' | '·' | '‣' => Some(chars.as_str().trim_start()),
        _ => None,
    }
}

fn strip_numbered(line: &str) -> Option<&str> {
    let digit_len = line.bytes().take_while(u8::is_ascii_digit).count();
    if digit_len == 0 || digit_len > 3 {
        return None;
    }
    let after_digits = &line[digit_len..];
    let rest = after_digits
        .strip_prefix('.')
        .or_else(|| after_digits.strip_prefix(')'))?;
    if rest.starts_with(char::is_whitespace) {
        Some(rest.trim_start())
    } else {
        None
    }
}

fn is_skippable_line(line: &str) -> bool {
    let lower = line.to_ascii_lowercase();
    if lower.contains("http://") || lower.contains("https://") || lower.contains("www.") {
        return true;
    }
    if contains_join_boilerplate(&lower) || contains_phone_number(line) {
        return true;
    }
    false
}

fn contains_join_boilerplate(lower: &str) -> bool {
    const PHRASES: &[&str] = &[
        "meeting id",
        "meeting-id",
        "webinar id",
        "passcode",
        "password",
        "dial-in",
        "dial in",
        "dial by",
        "call-in",
        "call in",
        "one tap mobile",
        "toll-free",
        "toll free",
        "find your local number",
        "sip:",
        "tel:",
        "join zoom",
        "zoom meeting",
        "zoom.us",
        "microsoft teams",
        "teams meeting",
        "teams.microsoft.com",
        "join on your computer",
        "click here to join",
        "join webex",
        "webex meeting",
        "webex.com",
        "tap to join",
        "google meet",
        "meet.google.com",
        "join with google meet",
        "join the meeting",
        "join meeting",
        "join by phone",
        "join video",
    ];
    if PHRASES.iter().any(|phrase| lower.contains(phrase)) {
        return true;
    }
    has_standalone_word(lower, "pin")
}

fn has_standalone_word(lower: &str, target: &str) -> bool {
    lower
        .split(|c: char| !c.is_alphanumeric())
        .any(|word| word == target)
}

/// Detects phone numbers (7 or more digits in a phone-like run), while ignoring ISO dates
/// like `2026-12-24`.
fn contains_phone_number(line: &str) -> bool {
    let mut digits_in_run = 0usize;
    let mut run_start: Option<usize> = None;

    for (idx, ch) in line.char_indices() {
        let is_phone_char = ch.is_ascii_digit() || matches!(ch, '+' | '-' | '(' | ')' | ' ' | '.');
        if is_phone_char {
            if run_start.is_none() {
                run_start = Some(idx);
            }
            if ch.is_ascii_digit() {
                digits_in_run += 1;
            }
        } else {
            if digits_in_run >= MIN_PHONE_DIGITS
                && let Some(start) = run_start
                && !is_iso_date(line[start..idx].trim())
            {
                return true;
            }
            digits_in_run = 0;
            run_start = None;
        }
    }

    if digits_in_run >= MIN_PHONE_DIGITS
        && let Some(start) = run_start
        && !is_iso_date(line[start..].trim())
    {
        return true;
    }
    false
}

fn is_iso_date(text: &str) -> bool {
    let bytes = text.as_bytes();
    bytes.len() == 10
        && bytes[0..4].iter().all(u8::is_ascii_digit)
        && bytes[4] == b'-'
        && bytes[5..7].iter().all(u8::is_ascii_digit)
        && bytes[7] == b'-'
        && bytes[8..10].iter().all(u8::is_ascii_digit)
}
