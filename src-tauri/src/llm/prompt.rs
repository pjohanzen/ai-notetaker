//! Grounded prompt builder combining raw notes, anchor timestamps and transcript.

use std::collections::BTreeMap;

use crate::contracts::{AppError, AppResult, GlossaryTerm, MeetingDetail, TranscriptSegment};

use super::Prompt;

const SYSTEM_PROMPT: &str = "\
You are a meticulous meeting note enhancer. Your job is to turn raw meeting notes and a dual-track transcript into clean, faithful, enhanced Markdown notes.

Rules:
1. Preserve the user's phrasing and intent from raw notes as priority anchors. Keep their topics, wording, and emphasis central rather than replacing them with generic summaries.
2. Expand strictly from the provided transcript evidence. Include zero invented facts, names, dates, decisions, or numbers that are not explicitly present in the transcript or raw notes.
3. Attach [MM:SS] citations from the transcript to every supported claim (minutes are uncapped, so 1h15m30s is [75:30]). Only cite timestamps that appear in or fall within the provided transcript.
4. If a raw note line has no supporting transcript evidence, explicitly flag it (for example: `(no transcript evidence)`) instead of fabricating support or silently dropping the line.
5. Output clean Markdown only. Do not include raw HTML or commentary outside the notes.";

/// Formats meeting time in milliseconds as `[MM:SS]` with uncapped minutes.
pub(crate) fn format_timestamp(ms: i64) -> String {
    let total_sec = ms.max(0) / 1_000;
    let mins = total_sec / 60;
    let secs = total_sec % 60;
    format!("[{mins:02}:{secs:02}]")
}

/// Returns final non-empty transcript segments stably ordered by `start_ms`.
pub(crate) fn final_segments(detail: &MeetingDetail) -> Vec<&TranscriptSegment> {
    let mut segments: Vec<&TranscriptSegment> = detail
        .segments
        .iter()
        .filter(|seg| seg.is_final && !seg.text.trim().is_empty())
        .collect();
    segments.sort_by_key(|seg| seg.start_ms);
    segments
}

pub(crate) fn build_prompt(detail: &MeetingDetail, glossary: &[GlossaryTerm]) -> AppResult<Prompt> {
    Ok(Prompt {
        system: SYSTEM_PROMPT.to_owned(),
        user: grounding(detail, glossary)?,
    })
}

/// Meeting context, raw notes with their anchor times, and the transcript.
pub(crate) fn grounding(detail: &MeetingDetail, _glossary: &[GlossaryTerm]) -> AppResult<String> {
    let segments = final_segments(detail);
    if segments.is_empty() {
        return Err(AppError::InvalidInput(
            "Cannot enhance notes without a final transcript to ground in.".into(),
        ));
    }

    let mut anchors_by_line: BTreeMap<u32, Vec<i64>> = BTreeMap::new();
    for anchor in &detail.anchors {
        let times = anchors_by_line.entry(anchor.line_index).or_default();
        if !times.contains(&anchor.timestamp_ms) {
            times.push(anchor.timestamp_ms);
        }
    }
    for times in anchors_by_line.values_mut() {
        times.sort_unstable();
    }

    let mut user = String::new();
    user.push_str("# Meeting Context\n");
    user.push_str(&format!(
        "Title: {}\n",
        detail.meeting.title.replace(['\r', '\n'], " ").trim()
    ));
    user.push_str(&format!("Date: {}\n\n", detail.meeting.created_at.trim()));

    user.push_str("## Raw Notes\n");
    if detail.raw_notes.trim().is_empty() {
        user.push_str("(none)\n");
    } else {
        for (idx, line) in detail.raw_notes.lines().enumerate() {
            let line_index = u32::try_from(idx).ok();
            if let Some(times) = line_index.and_then(|i| anchors_by_line.get(&i)) {
                let stamps = times
                    .iter()
                    .map(|&ms| format_timestamp(ms))
                    .collect::<Vec<_>>()
                    .join(" ");
                user.push_str(&format!("{stamps} {line}\n"));
            } else {
                user.push_str(line);
                user.push('\n');
            }
        }
    }

    user.push_str("\n## Transcript\n");
    for seg in segments {
        let stamp = format_timestamp(seg.start_ms);
        let speaker = seg.speaker_label.trim();
        let text = collapse_newlines(seg.text.trim());
        user.push_str(&format!("{stamp} {speaker}: {text}\n"));
    }

    Ok(user)
}

