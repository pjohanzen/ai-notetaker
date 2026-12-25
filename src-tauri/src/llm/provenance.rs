//! Tracks which enhanced-note lines come from the user's raw notes.
//!
//! Enhancement asks the model to put `{me}` at the start of each line keeping a raw note.
//! Every mark outside code is stripped before saving, and a line counts as `User` only when
//! it was marked AND shares enough words with at least one raw-note line.

use std::collections::{HashMap, HashSet};

use crate::contracts::{AppError, AppResult, LineOrigin, MeetingDetail};

use super::{EnhancedNotes, UserLine, citations::validate_response};

const MARK_LEN: usize = 4; // "{me}"

#[derive(Clone, Copy)]
struct Fence {
    marker: char,
    len: usize,
}

/// Validates citations, strips `{me}` marks outside code, and records which lines keep
/// the user's raw notes.
pub(crate) fn parse_enhanced(response: &str, detail: &MeetingDetail) -> AppResult<EnhancedNotes> {
    let validated = validate_response(response, detail)?;
    let raw_entries = build_raw_entries(&detail.raw_notes);

    let mut markdown = String::with_capacity(validated.len());
    let mut user_lines = Vec::new();
    let mut occurrences: HashMap<String, u32> = HashMap::new();
    let mut fence: Option<Fence> = None;

    for raw_line in validated.split_inclusive('\n') {
        let (body, ending) = split_line_ending(raw_line);
        if let Some(active) = fence {
            markdown.push_str(raw_line);
            if is_closing_fence(body, active) {
                fence = None;
            }
            continue;
        }
        if let Some(opened) = parse_opening_fence(body) {
            fence = Some(opened);
            markdown.push_str(raw_line);
            continue;
        }

        let (cleaned, marked) = strip_marks_from_line(body);
        if !is_neutral_line(&cleaned) {
            let norm = normalize_line(&cleaned);
            let occ = next_occurrence(&mut occurrences, &norm);
            if marked && matches_raw_notes(&norm, &raw_entries) {
                user_lines.push(UserLine(norm, occ));
            }
        }
        markdown.push_str(&cleaned);
        markdown.push_str(ending);
    }

    if markdown.trim().is_empty() {
        return Err(AppError::Llm(
            "The model returned no usable content after removing formatting marks.".into(),
        ));
    }

    Ok(EnhancedNotes {
        markdown,
        user_lines,
    })
}

/// Returns one [`LineOrigin`] per line of `enhanced` (matching `str::lines()`).
/// Any line edited elsewhere no longer matches its stored `(normalized, occurrence)` and
/// becomes `Ai`.
pub(crate) fn line_origins_for(enhanced: &str, user_lines: &[UserLine]) -> Vec<LineOrigin> {
    let user_set: HashSet<(&str, u32)> = user_lines
        .iter()
        .map(|UserLine(text, occ)| (text.as_str(), *occ))
        .collect();
    let mut occurrences: HashMap<String, u32> = HashMap::new();
    let mut fence: Option<Fence> = None;
    let mut origins = Vec::new();

    for line in enhanced.lines() {
        if let Some(active) = fence {
            origins.push(LineOrigin::Ai);
            if is_closing_fence(line, active) {
                fence = None;
            }
            continue;
        }
        if let Some(opened) = parse_opening_fence(line) {
            fence = Some(opened);
            origins.push(LineOrigin::Ai);
            continue;
        }

        if is_neutral_line(line) {
            origins.push(LineOrigin::Neutral);
            continue;
        }

        let norm = normalize_line(line);
        let occ = next_occurrence(&mut occurrences, &norm);
        if user_set.contains(&(norm.as_str(), occ)) {
            origins.push(LineOrigin::User);
        } else {
            origins.push(LineOrigin::Ai);
        }
    }

    origins
}

fn next_occurrence(counts: &mut HashMap<String, u32>, norm: &str) -> u32 {
    if let Some(count) = counts.get_mut(norm) {
        let occ = *count;
        *count = count.saturating_add(1);
        occ
    } else {
        counts.insert(norm.to_owned(), 1);
        0
    }
}

struct RawEntry {
    normalized: String,
    words: HashSet<String>,
}

fn build_raw_entries(raw_notes: &str) -> Vec<RawEntry> {
    raw_notes
        .lines()
        .map(normalize_line)
        .filter(|norm| !norm.is_empty())
        .map(|normalized| {
            let words = words_3plus(&normalized);
            RawEntry { normalized, words }
        })
        .collect()
}

