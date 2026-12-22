//! Chunking meetings (transcript, raw notes, enhanced notes) into `meeting_chunks`.

use std::collections::BTreeMap;

use aws_lc_rs::digest;

use crate::contracts::{AppResult, MeetingDetail, SpeakerMatchState, TranscriptSegment};
use crate::storage::Store;

use super::{ChunkDraft, ChunkSource};

const TARGET_CHUNK_CHARS: usize = 900;
const PAUSE_BREAK_MS: i64 = 20_000;

pub(super) fn index_meeting(store: &Store, meeting_id: &str) -> AppResult<()> {
    let detail = store.meeting(meeting_id)?;
    let chunks = chunk_meeting(&detail);
    store.replace_meeting_chunks(meeting_id, &chunks)
}

pub(super) fn index_missing(store: &Store) -> AppResult<u32> {
    let missing = store.list_unindexed_ready_meetings()?;
    let mut indexed: u32 = 0;
    for meeting_id in missing {
        match index_meeting(store, &meeting_id) {
            Ok(()) => indexed = indexed.saturating_add(1),
            Err(error) => {
                // Never print meeting content.
                eprintln!("memory: could not index meeting {meeting_id}: {error}");
            }
        }
    }
    Ok(indexed)
}

pub(super) fn sha256_hex(text: &str) -> String {
    let hash = digest::digest(&digest::SHA256, text.as_bytes());
    let bytes = hash.as_ref();
    let mut hex = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        use std::fmt::Write;
        let _ = write!(&mut hex, "{b:02x}");
    }
    hex
}

pub(super) fn chunk_meeting(detail: &MeetingDetail) -> Vec<ChunkDraft> {
    let mut chunks = Vec::new();
    chunks.extend(chunk_transcript(detail));

    let mut anchors_by_line: BTreeMap<u32, i64> = BTreeMap::new();
    for anchor in &detail.anchors {
        anchors_by_line
            .entry(anchor.line_index)
            .and_modify(|existing| *existing = (*existing).min(anchor.timestamp_ms))
            .or_insert(anchor.timestamp_ms);
    }
    chunks.extend(chunk_notes(
        &detail.raw_notes,
        ChunkSource::Notes,
        Some(&anchors_by_line),
    ));

    if let Some(ref enhanced) = detail.enhanced_notes {
        chunks.extend(chunk_notes(enhanced, ChunkSource::Enhanced, None));
    }

    chunks
}

fn resolved_speaker_name<'a>(detail: &'a MeetingDetail, label: &'a str) -> &'a str {
    if label == "Me" {
        return "Me";
    }
    detail
        .speakers
        .iter()
        .find(|s| {
            s.label == label
                && matches!(
                    s.state,
                    SpeakerMatchState::Auto | SpeakerMatchState::Confirmed
                )
        })
        .and_then(|s| s.speaker_name.as_deref())
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .unwrap_or(label)
}

fn collapse_newlines(text: &str) -> String {
    text.replace("\r\n", " ").replace(['\n', '\r'], " ")
}

fn chunk_transcript(detail: &MeetingDetail) -> Vec<ChunkDraft> {
    let mut segments: Vec<&TranscriptSegment> = detail
        .segments
        .iter()
        .filter(|seg| seg.is_final && !seg.text.trim().is_empty())
        .collect();
    segments.sort_by_key(|seg| seg.start_ms);

    if segments.is_empty() {
        return Vec::new();
    }

    struct FormattedTurn {
        line: String,
        char_len: usize,
        start_ms: i64,
        end_ms: i64,
    }

    let turns: Vec<FormattedTurn> = segments
        .into_iter()
        .map(|seg| {
            let speaker = resolved_speaker_name(detail, &seg.speaker_label);
            let text = collapse_newlines(seg.text.trim());
            let line = format!("{speaker}: {text}");
            let char_len = line.chars().count();
            FormattedTurn {
                line,
                char_len,
                start_ms: seg.start_ms,
                end_ms: seg.end_ms.max(seg.start_ms),
            }
        })
        .collect();

    let mut out = Vec::new();
    let mut current: Vec<&FormattedTurn> = Vec::new();
    let mut current_len: usize = 0;

    let flush = |batch: &[&FormattedTurn], out: &mut Vec<ChunkDraft>| {
        if batch.is_empty() {
            return;
        }
        let text = batch
            .iter()
            .map(|t| t.line.as_str())
            .collect::<Vec<_>>()
            .join("\n");
        let start_ms = batch.first().map(|t| t.start_ms);
        let end_ms = batch.iter().map(|t| t.end_ms).max();
        let content_hash = sha256_hex(&text);
        let ordinal = out.len() as i64;
        out.push(ChunkDraft {
            source: ChunkSource::Transcript,
            ordinal,
            start_ms,
            end_ms,
            text,
            content_hash,
        });
    };

    for turn in &turns {
        if let Some(prev) = current.last() {
            let gap = turn.start_ms.saturating_sub(prev.end_ms);
            if gap > PAUSE_BREAK_MS {
                flush(&current, &mut out);
                current.clear();
                current_len = 0;
            } else {
                let candidate_len = current_len + 1 + turn.char_len;
                if candidate_len > TARGET_CHUNK_CHARS {
                    flush(&current, &mut out);
                    // Carry one segment of overlap when it came from a multi-segment chunk
                    // and is small enough not to blow past the target size on its own.
                    let overlap = if current.len() > 1 {
                        current
                            .last()
                            .copied()
                            .filter(|t| t.char_len < TARGET_CHUNK_CHARS)
                    } else {
                        None
                    };
                    current.clear();
                    current_len = 0;
                    if let Some(ov) = overlap {
                        current.push(ov);
                        current_len = ov.char_len;
                    }
                }
            }
        }

        if !current.is_empty() {
            current_len += 1;
        }
        current_len += turn.char_len;
        current.push(turn);
    }

    flush(&current, &mut out);
    out
}