fn collapse_newlines(text: &str) -> String {
    text.replace("\r\n", " ").replace(['\n', '\r'], " ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contracts::{Meeting, MeetingStatus, NoteAnchor, Track};

    fn sample_meeting() -> Meeting {
        Meeting {
            id: "m-1".into(),
            title: "Q4 Planning".into(),
            created_at: "2026-12-23T09:00:00Z".into(),
            duration_sec: 4_560,
            audio_path: None,
            audio_expires_at: None,
            status: MeetingStatus::Ready,
            vault_path: "/tmp/m-1.md".into(),
            local_only: false,
            space: String::new(),
            audio_layout: Default::default(),
        }
    }

    fn seg(
        id: &str,
        speaker: &str,
        start_ms: i64,
        end_ms: i64,
        text: &str,
        is_final: bool,
    ) -> TranscriptSegment {
        TranscriptSegment {
            id: id.into(),
            meeting_id: "m-1".into(),
            track: if speaker == "Me" {
                Track::Me
            } else {
                Track::Others
            },
            speaker_label: speaker.into(),
            start_ms,
            end_ms,
            text: text.into(),
            is_final,
        }
    }

    #[test]
    fn format_timestamp_does_not_cap_minutes() {
        assert_eq!(format_timestamp(-500), "[00:00]");
        assert_eq!(format_timestamp(0), "[00:00]");
        assert_eq!(format_timestamp(5_999), "[00:05]");
        assert_eq!(format_timestamp(60_000), "[01:00]");
        assert_eq!(format_timestamp(4_530_000), "[75:30]");
        assert_eq!(format_timestamp(6_005_000), "[100:05]");
    }

    #[test]
    fn rejects_empty_or_interim_only_transcript() {
        let empty = MeetingDetail {
            meeting: sample_meeting(),
            raw_notes: "- check budget".into(),
            enhanced_notes: None,
            segments: vec![],
            anchors: vec![],
            speakers: Vec::new(),
            attendees: Vec::new(),
            enhanced_origins: Vec::new(),
        };
        assert!(matches!(
            build_prompt(&empty, &[]),
            Err(AppError::InvalidInput(_))
        ));

        let interim_only = MeetingDetail {
            segments: vec![
                seg("1", "Me", 0, 2_000, "hello", false),
                seg("2", "Others", 2_000, 4_000, "   ", true),
            ],
            ..empty
        };
        assert!(matches!(
            build_prompt(&interim_only, &[]),
            Err(AppError::InvalidInput(_))
        ));
    }

    #[test]
    fn builds_grounded_prompt_with_anchors_and_uncapped_timestamps() {
        let detail = MeetingDetail {
            meeting: sample_meeting(),
            raw_notes: "- budget approved\n- unanchored follow-up".into(),
            enhanced_notes: None,
            segments: vec![
                seg(
                    "2",
                    "Speaker 1",
                    4_530_000,
                    4_535_000,
                    "Ship on Monday.",
                    true,
                ),
                seg("1", "Me", 12_000, 15_000, "Budget is approved.", true),
                seg("3", "Me", 16_000, 17_000, "interim ignore", false),
            ],
            anchors: vec![
                NoteAnchor {
                    id: "a1".into(),
                    meeting_id: "m-1".into(),
                    line_index: 0,
                    timestamp_ms: 12_000,
                },
                NoteAnchor {
                    id: "a2".into(),
                    meeting_id: "m-1".into(),
                    line_index: 0,
                    timestamp_ms: 4_530_000,
                },
            ],
            speakers: Vec::new(),
            attendees: Vec::new(),
            enhanced_origins: Vec::new(),
        };

        let prompt = build_prompt(&detail, &[]).unwrap();

        // System prompt grounding rules.
        let sys_lower = prompt.system.to_lowercase();
        assert!(sys_lower.contains("preserve") && sys_lower.contains("anchor"));
        assert!(sys_lower.contains("zero invented") || sys_lower.contains("strictly"));
        assert!(prompt.system.contains("[MM:SS]"));
        assert!(sys_lower.contains("no supporting transcript evidence"));
        assert!(sys_lower.contains("markdown"));
        assert!(sys_lower.contains("do not include raw html"));

        // User prompt contents.
        assert!(prompt.user.contains("Q4 Planning"));
        assert!(prompt.user.contains("2026-12-23T09:00:00Z"));
        assert!(prompt.user.contains("[00:12] [75:30] - budget approved"));
        assert!(prompt.user.contains("- unanchored follow-up"));
        assert!(!prompt.user.contains("interim ignore"));

        // Transcript lines ordered chronologically with uncapped minutes.
        let first_pos = prompt.user.find("[00:12] Me: Budget is approved.").unwrap();
        let second_pos = prompt
            .user
            .find("[75:30] Speaker 1: Ship on Monday.")
            .unwrap();
        assert!(first_pos < second_pos);
    }

    #[test]
    fn handles_empty_raw_notes_when_transcript_exists() {
        let detail = MeetingDetail {
            meeting: sample_meeting(),
            raw_notes: "   ".into(),
            enhanced_notes: None,
            segments: vec![seg("1", "Me", 0, 5_000, "Kickoff done.", true)],
            anchors: vec![],
            speakers: Vec::new(),
            attendees: Vec::new(),
            enhanced_origins: Vec::new(),
        };

        let prompt = build_prompt(&detail, &[]).unwrap();
        assert!(prompt.user.contains("(none)"));
        assert!(prompt.user.contains("[00:00] Me: Kickoff done."));
    }
}
