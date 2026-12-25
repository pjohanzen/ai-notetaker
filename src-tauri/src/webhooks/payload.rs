//! Compact JSON payload builders for webhook deliveries.
//!
//! Payloads never include audio, recording or vault paths, raw notes, or the transcript.

use serde::Serialize;

use crate::contracts::{
    AppError, AppResult, Attendee, Commitment, CommitmentStatus, MeetingDetail, RecipeFormat,
    RecipeRun, WebhookEvent, WebhookTrigger,
};

pub(crate) const TEST_PAYLOAD_MESSAGE: &str =
    "Test delivery from AI Notetaker. It contains no meeting data.";

#[derive(Debug, Serialize)]
struct TestPayload<'a> {
    id: &'a str,
    event: WebhookEvent,
    trigger: WebhookTrigger,
    sent_at: &'a str,
    message: &'static str,
}

#[derive(Debug, Serialize)]
struct MeetingPayload<'a> {
    id: &'a str,
    event: WebhookEvent,
    trigger: WebhookTrigger,
    sent_at: &'a str,
    meeting: MeetingSummary<'a>,
    #[serde(skip_serializing_if = "Option::is_none")]
    enhanced_notes: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    recipe: Option<RecipeSummary<'a>>,
    open_commitments: Vec<CommitmentSummary<'a>>,
}

#[derive(Debug, Serialize)]
struct MeetingSummary<'a> {
    id: &'a str,
    title: &'a str,
    created_at: &'a str,
    duration_sec: u32,
    attendees: Vec<AttendeeSummary<'a>>,
}

#[derive(Debug, Serialize)]
struct AttendeeSummary<'a> {
    name: Option<&'a str>,
    email: Option<&'a str>,
}

#[derive(Debug, Serialize)]
struct RecipeSummary<'a> {
    run_id: &'a str,
    recipe_id: &'a str,
    name: &'a str,
    format: RecipeFormat,
    output: &'a str,
    created_at: &'a str,
}

#[derive(Debug, Serialize)]
struct CommitmentSummary<'a> {
    id: &'a str,
    owner: Option<&'a str>,
    text: &'a str,
    due_hint: Option<&'a str>,
    timestamp_ms: Option<i64>,
}

/// Builds the compact JSON body for a `test` delivery. Contains no meeting data.
pub(crate) fn build_test_payload(
    delivery_id: &str,
    trigger: WebhookTrigger,
    sent_at: &str,
) -> AppResult<Vec<u8>> {
    let payload = TestPayload {
        id: delivery_id,
        event: WebhookEvent::Test,
        trigger,
        sent_at,
        message: TEST_PAYLOAD_MESSAGE,
    };
    serde_json::to_vec(&payload).map_err(|error| {
        AppError::InvalidInput(format!("Could not encode webhook payload: {error}"))
    })
}

/// Builds the compact JSON body for a `meeting.enhanced` delivery.
/// Errors if the meeting has no enhanced notes.
pub(crate) fn build_meeting_enhanced_payload(
    delivery_id: &str,
    trigger: WebhookTrigger,
    sent_at: &str,
    detail: &MeetingDetail,
    commitments: &[Commitment],
) -> AppResult<Vec<u8>> {
    let enhanced_notes = detail
        .enhanced_notes
        .as_deref()
        .filter(|notes| !notes.trim().is_empty())
        .ok_or_else(|| {
            AppError::InvalidInput(
                "Enhance this meeting's notes before sending it to a webhook.".into(),
            )
        })?;

    let payload = MeetingPayload {
        id: delivery_id,
        event: WebhookEvent::MeetingEnhanced,
        trigger,
        sent_at,
        meeting: meeting_summary(detail),
        enhanced_notes: Some(enhanced_notes),
        recipe: None,
        open_commitments: open_commitment_summaries(commitments),
    };
    serde_json::to_vec(&payload).map_err(|error| {
        AppError::InvalidInput(format!("Could not encode webhook payload: {error}"))
    })
}