fn is_heading(line: &str) -> bool {
    let trimmed = line.trim_start_matches(' ');
    let leading_spaces = line.len() - trimmed.len();
    if leading_spaces > 3 {
        return false;
    }
    let hashes = trimmed.bytes().take_while(|&b| b == b'#').count();
    (1..=6).contains(&hashes)
        && trimmed
            .as_bytes()
            .get(hashes)
            .is_some_and(|b| matches!(b, b' ' | b'\t'))
}

fn is_top_level_bullet(line: &str) -> bool {
    let bytes = line.as_bytes();
    if bytes.len() >= 2
        && matches!(bytes[0], b'-' | b'*' | b'+')
        && matches!(bytes[1], b' ' | b'\t')
    {
        return true;
    }
    let digits = bytes.iter().take_while(|b| b.is_ascii_digit()).count();
    digits > 0
        && bytes.get(digits).is_some_and(|&b| b == b'.' || b == b')')
        && bytes
            .get(digits + 1)
            .is_some_and(|&b| matches!(b, b' ' | b'\t'))
}

fn chunk_notes(
    markdown: &str,
    source: ChunkSource,
    anchors_by_line: Option<&BTreeMap<u32, i64>>,
) -> Vec<ChunkDraft> {
    if markdown.trim().is_empty() {
        return Vec::new();
    }

    let mut out = Vec::new();
    let mut lines: Vec<&str> = Vec::new();
    let mut char_len: usize = 0;
    let mut chunk_anchor: Option<i64> = None;
    let mut only_heading = false;

    let flush = |lines: &mut Vec<&str>,
                 char_len: &mut usize,
                 chunk_anchor: &mut Option<i64>,
                 only_heading: &mut bool,
                 out: &mut Vec<ChunkDraft>| {
        let joined = lines.join("\n");
        let text = joined.trim();
        if !text.is_empty() {
            let start_ms = match source {
                ChunkSource::Notes => *chunk_anchor,
                ChunkSource::Enhanced => first_citation_ms(text),
                ChunkSource::Transcript => None,
            };
            let content_hash = sha256_hex(text);
            let ordinal = out.len() as i64;
            out.push(ChunkDraft {
                source,
                ordinal,
                start_ms,
                end_ms: None,
                text: text.to_owned(),
                content_hash,
            });
        }
        lines.clear();
        *char_len = 0;
        *chunk_anchor = None;
        *only_heading = false;
    };

    for (idx, line) in markdown.lines().enumerate() {
        let line_len = line.chars().count();
        let line_anchor = anchors_by_line
            .and_then(|map| u32::try_from(idx).ok().and_then(|i| map.get(&i).copied()));

        if line.trim().is_empty() {
            if !lines.is_empty() && char_len >= TARGET_CHUNK_CHARS {
                flush(
                    &mut lines,
                    &mut char_len,
                    &mut chunk_anchor,
                    &mut only_heading,
                    &mut out,
                );
            } else if !lines.is_empty() {
                lines.push(line);
                char_len += 1;
            }
            continue;
        }

        let heading = is_heading(line);
        let bullet = is_top_level_bullet(line);

        let anchor_conflict = match (chunk_anchor, line_anchor) {
            (Some(existing), Some(new_ts)) => existing != new_ts,
            (None, Some(_)) => !lines.is_empty() && !only_heading,
            _ => false,
        };

        let should_flush = !lines.is_empty()
            && (heading
                || (anchor_conflict && (bullet || !only_heading))
                || (!only_heading
                    && char_len + 1 + line_len > TARGET_CHUNK_CHARS
                    && (bullet || (!line.starts_with(' ') && !line.starts_with('\t')))));

        if should_flush {
            flush(
                &mut lines,
                &mut char_len,
                &mut chunk_anchor,
                &mut only_heading,
                &mut out,
            );
        }

        if lines.is_empty() {
            only_heading = heading;
        } else {
            only_heading = false;
            char_len += 1;
        }
        if chunk_anchor.is_none() {
            chunk_anchor = line_anchor;
        }
        lines.push(line);
        char_len += line_len;
    }

    flush(
        &mut lines,
        &mut char_len,
        &mut chunk_anchor,
        &mut only_heading,
        &mut out,
    );
    out
}