fn matches_raw_notes(enhanced_norm: &str, raw_entries: &[RawEntry]) -> bool {
    if enhanced_norm.is_empty() || raw_entries.is_empty() {
        return false;
    }
    let enhanced_words = words_3plus(enhanced_norm);
    raw_entries.iter().any(|entry| {
        if entry.words.is_empty() {
            enhanced_norm == entry.normalized
        } else {
            let shared = entry
                .words
                .iter()
                .filter(|w| enhanced_words.contains(*w))
                .count();
            shared.saturating_mul(2) >= entry.words.len()
        }
    })
}

fn words_3plus(normalized: &str) -> HashSet<String> {
    let mut words = HashSet::new();
    let mut current = String::new();
    for ch in normalized.chars() {
        if ch.is_alphanumeric() {
            current.push(ch);
        } else if !current.is_empty() {
            if current.chars().count() >= 3 {
                words.insert(std::mem::take(&mut current));
            } else {
                current.clear();
            }
        }
    }
    if current.chars().count() >= 3 {
        words.insert(current);
    }
    words
}

/// Strips `{me}` marks (any case, possibly repeated) at line-text start after Markdown
/// prefixes (indentation, quotes, list marks, checkboxes, heading marks) and after table
/// bars `|`, while leaving inline code spans completely untouched.
fn strip_marks_from_line(line: &str) -> (String, bool) {
    let mut out = String::with_capacity(line.len());
    let mut marked = false;
    let mut at_text_start = true;
    let bytes = line.as_bytes();

    // Advance past leading block-level Markdown prefixes (quotes, headings, lists, checkboxes).
    let prefix_end = skip_block_prefix(line);
    out.push_str(&line[..prefix_end]);
    let mut i = prefix_end;

    // Handle leading `{me}` marks right after the block prefix.
    let (after_marks, found) = consume_marks(line, i);
    if found {
        marked = true;
        i = after_marks;
        at_text_start = false;
    }

    while i < bytes.len() {
        // Leave inline code spans completely untouched.
        if bytes[i] == b'`' {
            let tick_len = bytes[i..].iter().take_while(|&&b| b == b'`').count();
            if let Some(end) = find_closing_backticks(bytes, i + tick_len, tick_len) {
                out.push_str(&line[i..end]);
                i = end;
                at_text_start = false;
                continue;
            }
            out.push_str(&line[i..i + tick_len]);
            i += tick_len;
            at_text_start = false;
            continue;
        }

        // Table bar: allow `{me}` marks at the start of each cell.
        if bytes[i] == b'|' {
            out.push('|');
            i += 1;
            let ws_end = skip_hspaces(bytes, i);
            let (after_cell_marks, cell_found) = consume_marks(line, ws_end);
            if cell_found {
                marked = true;
                // Keep the original spacing before the mark (e.g. "| " stays "| ").
                out.push_str(&line[i..ws_end]);
                i = after_cell_marks;
                at_text_start = false;
                continue;
            }
            at_text_start = true;
            continue;
        }

        if at_text_start && matches!(bytes[i], b' ' | b'\t') {
            out.push(bytes[i] as char);
            i += 1;
            continue;
        }

        if at_text_start {
            let (after_start_marks, start_found) = consume_marks(line, i);
            if start_found {
                marked = true;
                i = after_start_marks;
                at_text_start = false;
                continue;
            }
            at_text_start = false;
        }

        if let Some(ch) = line[i..].chars().next() {
            out.push(ch);
            i += ch.len_utf8();
        } else {
            break;
        }
    }

    (out, marked)
}

/// Consumes one or more consecutive `{me}` marks (case-insensitive) separated by optional
/// horizontal whitespace. Also consumes trailing horizontal spaces after the last mark
/// unless the line ends or hits a closing table bar (preserving e.g. `| |`).
fn consume_marks(line: &str, start: usize) -> (usize, bool) {
    let bytes = line.as_bytes();
    let mut pos = start;
    let mut found = false;

    loop {
        if is_mark_at(bytes, pos) {
            found = true;
            pos += MARK_LEN;
            let after_ws = skip_hspaces(bytes, pos);
            if is_mark_at(bytes, after_ws) {
                pos = after_ws;
                continue;
            }
            // Don't collapse the single space right before `|` in an empty table cell.
            if after_ws < bytes.len() && bytes[after_ws] != b'|' {
                pos = after_ws;
            }
            break;
        }
        break;
    }

    (pos, found)
}