/// Builds the compact JSON body for a `recipe.completed` delivery.
pub(crate) fn build_recipe_completed_payload(
    delivery_id: &str,
    trigger: WebhookTrigger,
    sent_at: &str,
    detail: &MeetingDetail,
    run: &RecipeRun,
    commitments: &[Commitment],
) -> AppResult<Vec<u8>> {
    let payload = MeetingPayload {
        id: delivery_id,
        event: WebhookEvent::RecipeCompleted,
        trigger,
        sent_at,
        meeting: meeting_summary(detail),
        enhanced_notes: None,
        recipe: Some(RecipeSummary {
            run_id: &run.id,
            recipe_id: &run.recipe_id,
            name: &run.recipe_name,
            format: run.output_format,
            output: &run.output,
            created_at: &run.created_at,
        }),
        open_commitments: open_commitment_summaries(commitments),
    };
    serde_json::to_vec(&payload).map_err(|error| {
        AppError::InvalidInput(format!("Could not encode webhook payload: {error}"))
    })
}

fn meeting_summary(detail: &MeetingDetail) -> MeetingSummary<'_> {
    MeetingSummary {
        id: &detail.meeting.id,
        title: &detail.meeting.title,
        created_at: &detail.meeting.created_at,
        duration_sec: detail.meeting.duration_sec,
        attendees: detail.attendees.iter().map(attendee_summary).collect(),
    }
}

fn attendee_summary(attendee: &Attendee) -> AttendeeSummary<'_> {
    AttendeeSummary {
        name: attendee.name.as_deref(),
        email: attendee.email.as_deref(),
    }
}