/// Finds the first `[MM:SS]` citation (uncapped minutes, seconds `00..=59`) outside
/// inline code spans and fenced code blocks.
pub(super) fn first_citation_ms(markdown: &str) -> Option<i64> {
    let mut fence: Option<(char, usize)> = None;
    for line in markdown.lines() {
        if let Some((marker, len)) = fence {
            if is_closing_fence(line, marker, len) {
                fence = None;
            }
            continue;
        }
        if let Some(opened) = parse_opening_fence(line) {
            fence = Some(opened);
            continue;
        }

        let bytes = line.as_bytes();
        let mut i = 0;
        while i < bytes.len() {
            if bytes[i] == b'`' {
                let tick_len = bytes[i..].iter().take_while(|&&b| b == b'`').count();
                if let Some(end) = find_closing_backticks(bytes, i + tick_len, tick_len) {
                    i = end;
                    continue;
                }
                i += tick_len;
                continue;
            }
            if bytes[i] == b'['
                && let Some((_len, ms)) = parse_bracket_timestamp(&line[i..])
            {
                return Some(ms);
            }
            if let Some(ch) = line[i..].chars().next() {
                i += ch.len_utf8();
            } else {
                break;
            }
        }
    }
    None
}

/// Parses `[MM:SS]` at the start of `s` (2+ minute digits, uncapped, seconds `00..=59`).
pub(super) fn parse_bracket_timestamp(s: &str) -> Option<(usize, i64)> {
    let bytes = s.as_bytes();
    if bytes.first() != Some(&b'[') {
        return None;
    }
    let mut pos = 1;
    let min_start = pos;
    while pos < bytes.len() && bytes[pos].is_ascii_digit() {
        pos += 1;
    }
    let min_end = pos;
    if min_end - min_start < 2 || bytes.get(pos) != Some(&b':') {
        return None;
    }
    pos += 1;
    let sec_start = pos;
    while pos < bytes.len() && bytes[pos].is_ascii_digit() {
        pos += 1;
    }
    let sec_end = pos;
    if sec_end - sec_start != 2 || bytes.get(pos) != Some(&b']') {
        return None;
    }
    pos += 1;

    let secs = s[sec_start..sec_end].parse::<i64>().ok()?;
    if secs > 59 {
        return None;
    }
    let ms = s[min_start..min_end]
        .parse::<i64>()
        .ok()?
        .checked_mul(60)?
        .checked_add(secs)?
        .checked_mul(1_000)?;
    Some((pos, ms))
}

pub(super) fn parse_opening_fence(line: &str) -> Option<(char, usize)> {
    let spaces = line.bytes().take(3).take_while(|&b| b == b' ').count();
    let trimmed = &line[spaces..];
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
    Some((marker, len))
}

pub(super) fn is_closing_fence(line: &str, marker: char, min_len: usize) -> bool {
    let spaces = line.bytes().take(3).take_while(|&b| b == b' ').count();
    let trimmed = &line[spaces..];
    let count = trimmed.bytes().take_while(|&b| b == marker as u8).count();
    count >= min_len && trimmed[count..].bytes().all(|b| b == b' ' || b == b'\t')
}

pub(super) fn find_closing_backticks(bytes: &[u8], start: usize, tick_len: usize) -> Option<usize> {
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