fn is_mark_at(bytes: &[u8], pos: usize) -> bool {
    bytes
        .get(pos..pos + MARK_LEN)
        .is_some_and(|slice| slice.eq_ignore_ascii_case(b"{me}"))
}

fn skip_hspaces(bytes: &[u8], mut pos: usize) -> usize {
    while pos < bytes.len() && matches!(bytes[pos], b' ' | b'\t') {
        pos += 1;
    }
    pos
}

/// Returns byte index immediately after leading Markdown block prefixes:
/// indentation, quote markers (`>`), ATX heading markers (`#`), list markers
/// (`-`, `*`, `+`, `1.`, `1)`), and task checkboxes (`[ ]`, `[x]`, `[X]`).
fn skip_block_prefix(line: &str) -> usize {
    let bytes = line.as_bytes();
    let mut pos = skip_hspaces(bytes, 0);

    loop {
        if pos >= bytes.len() {
            break;
        }

        // Blockquote marker `>`.
        if bytes[pos] == b'>' {
            pos += 1;
            pos = skip_hspaces(bytes, pos);
            continue;
        }

        // ATX heading `#{1,6}` followed by space/tab (or end of line).
        if bytes[pos] == b'#' {
            let hashes = bytes[pos..].iter().take_while(|&&b| b == b'#').count();
            if (1..=6).contains(&hashes) {
                let after = pos + hashes;
                if after == bytes.len() || matches!(bytes[after], b' ' | b'\t') {
                    pos = skip_hspaces(bytes, after);
                    continue;
                }
            }
        }

        // Unordered list marker `-`, `*`, `+` followed by space/tab.
        if matches!(bytes[pos], b'-' | b'*' | b'+')
            && bytes
                .get(pos + 1)
                .is_some_and(|&b| matches!(b, b' ' | b'\t'))
        {
            pos = skip_hspaces(bytes, pos + 1);
            // Optional task checkbox `[ ]`, `[x]`, `[X]`.
            if let Some(after_cb) = skip_checkbox(bytes, pos) {
                pos = after_cb;
            }
            continue;
        }

        // Ordered list marker `digits.` or `digits)` followed by space/tab.
        let digits = bytes[pos..]
            .iter()
            .take_while(|b| b.is_ascii_digit())
            .count();
        if digits > 0
            && bytes
                .get(pos + digits)
                .is_some_and(|&b| b == b'.' || b == b')')
            && bytes
                .get(pos + digits + 1)
                .is_some_and(|&b| matches!(b, b' ' | b'\t'))
        {
            pos = skip_hspaces(bytes, pos + digits + 1);
            if let Some(after_cb) = skip_checkbox(bytes, pos) {
                pos = after_cb;
            }
            continue;
        }

        // Bare checkbox (e.g. inside a blockquote).
        if let Some(after_cb) = skip_checkbox(bytes, pos) {
            pos = after_cb;
            continue;
        }

        break;
    }

    pos
}

fn skip_checkbox(bytes: &[u8], pos: usize) -> Option<usize> {
    if bytes.get(pos) == Some(&b'[')
        && bytes
            .get(pos + 1)
            .is_some_and(|&b| matches!(b, b' ' | b'x' | b'X'))
        && bytes.get(pos + 2) == Some(&b']')
        && bytes
            .get(pos + 3)
            .is_some_and(|&b| matches!(b, b' ' | b'\t'))
    {
        Some(skip_hspaces(bytes, pos + 3))
    } else {
        None
    }
}

/// Headings, blank lines, thematic dividers, and Markdown table rules are neutral.
fn is_neutral_line(line: &str) -> bool {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return true;
    }
    let after_spaces = strip_up_to_three_spaces(line);
    if is_atx_heading(after_spaces) || is_thematic_break(after_spaces) {
        return true;
    }
    is_table_rule(trimmed)
}

fn is_atx_heading(line: &str) -> bool {
    let hashes = line.bytes().take_while(|&b| b == b'#').count();
    (1..=6).contains(&hashes)
        && (hashes == line.len()
            || line
                .as_bytes()
                .get(hashes)
                .is_some_and(|&b| matches!(b, b' ' | b'\t')))
}

fn is_thematic_break(line: &str) -> bool {
    let bytes = line.as_bytes();
    let Some(&marker) = bytes.first() else {
        return false;
    };
    if !matches!(marker, b'-' | b'*' | b'_') {
        return false;
    }
    let mut count = 0usize;
    for &b in bytes {
        if b == marker {
            count += 1;
        } else if !matches!(b, b' ' | b'\t') {
            return false;
        }
    }
    count >= 3
}

