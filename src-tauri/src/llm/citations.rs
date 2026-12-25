//! Response validation: strips out-of-range `[MM:SS]` citations outside code spans/blocks.

use crate::contracts::{AppError, AppResult, MeetingDetail};

use super::prompt::final_segments;

#[derive(Clone, Copy)]
struct Fence {
    marker: char,
    len: usize,
}

pub(crate) fn validate_response(response: &str, detail: &MeetingDetail) -> AppResult<String> {
    if response.trim().is_empty() {
        return Err(AppError::Llm(
            "The model returned an empty response.".into(),
        ));
    }

    let max_final_end_ms = final_segments(detail)
        .into_iter()
        .map(|seg| seg.end_ms.max(seg.start_ms).max(0))
        .max();

    let mut out = String::with_capacity(response.len());
    let mut fence: Option<Fence> = None;

    for raw_line in response.split_inclusive('\n') {
        let (body, ending) = split_line_ending(raw_line);
        if let Some(active) = fence {
            out.push_str(raw_line);
            if is_closing_fence(body, active) {
                fence = None;
            }
            continue;
        }
        if let Some(opened) = parse_opening_fence(body) {
            fence = Some(opened);
            out.push_str(raw_line);
            continue;
        }

        out.push_str(&strip_out_of_range_citations(body, max_final_end_ms));
        out.push_str(ending);
    }

    if out.trim().is_empty() {
        return Err(AppError::Llm(
            "The model returned no usable content after removing invalid citations.".into(),
        ));
    }
    Ok(out)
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

/// CommonMark fenced code block opener: up to 3 leading spaces, then 3+ `` ` `` or `~`.
fn parse_opening_fence(line: &str) -> Option<Fence> {
    let trimmed = strip_up_to_three_spaces(line);
    let mut chars = trimmed.chars();
    let marker = chars.next()?;
    if marker != '`' && marker != '~' {
        return None;
    }
    let len = trimmed.bytes().take_while(|&b| b == marker as u8).count();
    if len < 3 {
        return None;
    }
    // Backtick info strings may not contain backticks (CommonMark 4.5).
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
    if count < active.len {
        return false;
    }
    trimmed[count..].bytes().all(|b| b == b' ' || b == b'\t')
}

fn strip_up_to_three_spaces(line: &str) -> &str {
    let spaces = line.bytes().take(3).take_while(|&b| b == b' ').count();
    &line[spaces..]
}

fn strip_out_of_range_citations(line: &str, max_final_end_ms: Option<i64>) -> String {
    let bytes = line.as_bytes();
    let mut out = String::with_capacity(line.len());
    let mut i = 0;
    let mut modified = false;

    while i < bytes.len() {
        // Leave matched inline code spans completely untouched.
        if bytes[i] == b'`' {
            let tick_len = bytes[i..].iter().take_while(|&&b| b == b'`').count();
            if let Some(end) = find_closing_backticks(bytes, i + tick_len, tick_len) {
                out.push_str(&line[i..end]);
                i = end;
                continue;
            }
            out.push_str(&line[i..i + tick_len]);
            i += tick_len;
            continue;
        }

        if bytes[i] == b'['
            && let Some((end, citation_ms)) = parse_citation(&line[i..])
        {
            let in_range = match (citation_ms, max_final_end_ms) {
                (Some(ms), Some(max_ms)) => ms <= max_ms,
                _ => false,
            };
            if in_range {
                out.push_str(&line[i..i + end]);
                i += end;
                continue;
            }

            modified = true;
            i += end;
            let next_char = line[i..].chars().next();
            match next_char {
                None | Some('.' | ',' | ';' | ':' | '!' | '?' | ')' | ']') => {
                    trim_trailing_hspaces(&mut out);
                }
                Some(ch @ (' ' | '\t')) if out.is_empty() || ends_with_hspace(&out) => {
                    i += ch.len_utf8();
                }
                _ => {}
            }
            continue;
        }

        if let Some(ch) = line[i..].chars().next() {
            out.push(ch);
            i += ch.len_utf8();
        } else {
            break;
        }
    }

    if modified {
        trim_trailing_hspaces(&mut out);
    }
    out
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

/// Parses a `[MM:SS]` citation at the start of `s` (2+ minute digits, seconds `00..=59`).
/// Returns `(byte_len, Option<timestamp_ms>)`, where `None` means valid format that overflows `i64`.
fn parse_citation(s: &str) -> Option<(usize, Option<i64>)> {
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
    if min_end - min_start < 2 {
        return None;
    }

    if bytes.get(pos) != Some(&b':') {
        return None;
    }
    pos += 1;

    let sec_start = pos;
    while pos < bytes.len() && bytes[pos].is_ascii_digit() {
        pos += 1;
    }
    let sec_end = pos;
    if sec_end - sec_start != 2 {
        return None;
    }

    if bytes.get(pos) != Some(&b']') {
        return None;
    }
    pos += 1;

    let secs = s[sec_start..sec_end].parse::<i64>().ok()?;
    if secs > 59 {
        return None;
    }

    let timestamp_ms = s[min_start..min_end]
        .parse::<i64>()
        .ok()
        .and_then(|mins| mins.checked_mul(60))
        .and_then(|total_secs| total_secs.checked_add(secs))
        .and_then(|total_secs| total_secs.checked_mul(1_000));

    Some((pos, timestamp_ms))
}

fn ends_with_hspace(s: &str) -> bool {
    s.ends_with(' ') || s.ends_with('\t')
}

fn trim_trailing_hspaces(s: &mut String) {
    while ends_with_hspace(s) {
        s.pop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contracts::{Meeting, MeetingStatus, Track, TranscriptSegment};

    fn detail_with_max_end(end_ms: i64) -> MeetingDetail {
        MeetingDetail {
            meeting: Meeting {
                id: "m-1".into(),
                title: "Long Sync".into(),
                created_at: "2026-12-23T09:00:00Z".into(),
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
            raw_notes: String::new(),
            enhanced_notes: None,
            segments: vec![TranscriptSegment {
                id: "s1".into(),
                meeting_id: "m-1".into(),
                track: Track::Me,
                speaker_label: "Me".into(),
                start_ms: 0,
                end_ms,
                text: "Discussion content.".into(),
                is_final: true,
            }],
            anchors: vec![],
            speakers: Vec::new(),
            attendees: Vec::new(),
            enhanced_origins: Vec::new(),
        }
    }

    #[test]
    fn keeps_valid_citations_including_uncapped_minutes() {
        let detail = detail_with_max_end(4_530_000); // [75:30]
        let input = "- Start [00:00]\n- Peak [75:30].";
        let result = validate_response(input, &detail).unwrap();
        assert_eq!(result, input);
    }

    #[test]
    fn strips_out_of_range_citations_with_clean_spacing() {
        let detail = detail_with_max_end(60_000); // [01:00]
        let input = "\
- Exact boundary [01:00] kept.
- Mid sentence [01:01] removed cleanly.
- Before punctuation [02:00].
- Before comma [02:00], next clause.
- Adjacent invalid [02:00] [03:00].
- Mixed valid then invalid [00:30] [02:00]
- Mixed invalid then valid [02:00] [00:30].
- No-space adjacent [02:00][03:00]!
- Invalid then valid no space [02:00][00:30]
- Leading [02:00] text stays.
- List item [02:00] ";
        let expected = "\
- Exact boundary [01:00] kept.
- Mid sentence removed cleanly.
- Before punctuation.
- Before comma, next clause.
- Adjacent invalid.
- Mixed valid then invalid [00:30]
- Mixed invalid then valid [00:30].
- No-space adjacent!
- Invalid then valid no space [00:30]
- Leading text stays.
- List item";
        let result = validate_response(input, &detail).unwrap();
        assert_eq!(result, expected);
    }

    #[test]
    fn ignores_citations_inside_inline_and_fenced_code() {
        let detail = detail_with_max_end(30_000); // [00:30]
        let input = "\
Use `[99:00]` or ``[88:00]`` as examples, not [99:00].

```markdown
- Example [99:00] inside backtick fence
```

~~~text
- Example [77:00] inside tilde fence
~~~

After fence [99:00].";
        let expected = "\
Use `[99:00]` or ``[88:00]`` as examples, not.

```markdown
- Example [99:00] inside backtick fence
```

~~~text
- Example [77:00] inside tilde fence
~~~

After fence.";
        let result = validate_response(input, &detail).unwrap();
        assert_eq!(result, expected);
    }

    #[test]
    fn preserves_non_citation_brackets_including_invalid_seconds() {
        let detail = detail_with_max_end(30_000);
        let input = "Keep [99:99], [1:23], [12:3], [12:345], [00:01:02], and [note].";
        let result = validate_response(input, &detail).unwrap();
        assert_eq!(result, input);
    }

    #[test]
    fn strips_overflowing_minute_citations_without_panicking() {
        let detail = detail_with_max_end(30_000);
        let input = "Text [99999999999999999999999999:00].";
        let result = validate_response(input, &detail).unwrap();
        assert_eq!(result, "Text.");
    }

    #[test]
    fn preserves_crlf_and_rejects_empty_or_citation_only_responses() {
        let detail = detail_with_max_end(30_000);
        let crlf = validate_response("- Ok [00:10]\r\n- Drop [05:00]\r\n", &detail).unwrap();
        assert_eq!(crlf, "- Ok [00:10]\r\n- Drop\r\n");

        assert!(matches!(
            validate_response("   \n\t ", &detail),
            Err(AppError::Llm(_))
        ));
        assert!(matches!(
            validate_response("[05:00] [06:00]", &detail),
            Err(AppError::Llm(_))
        ));
    }

    #[test]
    fn unmatched_backtick_does_not_suppress_citation_stripping() {
        let detail = detail_with_max_end(30_000);
        let result = validate_response("Stray ` tick then [05:00].", &detail).unwrap();
        assert_eq!(result, "Stray ` tick then.");
    }
}