fn open_commitment_summaries(commitments: &[Commitment]) -> Vec<CommitmentSummary<'_>> {
    commitments
        .iter()
        .filter(|c| c.status == CommitmentStatus::Open)
        .map(|c| CommitmentSummary {
            id: &c.id,
            owner: c.owner.as_deref(),
            text: &c.text,
            due_hint: c.due_hint.as_deref(),
            timestamp_ms: c.timestamp_ms,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contracts::{LlmProviderKind, Meeting, MeetingStatus, Track, TranscriptSegment};

    fn sample_detail() -> MeetingDetail {
        MeetingDetail {
            meeting: Meeting {
                id: "m-42".into(),
                title: "Architecture Review".into(),
                created_at: "2026-12-24T09:00:00Z".into(),
                duration_sec: 1800,
                audio_path: Some("/Users/alice/Library/Caches/audio/secret-audio.m4a".into()),
                audio_expires_at: Some("2027-01-07T09:00:00Z".into()),
                status: MeetingStatus::Ready,
                vault_path: "/Users/alice/Documents/Vault/secret-vault-path.md".into(),
                local_only: false,
                space: String::new(),
                audio_layout: Default::default(),
                kind: Default::default(),
            },
            enhanced_origins: Vec::new(),
            raw_notes: "SECRET RAW NOTE TEXT".into(),
            enhanced_notes: Some("- Agreed on architecture [01:20]".into()),
            segments: vec![TranscriptSegment {
                id: "s-1".into(),
                meeting_id: "m-42".into(),
                track: Track::Me,
                speaker_label: "Alice".into(),
                start_ms: 80_000,
                end_ms: 85_000,
                text: "SECRET VERBATIM TRANSCRIPT LINE".into(),
                is_final: true,
            }],
            anchors: Vec::new(),
            speakers: Vec::new(),
            attendees: vec![Attendee {
                name: Some("Bob".into()),
                email: Some("bob@example.com".into()),
            }],
        }
    }

    fn sample_commitments() -> Vec<Commitment> {
        vec![
            Commitment {
                id: "c-open".into(),
                meeting_id: "m-42".into(),
                meeting_title: "Architecture Review".into(),
                owner: Some("Bob".into()),
                text: "Send RFC".into(),
                status: CommitmentStatus::Open,
                due_hint: Some("by Friday".into()),
                timestamp_ms: Some(80_000),
                created_at: "2026-12-24T09:30:00Z".into(),
            },
            Commitment {
                id: "c-done".into(),
                meeting_id: "m-42".into(),
                meeting_title: "Architecture Review".into(),
                owner: Some("Alice".into()),
                text: "Already finished".into(),
                status: CommitmentStatus::Done,
                due_hint: None,
                timestamp_ms: None,
                created_at: "2026-12-24T09:30:00Z".into(),
            },
        ]
    }

    #[test]
    fn meeting_enhanced_payload_excludes_paths_raw_notes_and_transcript() {
        let detail = sample_detail();
        let commitments = sample_commitments();
        let bytes = build_meeting_enhanced_payload(
            "del-1",
            WebhookTrigger::Manual,
            "2026-12-24T10:00:00Z",
            &detail,
            &commitments,
        )
        .unwrap();
        let text = String::from_utf8(bytes).unwrap();

        assert!(!text.contains("secret-audio.m4a"));
        assert!(!text.contains("secret-vault-path.md"));
        assert!(!text.contains("audio_path"));
        assert!(!text.contains("vault_path"));
        assert!(!text.contains("SECRET RAW NOTE TEXT"));
        assert!(!text.contains("SECRET VERBATIM TRANSCRIPT LINE"));
        assert!(!text.contains("Already finished"));

        let value: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(value["id"], "del-1");
        assert_eq!(value["event"], "meeting.enhanced");
        assert_eq!(value["trigger"], "manual");
        assert_eq!(value["sent_at"], "2026-12-24T10:00:00Z");
        assert_eq!(value["meeting"]["id"], "m-42");
        assert_eq!(value["meeting"]["duration_sec"], 1800);
        assert_eq!(value["enhanced_notes"], "- Agreed on architecture [01:20]");
        assert!(value.get("recipe").is_none());
        assert_eq!(value["open_commitments"].as_array().unwrap().len(), 1);
        assert_eq!(value["open_commitments"][0]["id"], "c-open");
    }

    #[test]
    fn meeting_enhanced_payload_requires_enhanced_notes() {
        let mut detail = sample_detail();
        detail.enhanced_notes = None;
        let err = build_meeting_enhanced_payload(
            "del-1",
            WebhookTrigger::Manual,
            "2026-12-24T10:00:00Z",
            &detail,
            &[],
        )
        .unwrap_err();
        assert!(matches!(err, AppError::InvalidInput(_)));
    }

    #[test]
    fn recipe_completed_payload_includes_recipe_and_excludes_paths_and_transcript() {
        let detail = sample_detail();
        let run = RecipeRun {
            id: "run-1".into(),
            meeting_id: "m-42".into(),
            recipe_id: "builtin:executive_summary".into(),
            recipe_name: "Executive Summary".into(),
            output_format: RecipeFormat::Markdown,
            output: "## Summary\nDone [01:20].".into(),
            llm_provider: LlmProviderKind::Ollama,
            llm_model: "llama3.2".into(),
            created_at: "2026-12-24T09:45:00Z".into(),
        };
        let bytes = build_recipe_completed_payload(
            "del-2",
            WebhookTrigger::Automatic,
            "2026-12-24T10:00:00Z",
            &detail,
            &run,
            &sample_commitments(),
        )
        .unwrap();
        let text = String::from_utf8(bytes).unwrap();

        assert!(!text.contains("secret-audio.m4a"));
        assert!(!text.contains("secret-vault-path.md"));
        assert!(!text.contains("SECRET VERBATIM TRANSCRIPT LINE"));

        let value: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(value["event"], "recipe.completed");
        assert_eq!(value["trigger"], "automatic");
        assert!(value.get("enhanced_notes").is_none());
        assert_eq!(value["recipe"]["run_id"], "run-1");
        assert_eq!(value["recipe"]["recipe_id"], "builtin:executive_summary");
        assert_eq!(value["recipe"]["name"], "Executive Summary");
        assert_eq!(value["recipe"]["format"], "markdown");
        assert_eq!(value["recipe"]["output"], "## Summary\nDone [01:20].");
    }

    #[test]
    fn test_payload_has_no_meeting_data() {
        let bytes =
            build_test_payload("del-test", WebhookTrigger::Manual, "2026-12-24T10:00:00Z").unwrap();
        let value: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        let obj = value.as_object().unwrap();
        assert_eq!(obj.len(), 5);
        assert_eq!(obj["id"], "del-test");
        assert_eq!(obj["event"], "test");
        assert_eq!(obj["trigger"], "manual");
        assert_eq!(obj["sent_at"], "2026-12-24T10:00:00Z");
        assert_eq!(obj["message"], TEST_PAYLOAD_MESSAGE);
        assert!(!obj.contains_key("meeting"));
        assert!(!obj.contains_key("enhanced_notes"));
        assert!(!obj.contains_key("recipe"));
        assert!(!obj.contains_key("open_commitments"));
    }
}