fn is_table_rule(trimmed: &str) -> bool {
    if !trimmed.contains('|') {
        return false;
    }
    let inner = trimmed.trim_matches('|');
    let mut saw_cell = false;
    for cell in inner.split('|') {
        let cell = cell.trim();
        if cell.is_empty() {
            continue;
        }
        let cell = cell.strip_prefix(':').unwrap_or(cell);
        let cell = cell.strip_suffix(':').unwrap_or(cell);
        if cell.is_empty() || !cell.bytes().all(|b| b == b'-') {
            return false;
        }
        saw_cell = true;
    }
    saw_cell
}

/// Normalizes a line for provenance storage and comparison:
/// no `[MM:SS]` citations, no Markdown marks, single spaces, lower case.
pub(crate) fn normalize_line(line: &str) -> String {
    let without_citations = strip_all_citations(line);
    let prefix_end = skip_block_prefix(&without_citations);
    let content = &without_citations[prefix_end..];

    let mut cleaned = String::with_capacity(content.len());
    for ch in content.chars() {
        if matches!(ch, '*' | '`' | '~' | '|') {
            cleaned.push(' ');
        } else {
            cleaned.push(ch);
        }
    }

    cleaned
        .split_whitespace()
        .map(|token| token.trim_matches('_'))
        .filter(|token| !token.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

fn strip_all_citations(line: &str) -> String {
    let bytes = line.as_bytes();
    let mut out = String::with_capacity(line.len());
    let mut i = 0;

    while i < bytes.len() {
        if bytes[i] == b'['
            && let Some(end) = citation_len(&line[i..])
        {
            out.push(' ');
            i += end;
            continue;
        }
        if let Some(ch) = line[i..].chars().next() {
            out.push(ch);
            i += ch.len_utf8();
        } else {
            break;
        }
    }

    out
}

/// Parses `[MM:SS]` (2+ minute digits, seconds `00..=59`) and returns its byte length.
fn citation_len(s: &str) -> Option<usize> {
    let bytes = s.as_bytes();
    if bytes.first() != Some(&b'[') {
        return None;
    }
    let mut pos = 1;
    let min_start = pos;
    while pos < bytes.len() && bytes[pos].is_ascii_digit() {
        pos += 1;
    }
    if pos - min_start < 2 || bytes.get(pos) != Some(&b':') {
        return None;
    }
    pos += 1;
    let sec_start = pos;
    while pos < bytes.len() && bytes[pos].is_ascii_digit() {
        pos += 1;
    }
    if pos - sec_start != 2 || bytes.get(pos) != Some(&b']') {
        return None;
    }
    let secs = s[sec_start..pos].parse::<u8>().ok()?;
    if secs > 59 {
        return None;
    }
    Some(pos + 1)
}

fn split_line_ending(line: &str) -> (&str, &str) {
    if let Some(stripped) = line.strip_suffix("\r\n") {
        (stripped, "\r\n")
    } else if let Some(stripped) = line.strip_suffix('\n') {
        (stripped, "\n")
    } else {
        (line, "")
    }
}

fn parse_opening_fence(line: &str) -> Option<Fence> {
    let trimmed = strip_up_to_three_spaces(line);
    let marker = trimmed.chars().next()?;
    if marker != '`' && marker != '~' {
        return None;
    }
    let len = trimmed.bytes().take_while(|&b| b == marker as u8).count();
    if len < 3 {
        return None;
    }
    if marker == '`' && trimmed[len..].contains('`') {
        return None;
    }
    Some(Fence { marker, len })
}

fn is_closing_fence(line: &str, active: Fence) -> bool {
    let trimmed = strip_up_to_three_spaces(line);
    let count = trimmed
        .bytes()
        .take_while(|&b| b == active.marker as u8)
        .count();
    count >= active.len && trimmed[count..].bytes().all(|b| b == b' ' || b == b'\t')
}

fn strip_up_to_three_spaces(line: &str) -> &str {
    let spaces = line.bytes().take(3).take_while(|&b| b == b' ').count();
    &line[spaces..]
}

fn find_closing_backticks(bytes: &[u8], start: usize, tick_len: usize) -> Option<usize> {
    let mut j = start;
    while j < bytes.len() {
        if bytes[j] == b'`' {
            let run = bytes[j..].iter().take_while(|&&b| b == b'`').count();
            if run == tick_len {
                return Some(j + run);
            }
            j += run;
        } else {
            j += 1;
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contracts::{Meeting, MeetingStatus, Track, TranscriptSegment};

    fn detail_with(raw_notes: &str, end_ms: i64) -> MeetingDetail {
        MeetingDetail {
            meeting: Meeting {
                id: "m-1".into(),
                title: "Planning".into(),
                created_at: "2026-12-24T10:00:00Z".into(),
                duration_sec: (end_ms / 1_000) as u32,
                audio_path: None,
                audio_expires_at: None,
                status: MeetingStatus::Ready,
                vault_path: "/tmp/m-1.md".into(),
                local_only: false,
                space: String::new(),
                audio_layout: Default::default(),
                kind: Default::default(),
            },
            raw_notes: raw_notes.into(),
            enhanced_notes: None,
            segments: vec![TranscriptSegment {
                id: "s1".into(),
                meeting_id: "m-1".into(),
                track: Track::Me,
                speaker_label: "Me".into(),
                start_ms: 0,
                end_ms,
                text: "Discussion.".into(),
                is_final: true,
            }],
            anchors: Vec::new(),
            speakers: Vec::new(),
            attendees: Vec::new(),
            enhanced_origins: Vec::new(),
        }
    }

    #[test]
    fn strips_marks_in_lists_nested_checkboxes_tables_headings_quotes_and_keeps_code() {
        let raw = "\
- budget approved for infrastructure
- ship onboarding flow
- write rollout checklist
- keep café budget
- nested follow up item
- quoted decision stands
- Alice launch Friday";
        let detail = detail_with(raw, 120_000);
        let response = "\
## {me} Summary
- {me} Budget approved for infrastructure [00:10]
  * {ME} Nested follow up item
- [ ] {Me} Ship onboarding flow [00:20]
- [x] {me} {mE} Write rollout checklist
> {me} Quoted decision stands
| Owner | Task |
| --- | :---: |
| Alice | {me} launch Friday |
- Use `{me}` inside inline code literally
---
```markdown
- {me} Budget approved for infrastructure
```
~~~text
{ME} Keep this untouched
~~~
- {me} Keep café budget [01:30]
- AI summary line [00:40]";

        let parsed = parse_enhanced(response, &detail).unwrap();
        assert_eq!(
            parsed.markdown,
            "\
## Summary
- Budget approved for infrastructure [00:10]
  * Nested follow up item
- [ ] Ship onboarding flow [00:20]
- [x] Write rollout checklist
> Quoted decision stands
| Owner | Task |
| --- | :---: |
| Alice | launch Friday |
- Use `{me}` inside inline code literally
---
```markdown
- {me} Budget approved for infrastructure
```
~~~text
{ME} Keep this untouched
~~~
- Keep café budget [01:30]
- AI summary line [00:40]"
        );

        let origins = line_origins_for(&parsed.markdown, &parsed.user_lines);
        let lines: Vec<&str> = parsed.markdown.lines().collect();
        assert_eq!(origins.len(), lines.len());

        assert_eq!(origins[0], LineOrigin::Neutral); // ## Summary (heading even though marked)
        assert_eq!(origins[1], LineOrigin::User); // budget approved
        assert_eq!(origins[2], LineOrigin::User); // nested follow up
        assert_eq!(origins[3], LineOrigin::User); // [ ] ship onboarding
        assert_eq!(origins[4], LineOrigin::User); // [x] {me} {mE} write rollout
        assert_eq!(origins[5], LineOrigin::User); // > quoted decision
        assert_eq!(origins[6], LineOrigin::Ai); // | Owner | Task |
        assert_eq!(origins[7], LineOrigin::Neutral); // | --- | :---: |
        assert_eq!(origins[8], LineOrigin::User); // | Alice | launch Friday |
        assert_eq!(origins[9], LineOrigin::Ai); // inline code untouched, not marked
        assert_eq!(origins[10], LineOrigin::Neutral); // ---
        assert_eq!(origins[11], LineOrigin::Ai); // ```markdown
        assert_eq!(origins[12], LineOrigin::Ai); // inside backtick fence
        assert_eq!(origins[13], LineOrigin::Ai); // ```
        assert_eq!(origins[14], LineOrigin::Ai); // ~~~text
        assert_eq!(origins[15], LineOrigin::Ai); // inside tilde fence
        assert_eq!(origins[16], LineOrigin::Ai); // ~~~
        assert_eq!(origins[17], LineOrigin::User); // Keep café budget
        assert_eq!(origins[18], LineOrigin::Ai); // AI summary line
    }

    #[test]
    fn false_mark_without_enough_matching_words_is_rejected_and_stripped() {
        let detail = detail_with("- finalize quarterly hiring plan", 60_000);
        // Shares only 1 of 4 words ("plan") -> 1*2 < 4 -> rejected.
        let response =
            "- {me} Completely unrelated plan [00:10]\n- {me} Quarterly hiring updated [00:20]";
        let parsed = parse_enhanced(response, &detail).unwrap();
        assert!(!parsed.markdown.contains("{me}"));
        let origins = line_origins_for(&parsed.markdown, &parsed.user_lines);
        assert_eq!(origins, vec![LineOrigin::Ai, LineOrigin::User]);
    }

    #[test]
    fn repeated_line_tracks_exact_occurrence() {
        let detail = detail_with("- follow up", 60_000);
        let response = "- Follow up\n- {me} Follow up\n- Follow up [00:10]";
        let parsed = parse_enhanced(response, &detail).unwrap();
        assert_eq!(parsed.user_lines, vec![UserLine("follow up".into(), 1)]);
        let origins = line_origins_for(&parsed.markdown, &parsed.user_lines);
        assert_eq!(
            origins,
            vec![LineOrigin::Ai, LineOrigin::User, LineOrigin::Ai]
        );
    }

    #[test]
    fn short_word_raw_line_requires_exact_normalized_text() {
        let detail = detail_with("- [00:05] OK\n- Q4", 60_000);
        let response = "- {me} OK [00:10]\n- {me} OK sure\n- {me} q4";
        let parsed = parse_enhanced(response, &detail).unwrap();
        let origins = line_origins_for(&parsed.markdown, &parsed.user_lines);
        assert_eq!(
            origins,
            vec![LineOrigin::User, LineOrigin::Ai, LineOrigin::User]
        );
    }

    #[test]
    fn unicode_words_counted_by_character_length_and_lowercased() {
        let detail = detail_with("- Überprüfung für März [00:12]\n- éà", 60_000);
        // "éà" is 4 bytes but only 2 characters, so it must match exact normalized text.
        let response = "- {me} überprüfung für märz abgeschlossen\n- {me} éà extra\n- {me} ÉÀ";
        let parsed = parse_enhanced(response, &detail).unwrap();
        let origins = line_origins_for(&parsed.markdown, &parsed.user_lines);
        assert_eq!(
            origins,
            vec![LineOrigin::User, LineOrigin::Ai, LineOrigin::User]
        );
    }

    #[test]
    fn empty_raw_notes_never_produce_user_lines() {
        let detail = detail_with("   \n  ", 60_000);
        let response = "- {me} Everything looks great [00:10]";
        let parsed = parse_enhanced(response, &detail).unwrap();
        assert_eq!(parsed.markdown, "- Everything looks great [00:10]");
        assert!(parsed.user_lines.is_empty());
        assert_eq!(
            line_origins_for(&parsed.markdown, &parsed.user_lines),
            vec![LineOrigin::Ai]
        );
    }

    #[test]
    fn edit_above_preserves_origin_and_edit_on_line_turns_ai() {
        let detail = detail_with("- budget approved today", 60_000);
        let response = "- {me} Budget approved today [00:10]\n- Extra context [00:20]";
        let parsed = parse_enhanced(response, &detail).unwrap();

        let edited_above = format!("# Added heading\n\nAdded paragraph\n{}", parsed.markdown);
        assert_eq!(
            line_origins_for(&edited_above, &parsed.user_lines),
            vec![
                LineOrigin::Neutral,
                LineOrigin::Neutral,
                LineOrigin::Ai,
                LineOrigin::User,
                LineOrigin::Ai,
            ]
        );

        let edited_line = parsed
            .markdown
            .replace("Budget approved today", "Budget rejected today");
        assert_eq!(
            line_origins_for(&edited_line, &parsed.user_lines),
            vec![LineOrigin::Ai, LineOrigin::Ai]
        );
    }

    #[test]
    fn invalid_citations_are_still_stripped_before_provenance() {
        let detail = detail_with("- budget approved", 30_000);
        let response = "- {me} Budget approved [99:00].";
        let parsed = parse_enhanced(response, &detail).unwrap();
        assert_eq!(parsed.markdown, "- Budget approved.");
        assert_eq!(
            line_origins_for(&parsed.markdown, &parsed.user_lines),
            vec![LineOrigin::User]
        );
    }
}
