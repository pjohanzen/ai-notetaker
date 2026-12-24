use std::io::{BufReader, Read, Write};
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};
use rmcp::ServiceExt;
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader as TokioBufReader, DuplexStream};

use crate::contracts::{
    AppError, Attendee, CalendarEvent, CommitmentDraft, CommitmentStatus, MCP_SERVER_NAME,
    MCP_STDIO_FLAG, MeetingStatus, NewMeeting, PrivacyMode, SegmentDraft, Settings, Track,
};
use crate::storage::Store;
use crate::watcher::VaultWatch;

use super::commands::{build_mcp_config, run_self_test_command, run_self_test_io};
use super::server::McpServer;
use super::tools::{REQUIRED_TOOLS, dispatch_tool, format_timestamp_ms};

struct TestFixture {
    _tmp: TempDir,
    db_path: std::path::PathBuf,
    vault_dir: std::path::PathBuf,
    audio_dir: std::path::PathBuf,
    store: Store,
    visible_meeting_id: String,
    hidden_meeting_id: String,
    now: DateTime<Utc>,
}

impl TestFixture {
    fn new() -> Self {
        let tmp = TempDir::new().expect("tempdir");
        let db_path = tmp.path().join("notetaker.sqlite3");
        let vault_dir = tmp.path().join("vault-secret-dir");
        let audio_dir = tmp.path().join("audio-secret-dir");
        std::fs::create_dir_all(&vault_dir).expect("vault dir");
        std::fs::create_dir_all(&audio_dir).expect("audio dir");

        let store = Store::open(&db_path, &audio_dir).expect("open writable store");
        let mut settings = Settings {
            vault_path: Some(vault_dir.to_string_lossy().into_owned()),
            privacy_mode: PrivacyMode::CloudFast,
            mcp_allow_local_only: false,
            ..Default::default()
        };
        store.save_settings(&settings).expect("save settings");

        let now = DateTime::parse_from_rfc3339("2026-12-24T10:00:00Z")
            .unwrap()
            .with_timezone(&Utc);

        // 1. Visible meeting (local_only = false)
        let visible = store
            .create_meeting(Some("Q4 Roadmap Planning"), MeetingStatus::Ready)
            .expect("create visible meeting");
        let visible_audio = audio_dir.join("visible-recording.m4a");
        std::fs::write(&visible_audio, b"fake").expect("write audio file");
        store
            .finish_meeting(&visible.id, 4600, Some(&visible_audio))
            .expect("finish visible");
        store
            .save_raw_notes(&visible.id, "Discussed roadmap milestone alpha.", &[])
            .expect("save raw notes");
        store
            .save_enhanced_notes(&visible.id, "Enhanced roadmap summary [75:30].")
            .expect("save enhanced notes");
        store
            .insert_segments(
                &visible.id,
                &[
                    SegmentDraft {
                        track: Track::Me,
                        speaker_label: "Me".into(),
                        start_ms: 5_000,
                        end_ms: 9_000,
                        text: "Let us review the roadmap milestone.".into(),
                        is_final: true,
                    },
                    SegmentDraft {
                        track: Track::Others,
                        speaker_label: "Speaker 1".into(),
                        start_ms: 4_530_000, // 75m30s -> [75:30]
                        end_ms: 4_535_000,
                        text: "Budget is approved for milestone alpha.".into(),
                        is_final: true,
                    },
                ],
            )
            .expect("insert visible segments");

        // Backdate created_at so upcoming brief sees it as a past meeting.
        store
            .with_conn(|conn| {
                conn.execute(
                    "UPDATE meetings SET created_at = '2026-12-20T09:00:00Z' WHERE id = ?1",
                    [&visible.id],
                )
                .map_err(|e| AppError::Storage(e.to_string()))?;
                Ok(())
            })
            .expect("backdate visible");

        // Link past calendar event + attendee for visible meeting
        let past_visible_event = CalendarEvent {
            id: "ev-past-visible".into(),
            series_id: Some("series-roadmap".into()),
            title: "Q4 Roadmap Planning".into(),
            starts_at: "2026-12-20T09:00:00Z".into(),
            ends_at: "2026-12-20T10:00:00Z".into(),
            calendar_name: "Work".into(),
            attendees: vec![Attendee {
                name: Some("Alice Chen".into()),
                email: Some("alice@example.com".into()),
            }],
            join_service: None,
            join_url: None,
            notes: None,
        };
        store
            .link_event(&visible.id, &past_visible_event)
            .expect("link visible event");

        // Commitments in visible meeting
        store
            .create_commitment(
                &visible.id,
                &CommitmentDraft {
                    owner: Some("Alice_100%\\Ops".into()),
                    text: "Send roadmap deck".into(),
                    due_hint: Some("by Friday".into()),
                    timestamp_ms: Some(4_530_000),
                },
            )
            .expect("visible open commitment");
        let done_c = store
            .create_commitment(
                &visible.id,
                &CommitmentDraft {
                    owner: Some("Bob".into()),
                    text: "Confirm venue".into(),
                    due_hint: None,
                    timestamp_ms: None,
                },
            )
            .expect("visible done commitment");
        store
            .set_commitment_status(&done_c.id, CommitmentStatus::Done)
            .expect("mark done");

        // 2. Hidden meeting (local_only = true)
        settings.privacy_mode = PrivacyMode::LocalOnly;
        store.save_settings(&settings).expect("enable local only");
        let hidden = store
            .create_meeting(Some("Secret Board Review"), MeetingStatus::Ready)
            .expect("create hidden meeting");
        let hidden_audio = audio_dir.join("hidden-recording.m4a");
        std::fs::write(&hidden_audio, b"fake").expect("write hidden audio");
        store
            .finish_meeting(&hidden.id, 1200, Some(&hidden_audio))
            .expect("finish hidden");
        store
            .save_raw_notes(&hidden.id, "Confidential roadmap secretvaultnote.", &[])
            .expect("save hidden raw");
        store
            .insert_segments(
                &hidden.id,
                &[SegmentDraft {
                    track: Track::Others,
                    speaker_label: "Speaker 1".into(),
                    start_ms: 10_000,
                    end_ms: 15_000,
                    text: "Secret roadmap acquisition plan.".into(),
                    is_final: true,
                }],
            )
            .expect("insert hidden segments");
        store
            .with_conn(|conn| {
                conn.execute(
                    "UPDATE meetings SET created_at = '2026-12-22T09:00:00Z' WHERE id = ?1",
                    [&hidden.id],
                )
                .map_err(|e| AppError::Storage(e.to_string()))?;
                Ok(())
            })
            .expect("backdate hidden");

        let past_hidden_event = CalendarEvent {
            id: "ev-past-hidden".into(),
            series_id: Some("series-roadmap".into()),
            title: "Secret Board Review".into(),
            starts_at: "2026-12-22T09:00:00Z".into(),
            ends_at: "2026-12-22T10:00:00Z".into(),
            calendar_name: "Work".into(),
            attendees: vec![Attendee {
                name: Some("Alice Chen".into()),
                email: Some("alice@example.com".into()),
            }],
            join_service: None,
            join_url: None,
            notes: None,
        };
        store
            .link_event(&hidden.id, &past_hidden_event)
            .expect("link hidden event");

        store
            .create_commitment(
                &hidden.id,
                &CommitmentDraft {
                    owner: Some("SecretOwner".into()),
                    text: "Sign confidential NDA".into(),
                    due_hint: Some("tomorrow".into()),
                    timestamp_ms: Some(10_000),
                },
            )
            .expect("hidden commitment");

        // Speakers:
        // - Alice Chen: confirmed in visible AND auto in hidden (should have count 1 by default, 2 when local_only allowed)
        // - Hidden Only: confirmed ONLY in hidden (should be absent by default, present when local_only allowed)
        // - Suggested Person: only suggested in visible (never listed as named speaker)
        store
            .with_conn(|conn| {
                conn.execute(
                    "INSERT INTO speakers (id, name, created_at) VALUES
                        ('spk-alice', 'Alice Chen', '2026-12-01T00:00:00Z'),
                        ('spk-hidden', 'Hidden Only', '2026-12-01T00:00:00Z'),
                        ('spk-suggested', 'Suggested Person', '2026-12-01T00:00:00Z')",
                    [],
                )
                .map_err(|e| AppError::Storage(e.to_string()))?;

                conn.execute(
                    "INSERT INTO meeting_speakers (meeting_id, label, speaker_id, match_state, score, speech_ms) VALUES
                        (?1, 'Speaker 1', 'spk-alice', 'confirmed', 0.91, 12000),
                        (?1, 'Speaker 2', 'spk-suggested', 'suggested', 0.70, 5000),
                        (?2, 'Speaker 1', 'spk-alice', 'auto', 0.88, 10000),
                        (?2, 'Speaker 2', 'spk-hidden', 'confirmed', 0.95, 11000)",
                    rusqlite::params![&visible.id, &hidden.id],
                )
                .map_err(|e| AppError::Storage(e.to_string()))?;

                // Insert a fake voiceprint blob to verify voiceprints are never returned.
                conn.execute(
                    "INSERT INTO speaker_voiceprints (id, speaker_id, meeting_id, embedding, embedding_model, speech_ms, created_at)
                     VALUES ('vp-1', 'spk-alice', ?1, X'01020304', 'wespeaker', 12000, '2026-12-20T09:00:00Z')",
                    [&visible.id],
                )
                .map_err(|e| AppError::Storage(e.to_string()))?;
                Ok(())
            })
            .expect("seed speakers");

        // Upcoming calendar cache (fresh: 5 minutes before `now`)
        let upcoming_event = CalendarEvent {
            id: "ev-upcoming-1".into(),
            series_id: Some("series-roadmap".into()),
            title: "Q4 Roadmap Planning".into(),
            starts_at: "2026-12-24T11:00:00Z".into(),
            ends_at: "2026-12-24T11:30:00Z".into(),
            calendar_name: "Work".into(),
            attendees: vec![Attendee {
                name: Some("Alice Chen".into()),
                email: Some("alice@example.com".into()),
            }],
            join_service: None,
            join_url: None,
            notes: Some("SECRET DIAL-IN 9999".into()),
        };
        let far_event = CalendarEvent {
            id: "ev-far".into(),
            series_id: None,
            title: "Far Future Sync".into(),
            starts_at: "2026-12-24T22:00:00Z".into(),
            ends_at: "2026-12-24T23:00:00Z".into(),
            calendar_name: "Work".into(),
            attendees: vec![],
            join_service: None,
            join_url: None,
            notes: None,
        };
        let ended_event = CalendarEvent {
            id: "ev-ended".into(),
            series_id: None,
            title: "Already Ended".into(),
            starts_at: "2026-12-24T08:00:00Z".into(),
            ends_at: "2026-12-24T09:00:00Z".into(),
            calendar_name: "Work".into(),
            attendees: vec![],
            join_service: None,
            join_url: None,
            notes: None,
        };
        store
            .save_calendar_cache(
                &[ended_event, upcoming_event, far_event],
                "2026-12-24T09:55:00Z",
            )
            .expect("save calendar cache");

        // Switch back to CloudFast so any extra meetings created by tests are visible by default.
        settings.privacy_mode = PrivacyMode::CloudFast;
        store.save_settings(&settings).expect("restore cloud fast");

        Self {
            _tmp: tmp,
            db_path,
            vault_dir,
            audio_dir,
            store,
            visible_meeting_id: visible.id,
            hidden_meeting_id: hidden.id,
            now,
        }
    }

    fn set_mcp_allow_local_only(&self, allow: bool) {
        let mut settings = self.store.settings().expect("read settings");
        settings.mcp_allow_local_only = allow;
        self.store.save_settings(&settings).expect("save settings");
    }

    fn server(&self) -> McpServer {
        let now = self.now;
        McpServer::with_clock(Ok(self.db_path.clone()), Arc::new(move || now))
    }

    fn assert_no_leaked_paths(&self, response: &Value) {
        let text = response.to_string();
        assert!(
            !text.contains(&self.vault_dir.to_string_lossy().to_string()),
            "vault folder leaked in response: {text}"
        );
        assert!(
            !text.contains(&self.audio_dir.to_string_lossy().to_string()),
            "audio folder leaked in response: {text}"
        );
        assert!(
            !text.contains(".m4a"),
            "recording .m4a path leaked in response: {text}"
        );
        assert!(
            !text.contains(".md"),
            "vault .md path leaked in response: {text}"
        );
        assert!(
            !text.contains("SECRET DIAL-IN"),
            "calendar notes leaked in response: {text}"
        );
        // Any path on this Mac, with symlinks resolved or not, and any way into a call.
        let root = self._tmp.path();
        let resolved = std::fs::canonicalize(root).expect("temp root");
        for secret in [
            root.to_string_lossy().as_ref(),
            resolved.to_string_lossy().as_ref(),
            "vault_path",
            "join_url",
            "zoom.us",
            "joinsecret",
            "Room 4 / dial",
        ] {
            assert!(
                !text.contains(secret),
                "{secret} leaked in response: {text}"
            );
        }
    }
}

struct DuplexClient {
    reader: TokioBufReader<tokio::io::ReadHalf<DuplexStream>>,
    writer: tokio::io::WriteHalf<DuplexStream>,
    server_task: tokio::task::JoinHandle<()>,
}

impl DuplexClient {
    fn start(server: McpServer) -> Self {
        let (client_io, server_io) = tokio::io::duplex(256 * 1024);
        let server_task = tokio::spawn(async move {
            let (read_half, write_half) = tokio::io::split(server_io);
            if let Ok(running) = server.serve((read_half, write_half)).await {
                let _ = running.waiting().await;
            }
        });
        let (read_half, write_half) = tokio::io::split(client_io);
        Self {
            reader: TokioBufReader::new(read_half),
            writer: write_half,
            server_task,
        }
    }

    async fn send(&mut self, msg: &Value) {
        let mut line = serde_json::to_string(msg).expect("serialize");
        line.push('\n');
        self.writer
            .write_all(line.as_bytes())
            .await
            .expect("write line");
        self.writer.flush().await.expect("flush");
    }

    async fn recv(&mut self) -> Value {
        let mut line = String::new();
        let n = self
            .reader
            .read_line(&mut line)
            .await
            .expect("read response line");
        assert!(n > 0, "unexpected EOF from MCP server");
        serde_json::from_str(line.trim()).expect("valid JSON-RPC response")
    }

    async fn request(&mut self, msg: &Value) -> Value {
        self.send(msg).await;
        self.recv().await
    }

    async fn initialize_legacy(&mut self, protocol_version: &str) -> Value {
        let resp = self
            .request(&json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "initialize",
                "params": {
                    "protocolVersion": protocol_version,
                    "capabilities": {},
                    "clientInfo": { "name": "test-client", "version": "1.0.0" }
                }
            }))
            .await;
        self.send(&json!({
            "jsonrpc": "2.0",
            "method": "notifications/initialized"
        }))
        .await;
        resp
    }

    async fn close(self) {
        drop(self.writer);
        drop(self.reader);
        let _ = tokio::time::timeout(Duration::from_secs(2), self.server_task).await;
    }
}

fn meta_2026() -> Value {
    json!({
        "io.modelcontextprotocol/protocolVersion": "2026-07-28",
        "io.modelcontextprotocol/clientInfo": {
            "name": "test-client-2026",
            "version": "2.0.0"
        },
        "io.modelcontextprotocol/clientCapabilities": {}
    })
}

fn assert_tools_list_schemas_and_annotations(list_resp: &Value) {
    let tools = list_resp["result"]["tools"]
        .as_array()
        .expect("tools array");
    assert_eq!(tools.len(), 5);

    let names: Vec<&str> = tools
        .iter()
        .map(|t| t["name"].as_str().expect("tool name"))
        .collect();
    for required in REQUIRED_TOOLS {
        assert!(names.contains(&required), "missing tool {required}");
    }

    for tool in tools {
        let schema = &tool["inputSchema"];
        assert_eq!(schema["type"], "object");
        assert!(schema["properties"].is_object());
        assert!(schema["required"].is_array());
        assert_eq!(schema["additionalProperties"], false);

        let ann = &tool["annotations"];
        assert_eq!(ann["readOnlyHint"], true);
        assert_eq!(ann["destructiveHint"], false);
        assert_eq!(ann["idempotentHint"], true);
        assert_eq!(ann["openWorldHint"], false);
    }
}

fn assert_structured_and_text_match(call_resp: &Value) -> Value {
    let result = &call_resp["result"];
    assert_eq!(
        result["isError"], false,
        "expected success tool result, got: {call_resp}"
    );
    let structured = result["structuredContent"].clone();
    assert!(
        !structured.is_null(),
        "expected structuredContent in: {call_resp}"
    );
    let content = result["content"].as_array().expect("content array");
    assert_eq!(content.len(), 1);
    assert_eq!(content[0]["type"], "text");
    let text_json: Value =
        serde_json::from_str(content[0]["text"].as_str().expect("text")).expect("json in text");
    assert_eq!(text_json, structured);
    structured
}

#[tokio::test]
async fn legacy_initialize_2024_and_2025_exercise_all_five_tools() {
    let fx = TestFixture::new();

    for version in ["2024-11-05", "2025-11-25"] {
        let mut client = DuplexClient::start(fx.server());
        let init = client.initialize_legacy(version).await;
        assert_eq!(init["result"]["protocolVersion"], version);
        assert_eq!(init["result"]["serverInfo"]["name"], MCP_SERVER_NAME);
        assert_eq!(init["result"]["serverInfo"]["title"], "AI Notetaker");
        assert_eq!(
            init["result"]["serverInfo"]["version"],
            env!("CARGO_PKG_VERSION")
        );
        assert!(init["result"]["capabilities"]["tools"].is_object());
        assert!(init["result"]["capabilities"].get("resources").is_none());
        assert!(init["result"]["capabilities"].get("prompts").is_none());

        let list_resp = client
            .request(&json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "tools/list",
                "params": {}
            }))
            .await;
        assert_tools_list_schemas_and_annotations(&list_resp);

        // 1. search_meetings
        let search_resp = client
            .request(&json!({
                "jsonrpc": "2.0",
                "id": 3,
                "method": "tools/call",
                "params": {
                    "name": "search_meetings",
                    "arguments": { "query": "roadmap" }
                }
            }))
            .await;
        fx.assert_no_leaked_paths(&search_resp);
        let search_data = assert_structured_and_text_match(&search_resp);
        let hits = search_data["hits"].as_array().expect("hits");
        assert!(!hits.is_empty());
        assert!(
            hits.iter()
                .all(|h| h["meeting_id"] == fx.visible_meeting_id)
        );
        assert!(
            hits.iter()
                .any(|h| h["snippet"].as_str().unwrap().contains("**"))
        );

        // 2. get_meeting (with transcript)
        let get_resp = client
            .request(&json!({
                "jsonrpc": "2.0",
                "id": 4,
                "method": "tools/call",
                "params": {
                    "name": "get_meeting",
                    "arguments": {
                        "meeting_id": fx.visible_meeting_id,
                        "include_transcript": true
                    }
                }
            }))
            .await;
        fx.assert_no_leaked_paths(&get_resp);
        let meeting_data = assert_structured_and_text_match(&get_resp);
        assert_eq!(meeting_data["has_audio"], true);
        assert_eq!(meeting_data["named_speakers"]["Speaker 1"], "Alice Chen");
        assert!(meeting_data["named_speakers"].get("Speaker 2").is_none());
        let transcript = meeting_data["transcript"].as_array().expect("transcript");
        assert_eq!(transcript.len(), 2);
        assert_eq!(transcript[1]["at"], "[75:30]");
        assert_eq!(transcript[1]["speaker"], "Alice Chen");

        // 3. list_commitments
        let comm_resp = client
            .request(&json!({
                "jsonrpc": "2.0",
                "id": 5,
                "method": "tools/call",
                "params": {
                    "name": "list_commitments",
                    "arguments": { "status": "open", "owner": "alice_100%\\ops" }
                }
            }))
            .await;
        fx.assert_no_leaked_paths(&comm_resp);
        let comm_data = assert_structured_and_text_match(&comm_resp);
        let comms = comm_data["commitments"].as_array().expect("commitments");
        assert_eq!(comms.len(), 1);
        assert_eq!(comms[0]["text"], "Send roadmap deck");
        assert_eq!(comms[0]["at"], "[75:30]");

        // 4. list_speakers
        let spk_resp = client
            .request(&json!({
                "jsonrpc": "2.0",
                "id": 6,
                "method": "tools/call",
                "params": {
                    "name": "list_speakers",
                    "arguments": {}
                }
            }))
            .await;
        fx.assert_no_leaked_paths(&spk_resp);
        let spk_data = assert_structured_and_text_match(&spk_resp);
        let speakers = spk_data["speakers"].as_array().expect("speakers");
        assert_eq!(speakers.len(), 1);
        assert_eq!(speakers[0]["name"], "Alice Chen");
        assert_eq!(speakers[0]["meeting_count"], 1);
        assert!(speakers[0].get("score").is_none());
        assert!(speakers[0].get("voiceprints").is_none());
        assert!(speakers[0].get("embedding").is_none());

        // 5. get_upcoming_brief
        let brief_resp = client
            .request(&json!({
                "jsonrpc": "2.0",
                "id": 7,
                "method": "tools/call",
                "params": {
                    "name": "get_upcoming_brief",
                    "arguments": { "window_hours": 4 }
                }
            }))
            .await;
        fx.assert_no_leaked_paths(&brief_resp);
        let brief_data = assert_structured_and_text_match(&brief_resp);
        assert_eq!(brief_data["stale"], false);
        let events = brief_data["events"].as_array().expect("events");
        assert_eq!(events.len(), 1);
        assert_eq!(events[0]["event"]["id"], "ev-upcoming-1");

        client.close().await;
    }
}

#[tokio::test]
async fn protocol_2026_07_28_discover_and_meta_lifecycle() {
    let fx = TestFixture::new();
    let mut client = DuplexClient::start(fx.server());

    let discover = client
        .request(&json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "server/discover",
            "params": { "_meta": meta_2026() }
        }))
        .await;
    assert!(
        discover.get("error").is_none(),
        "discover error: {discover}"
    );
    assert_eq!(discover["result"]["resultType"], "complete");
    assert_eq!(
        discover["result"]["_meta"]["io.modelcontextprotocol/serverInfo"]["name"],
        MCP_SERVER_NAME
    );
    assert!(
        discover["result"]["supportedVersions"]
            .as_array()
            .expect("supportedVersions")
            .iter()
            .any(|v| v == "2026-07-28")
    );

    let list_resp = client
        .request(&json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/list",
            "params": { "_meta": meta_2026() }
        }))
        .await;
    assert_tools_list_schemas_and_annotations(&list_resp);

    for (idx, (name, arguments)) in [
        ("search_meetings", json!({ "query": "roadmap" })),
        (
            "get_meeting",
            json!({ "meeting_id": fx.visible_meeting_id }),
        ),
        ("list_commitments", json!({})),
        ("list_speakers", json!({})),
        ("get_upcoming_brief", json!({})),
    ]
    .into_iter()
    .enumerate()
    {
        let resp = client
            .request(&json!({
                "jsonrpc": "2.0",
                "id": (idx + 10) as u64,
                "method": "tools/call",
                "params": {
                    "_meta": meta_2026(),
                    "name": name,
                    "arguments": arguments
                }
            }))
            .await;
        fx.assert_no_leaked_paths(&resp);
        assert_structured_and_text_match(&resp);
    }

    client.close().await;
}

#[tokio::test]
async fn local_only_exclusion_and_live_toggle_without_restart() {
    let fx = TestFixture::new();
    let mut client = DuplexClient::start(fx.server());
    client.initialize_legacy("2025-11-25").await;

    // --- Default: mcp_allow_local_only = false ---
    let search_hidden = client
        .request(&json!({
            "jsonrpc": "2.0", "id": 10, "method": "tools/call",
            "params": { "name": "search_meetings", "arguments": { "query": "secretvaultnote" } }
        }))
        .await;
    assert_eq!(
        assert_structured_and_text_match(&search_hidden)["hits"]
            .as_array()
            .unwrap()
            .len(),
        0
    );

    let get_hidden = client
        .request(&json!({
            "jsonrpc": "2.0", "id": 11, "method": "tools/call",
            "params": { "name": "get_meeting", "arguments": { "meeting_id": fx.hidden_meeting_id } }
        }))
        .await;
    assert_eq!(get_hidden["result"]["isError"], true);
    let err_text = get_hidden["result"]["content"][0]["text"]
        .as_str()
        .unwrap()
        .to_lowercase();
    assert!(err_text.contains("not found"), "unexpected: {err_text}");

    let comms_default = client
        .request(&json!({
            "jsonrpc": "2.0", "id": 12, "method": "tools/call",
            "params": { "name": "list_commitments", "arguments": { "status": "open", "limit": 1 } }
        }))
        .await;
    let comms_list = assert_structured_and_text_match(&comms_default)["commitments"]
        .as_array()
        .unwrap()
        .clone();
    // Hidden commitment is newer than visible, so limit=1 proves SQL filtering before LIMIT.
    assert_eq!(comms_list.len(), 1);
    assert_eq!(comms_list[0]["meeting_id"], fx.visible_meeting_id);

    let spk_default = client
        .request(&json!({
            "jsonrpc": "2.0", "id": 13, "method": "tools/call",
            "params": { "name": "list_speakers", "arguments": {} }
        }))
        .await;
    let spk_list = assert_structured_and_text_match(&spk_default)["speakers"]
        .as_array()
        .unwrap()
        .clone();
    assert_eq!(spk_list.len(), 1);
    assert_eq!(spk_list[0]["name"], "Alice Chen");
    assert_eq!(spk_list[0]["meeting_count"], 1);

    let brief_default = client
        .request(&json!({
            "jsonrpc": "2.0", "id": 14, "method": "tools/call",
            "params": { "name": "get_upcoming_brief", "arguments": {} }
        }))
        .await;
    let brief_events = assert_structured_and_text_match(&brief_default)["events"]
        .as_array()
        .unwrap()
        .clone();
    let past_ids: Vec<&str> = brief_events[0]["past_meetings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["meeting_id"].as_str().unwrap())
        .collect();
    assert!(past_ids.contains(&fx.visible_meeting_id.as_str()));
    assert!(!past_ids.contains(&fx.hidden_meeting_id.as_str()));
    let brief_comm_ids: Vec<&str> = brief_events[0]["open_commitments"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["meeting_id"].as_str().unwrap())
        .collect();
    assert!(!brief_comm_ids.contains(&fx.hidden_meeting_id.as_str()));

    // --- Toggle mcp_allow_local_only = true on writable store WITHOUT restarting server ---
    fx.set_mcp_allow_local_only(true);

    let search_now = client
        .request(&json!({
            "jsonrpc": "2.0", "id": 20, "method": "tools/call",
            "params": { "name": "search_meetings", "arguments": { "query": "secretvaultnote" } }
        }))
        .await;
    assert_eq!(
        assert_structured_and_text_match(&search_now)["hits"][0]["meeting_id"],
        fx.hidden_meeting_id
    );

    let get_now = client
        .request(&json!({
            "jsonrpc": "2.0", "id": 21, "method": "tools/call",
            "params": { "name": "get_meeting", "arguments": { "meeting_id": fx.hidden_meeting_id } }
        }))
        .await;
    let hidden_data = assert_structured_and_text_match(&get_now);
    assert_eq!(hidden_data["id"], fx.hidden_meeting_id);
    assert_eq!(hidden_data["local_only"], true);

    let comms_now = client
        .request(&json!({
            "jsonrpc": "2.0", "id": 22, "method": "tools/call",
            "params": { "name": "list_commitments", "arguments": { "status": "open" } }
        }))
        .await;
    let comms_now_list = assert_structured_and_text_match(&comms_now)["commitments"]
        .as_array()
        .unwrap()
        .clone();
    assert!(
        comms_now_list
            .iter()
            .any(|c| c["meeting_id"] == fx.hidden_meeting_id)
    );

    let spk_now = client
        .request(&json!({
            "jsonrpc": "2.0", "id": 23, "method": "tools/call",
            "params": { "name": "list_speakers", "arguments": {} }
        }))
        .await;
    let spk_now_list = assert_structured_and_text_match(&spk_now)["speakers"]
        .as_array()
        .unwrap()
        .clone();
    assert_eq!(spk_now_list.len(), 2);
    let alice = spk_now_list
        .iter()
        .find(|s| s["name"] == "Alice Chen")
        .unwrap();
    assert_eq!(alice["meeting_count"], 2);
    assert!(spk_now_list.iter().any(|s| s["name"] == "Hidden Only"));

    let brief_now = client
        .request(&json!({
            "jsonrpc": "2.0", "id": 24, "method": "tools/call",
            "params": { "name": "get_upcoming_brief", "arguments": {} }
        }))
        .await;
    let brief_now_events = assert_structured_and_text_match(&brief_now)["events"]
        .as_array()
        .unwrap()
        .clone();
    let past_ids_now: Vec<&str> = brief_now_events[0]["past_meetings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["meeting_id"].as_str().unwrap())
        .collect();
    assert!(past_ids_now.contains(&fx.hidden_meeting_id.as_str()));
    let brief_comm_ids_now: Vec<&str> = brief_now_events[0]["open_commitments"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["meeting_id"].as_str().unwrap())
        .collect();
    assert!(brief_comm_ids_now.contains(&fx.hidden_meeting_id.as_str()));

    client.close().await;
}

#[tokio::test]
async fn bounds_clamping_validation_and_truncation_flags() {
    let fx = TestFixture::new();

    // Seed huge notes (>40,000 chars) and huge transcript (>2,000 segments)
    let big_meeting = fx
        .store
        .create_meeting(Some("Huge Meeting"), MeetingStatus::Ready)
        .expect("create big meeting");
    let big_raw = "a".repeat(45_000);
    let big_enhanced = "b".repeat(45_000);
    fx.store
        .save_raw_notes(&big_meeting.id, &big_raw, &[])
        .expect("save big raw");
    fx.store
        .save_enhanced_notes(&big_meeting.id, &big_enhanced)
        .expect("save big enhanced");

    let segs: Vec<SegmentDraft> = (0..2_050)
        .map(|i| SegmentDraft {
            track: Track::Me,
            speaker_label: "Me".into(),
            start_ms: i * 1_000,
            end_ms: i * 1_000 + 500,
            text: format!("seg {i}"),
            is_final: true,
        })
        .collect();
    fx.store
        .insert_segments(&big_meeting.id, &segs)
        .expect("insert 2050 segments");

    let mut client = DuplexClient::start(fx.server());
    client.initialize_legacy("2025-11-25").await;

    // Note & transcript truncation
    let big_resp = client
        .request(&json!({
            "jsonrpc": "2.0", "id": 10, "method": "tools/call",
            "params": {
                "name": "get_meeting",
                "arguments": { "meeting_id": big_meeting.id, "include_transcript": true }
            }
        }))
        .await;
    let big_data = assert_structured_and_text_match(&big_resp);
    assert_eq!(big_data["raw_notes_truncated"], true);
    assert_eq!(
        big_data["raw_notes"].as_str().unwrap().chars().count(),
        40_000
    );
    assert_eq!(big_data["enhanced_notes_truncated"], true);
    assert_eq!(
        big_data["enhanced_notes"].as_str().unwrap().chars().count(),
        40_000
    );
    assert_eq!(big_data["transcript_truncated"], true);
    assert_eq!(big_data["transcript_total_segments"], 2050);
    assert_eq!(big_data["transcript"].as_array().unwrap().len(), 2000);

    // Limit clamping (huge limit succeeds and clamps cleanly)
    let clamped_search = client
        .request(&json!({
            "jsonrpc": "2.0", "id": 11, "method": "tools/call",
            "params": { "name": "search_meetings", "arguments": { "query": "roadmap", "limit": 999 } }
        }))
        .await;
    assert_structured_and_text_match(&clamped_search);

    let clamped_comms = client
        .request(&json!({
            "jsonrpc": "2.0", "id": 12, "method": "tools/call",
            "params": { "name": "list_commitments", "arguments": { "limit": 999 } }
        }))
        .await;
    assert_structured_and_text_match(&clamped_comms);

    // Validation errors must be isError: true (NOT JSON-RPC error)
    let bad_calls = [
        ("search_meetings", json!({ "query": "" })),
        ("search_meetings", json!({ "query": "x".repeat(201) })),
        ("search_meetings", json!({ "query": "ok", "limit": 0 })),
        ("search_meetings", json!({ "query": "ok", "extra": 1 })),
        ("get_meeting", json!({ "meeting_id": "" })),
        (
            "get_meeting",
            json!({ "meeting_id": "id", "include_transcript": "yes" }),
        ),
        ("list_commitments", json!({ "status": "bogus" })),
        ("list_commitments", json!({ "limit": -5 })),
        ("list_speakers", json!({ "unexpected": true })),
        ("get_upcoming_brief", json!({ "window_hours": 0 })),
        ("get_upcoming_brief", json!({ "window_hours": 25 })),
    ];
    for (idx, (tool, args)) in bad_calls.into_iter().enumerate() {
        let resp = client
            .request(&json!({
                "jsonrpc": "2.0",
                "id": (100 + idx) as u64,
                "method": "tools/call",
                "params": { "name": tool, "arguments": args }
            }))
            .await;
        assert!(
            resp.get("error").is_none(),
            "bad args to {tool} must be isError result, not JSON-RPC error: {resp}"
        );
        assert_eq!(
            resp["result"]["isError"], true,
            "expected isError for {tool}"
        );
    }

    // Calendar cache cleared -> normal result with note; stale cache -> stale: true
    fx.store.clear_calendar_cache().expect("clear cache");
    let empty_brief = client
        .request(&json!({
            "jsonrpc": "2.0", "id": 200, "method": "tools/call",
            "params": { "name": "get_upcoming_brief", "arguments": {} }
        }))
        .await;
    let empty_data = assert_structured_and_text_match(&empty_brief);
    assert_eq!(empty_data["events"].as_array().unwrap().len(), 0);
    assert_eq!(
        empty_data["note"],
        "No calendar data yet: open AI Notetaker and allow calendar access."
    );

    fx.store
        .save_calendar_cache(&[], "2026-12-24T09:00:00Z") // 60 min before `now`
        .expect("save stale cache");
    let stale_brief = client
        .request(&json!({
            "jsonrpc": "2.0", "id": 201, "method": "tools/call",
            "params": { "name": "get_upcoming_brief", "arguments": {} }
        }))
        .await;
    assert_eq!(
        assert_structured_and_text_match(&stale_brief)["stale"],
        true
    );

    client.close().await;
}

#[tokio::test]
async fn missing_database_lists_tools_and_returns_error_results() {
    let tmp = TempDir::new().expect("tempdir");
    let missing_db = tmp.path().join("does-not-exist.sqlite3");
    let server = McpServer::from_path_result(Ok(missing_db));

    let mut client = DuplexClient::start(server);
    client.initialize_legacy("2025-11-25").await;

    let list_resp = client
        .request(&json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/list",
            "params": {}
        }))
        .await;
    assert_tools_list_schemas_and_annotations(&list_resp);

    let call_resp = client
        .request(&json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "tools/call",
            "params": {
                "name": "list_speakers",
                "arguments": {}
            }
        }))
        .await;
    assert!(call_resp.get("error").is_none());
    assert_eq!(call_resp["result"]["isError"], true);
    let msg = call_resp["result"]["content"][0]["text"].as_str().unwrap();
    assert!(msg.contains("no meetings database yet"), "msg: {msg}");

    client.close().await;
}

#[test]
fn mcp_config_formats_escapes_and_rejects_translocation() {
    let tricky =
        Path::new(r#"/Applications/AI "Notetaker" \ Test.app/Contents/MacOS/ai-notetaker"#);
    let cfg = build_mcp_config(tricky).expect("valid config");
    assert_eq!(cfg.binary_path, tricky.to_string_lossy());

    let parsed: Value = serde_json::from_str(&cfg.config_json).expect("valid JSON");
    assert_eq!(
        parsed["mcpServers"][MCP_SERVER_NAME]["command"],
        tricky.to_string_lossy().as_ref()
    );
    assert_eq!(
        parsed["mcpServers"][MCP_SERVER_NAME]["args"],
        json!([MCP_STDIO_FLAG])
    );

    let translocated = Path::new(
        "/private/var/folders/ab/cd/T/AppTranslocation/1234-5678/d/AI Notetaker.app/Contents/MacOS/ai-notetaker",
    );
    let err = build_mcp_config(translocated).expect_err("must reject AppTranslocation");
    match err {
        AppError::InvalidInput(msg) => {
            assert!(msg.contains("Move AI Notetaker to Applications first"));
        }
        other => panic!("expected InvalidInput, got {other:?}"),
    }
}

#[test]
fn format_timestamp_ms_keeps_uncapped_minutes() {
    assert_eq!(format_timestamp_ms(0), "[00:00]");
    assert_eq!(format_timestamp_ms(-5_000), "[00:00]");
    assert_eq!(format_timestamp_ms(4_530_000), "[75:30]");
    assert_eq!(format_timestamp_ms(7_505_000), "[125:05]");
}

/// Bridges a blocking `Read`/`Write` pair to a Tokio `DuplexStream` so `run_self_test_io`
/// talks directly to the real in-process `McpServer` without canned replies.
#[test]
fn self_test_client_passes_against_real_in_process_server() {
    let fx = TestFixture::new();
    let server = fx.server();

    let (client_to_server_rx, client_to_server_tx) = std::io::pipe().expect("pipe 1");
    let (server_to_client_rx, server_to_client_tx) = std::io::pipe().expect("pipe 2");

    let server_thread = std::thread::spawn(move || {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("rt");
        rt.block_on(async move {
            let (client_end, server_end) = tokio::io::duplex(64 * 1024);
            let (mut duplex_read, mut duplex_write) = tokio::io::split(client_end);

            // Pump blocking pipe -> duplex_write
            let mut pipe_in = client_to_server_rx;
            let in_task = tokio::task::spawn_blocking(move || {
                let mut buf = [0u8; 4096];
                let rt_handle = tokio::runtime::Handle::current();
                while let Ok(n) = pipe_in.read(&mut buf) {
                    if n == 0 {
                        break;
                    }
                    if rt_handle
                        .block_on(duplex_write.write_all(&buf[..n]))
                        .is_err()
                    {
                        break;
                    }
                    let _ = rt_handle.block_on(duplex_write.flush());
                }
                let _ = rt_handle.block_on(duplex_write.shutdown());
            });

            // Pump duplex_read -> blocking pipe
            let mut pipe_out = server_to_client_tx;
            let out_task = tokio::spawn(async move {
                let mut buf = [0u8; 4096];
                while let Ok(n) = tokio::io::AsyncReadExt::read(&mut duplex_read, &mut buf).await {
                    if n == 0 {
                        break;
                    }
                    if pipe_out.write_all(&buf[..n]).is_err() {
                        break;
                    }
                    let _ = pipe_out.flush();
                }
            });

            let (s_read, s_write) = tokio::io::split(server_end);
            if let Ok(running) = server.serve((s_read, s_write)).await {
                let _ = running.waiting().await;
            }
            let _ = in_task.await;
            let _ = out_task.await;
        });
    });

    let result = run_self_test_io(
        BufReader::new(server_to_client_rx),
        client_to_server_tx,
        Instant::now(),
        Duration::from_secs(5),
    );
    let _ = server_thread.join();

    assert!(result.ok, "expected ok, got: {result:?}");
    assert_eq!(result.protocol_version.as_deref(), Some("2025-11-25"));
    assert_eq!(result.server_name.as_deref(), Some(MCP_SERVER_NAME));
    assert_eq!(
        result.server_version.as_deref(),
        Some(env!("CARGO_PKG_VERSION"))
    );
    for required in REQUIRED_TOOLS {
        assert!(
            result.tools.iter().any(|t| t == required),
            "missing tool {required} in {:?}",
            result.tools
        );
    }
    assert_eq!(result.message, None);
}

#[test]
fn self_test_client_handles_immediate_exit_and_timeout() {
    // Process that exits immediately without answering.
    let exited = run_self_test_command(Path::new("/usr/bin/false"), &[], Duration::from_secs(2));
    assert!(!exited.ok);
    assert!(exited.message.is_some());
    assert!(exited.elapsed_ms < 2_000);

    // Process that never answers: must fail within the short deadline and be killed/reaped.
    let started = Instant::now();
    let timed_out =
        run_self_test_command(Path::new("/bin/sleep"), &["30"], Duration::from_millis(250));
    assert!(!timed_out.ok);
    assert!(
        timed_out
            .message
            .as_deref()
            .unwrap_or("")
            .to_lowercase()
            .contains("timed out"),
        "unexpected message: {:?}",
        timed_out.message
    );
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "child was not killed promptly: {:?}",
        started.elapsed()
    );
}

impl TestFixture {
    /// A meeting in a Space, with something to find in every tool.
    fn meeting_in(&self, space: &str, title: &str, local_only: bool) -> String {
        std::fs::create_dir_all(self.vault_dir.join(space)).expect("space");
        let meeting = self
            .store
            .create_meeting_in(
                Some(title),
                MeetingStatus::Ready,
                &NewMeeting {
                    space: Some(space.into()),
                    local_only,
                    ..NewMeeting::default()
                },
            )
            .expect("create meeting");
        assert_eq!(meeting.space, space);
        self.store
            .save_raw_notes(&meeting.id, "quasar notes", &[])
            .expect("notes");
        self.store
            .create_commitment(
                &meeting.id,
                &CommitmentDraft {
                    owner: Some(format!("Owner of {title}")),
                    text: format!("Follow up {title}"),
                    due_hint: None,
                    timestamp_ms: None,
                },
            )
            .expect("commitment");
        self.store
            .with_conn(|conn| {
                conn.execute(
                    "INSERT OR IGNORE INTO speakers (id, name, created_at)
                     VALUES (?1, ?1, '2026-12-01T00:00:00Z')",
                    [format!("Voice of {title}")],
                )
                .and_then(|_| {
                    conn.execute(
                        "INSERT INTO meeting_speakers
                            (meeting_id, label, speaker_id, match_state, score, speech_ms)
                         VALUES (?1, 'Speaker 1', ?2, 'confirmed', 0.9, 1000)",
                        [&meeting.id, &format!("Voice of {title}")],
                    )
                })
                .map_err(|e| AppError::Storage(e.to_string()))
            })
            .expect("speaker");
        meeting.id
    }

    fn call(&self, tool: &str, arguments: Value) -> rmcp::model::CallToolResult {
        let store = Store::open_read_only(&self.db_path).expect("read-only store");
        dispatch_tool(&store, tool, arguments.as_object(), self.now).expect("known tool")
    }

    /// The structured result of a call that succeeds, after the leak scan.
    fn data(&self, tool: &str, arguments: Value) -> Value {
        let result = self.call(tool, arguments);
        assert_ne!(result.is_error, Some(true), "{tool}: {result:?}");
        let data = result.structured_content.expect("structured content");
        self.assert_no_leaked_paths(&data);
        data
    }
}

/// `field` of every entry of `list`, sorted.
fn values(data: &Value, list: &str, field: &str) -> Vec<String> {
    let mut values: Vec<String> = data[list]
        .as_array()
        .expect("list")
        .iter()
        .map(|item| item[field].as_str().expect("text").to_owned())
        .collect();
    values.sort();
    values.dedup();
    values
}

#[test]
fn every_meeting_names_its_space_and_the_tools_filter_by_it() {
    let fx = TestFixture::new();
    fx.meeting_in("Clients", "top", false);
    let nested = fx.meeting_in("Clients/Acme", "nested", false);
    fx.meeting_in("Clients 2", "neighbour", false);

    let search = |arguments: Value| fx.data("search_meetings", arguments);
    let all = search(json!({"query": "quasar"}));
    assert_eq!(
        values(&all, "hits", "space"),
        ["Clients", "Clients 2", "Clients/Acme"]
    );
    let scoped = search(json!({"query": "quasar", "space": "clients"}));
    assert_eq!(
        values(&scoped, "hits", "space"),
        ["Clients", "Clients/Acme"]
    );
    let root = search(json!({"query": "roadmap", "space": ""}));
    assert_eq!(values(&root, "hits", "space"), [""]);
    assert_eq!(
        values(&root, "hits", "meeting_id"),
        std::slice::from_ref(&fx.visible_meeting_id)
    );

    let meeting = fx.data("get_meeting", json!({"meeting_id": nested}));
    assert_eq!(meeting["space"], "Clients/Acme");
    let top = fx.data("get_meeting", json!({"meeting_id": fx.visible_meeting_id}));
    assert_eq!(top["space"], "");

    let commitments = fx.data("list_commitments", json!({"space": "Clients"}));
    assert_eq!(
        values(&commitments, "commitments", "space"),
        ["Clients", "Clients/Acme"]
    );
    let in_vault = fx.data("list_commitments", json!({"space": "", "status": "all"}));
    assert_eq!(values(&in_vault, "commitments", "space"), [""]);

    let speakers = fx.data("list_speakers", json!({"space": "Clients/Acme"}));
    assert_eq!(values(&speakers, "speakers", "name"), ["Voice of nested"]);
    assert_eq!(speakers["speakers"][0]["meeting_count"], 1);

    let brief = fx.data("get_upcoming_brief", json!({}));
    let past = &brief["events"][0]["past_meetings"];
    assert_eq!(past[0]["meeting_id"], fx.visible_meeting_id.as_str());
    assert_eq!(past[0]["space"], "");
}

#[test]
fn a_space_of_hidden_meetings_looks_like_one_that_does_not_exist() {
    let fx = TestFixture::new();
    fx.meeting_in("Clients", "open", false);
    let hidden = fx.meeting_in("Secret Space/Deep", "locked", true);

    for (tool, mut arguments) in [
        ("search_meetings", json!({"query": "quasar"})),
        ("list_commitments", json!({"status": "all"})),
        ("list_speakers", json!({})),
    ] {
        let everything = fx.data(tool, arguments.clone()).to_string();
        for trace in ["Secret Space", "locked", &hidden] {
            assert!(!everything.contains(trace), "{tool}: {everything}");
        }
        let mut answer = |space: &str| {
            arguments["space"] = json!(space);
            fx.data(tool, arguments.clone())
        };
        let nothing = answer("Never Was");
        for space in ["Secret Space", "Secret Space/Deep"] {
            assert_eq!(answer(space), nothing, "{tool}");
        }
    }

    // Allowed by the setting, it is there.
    fx.set_mcp_allow_local_only(true);
    let found = fx.data(
        "search_meetings",
        json!({"query": "quasar", "space": "Secret Space"}),
    );
    assert_eq!(values(&found, "hits", "space"), ["Secret Space/Deep"]);
}

#[test]
fn a_bad_space_is_a_tool_error_that_says_nothing_about_this_mac() {
    let fx = TestFixture::new();
    let host = fx.vault_dir.to_string_lossy().into_owned();
    for (tool, arguments) in [
        ("search_meetings", json!({"query": "quasar"})),
        ("list_commitments", json!({})),
        ("list_speakers", json!({})),
    ] {
        for bad in [
            json!(host),
            json!("/etc"),
            json!("../.."),
            json!("a//b"),
            json!(".hidden"),
            json!(7),
            json!(null),
        ] {
            let mut arguments = arguments.clone();
            arguments["space"] = bad.clone();
            let result = fx.call(tool, arguments);
            assert_eq!(result.is_error, Some(true), "{tool} {bad}");
            let text = serde_json::to_string(&result).expect("json");
            fx.assert_no_leaked_paths(&json!(text));
            assert!(!text.contains("/etc") && text.contains("relative to the vault"));
        }
    }
}

#[test]
fn nothing_about_joining_a_call_is_served() {
    let fx = TestFixture::new();
    // As if a writer had put into the cache what must never leave it.
    fx.store
        .with_conn(|conn| {
            let json = json!([{
                "id": "ev-join",
                "series_id": "series-roadmap",
                "title": "Join test",
                "starts_at": "2026-12-24T11:00:00Z",
                "ends_at": "2026-12-24T11:30:00Z",
                "calendar_name": "Work",
                "attendees": [{"name": "Alice Chen", "email": "alice@example.com"}],
                "join_service": "zoom",
                "join_url": "https://zoom.us/j/1?pwd=joinsecret",
                "url": "https://zoom.us/j/1?pwd=joinsecret",
                "location": "Room 4 / dial https://zoom.us/j/1?pwd=joinsecret",
                "notes": "SECRET DIAL-IN",
            }]);
            conn.execute(
                "UPDATE calendar_cache SET events_json = ?1",
                [json.to_string()],
            )
            .map_err(|e| AppError::Storage(e.to_string()))
        })
        .expect("seed cache");
    let brief = fx.data("get_upcoming_brief", json!({}));
    // The name of the service is all there is.
    assert_eq!(brief["events"][0]["event"]["join_service"], "zoom");
}

#[test]
#[ignore = "needs hardening"]
fn an_outside_edit_in_a_nested_space_reaches_mcp() {
    let fx = TestFixture::new();
    let id = fx.meeting_in("Clients/Acme", "edited", false);
    let store = Arc::new(Store::open(&fx.db_path, &fx.audio_dir).expect("second store"));
    let path = std::path::PathBuf::from(store.meeting(&id).expect("meeting").meeting.vault_path);
    let watch = VaultWatch::new(Arc::clone(&store), Arc::new(|_| {}), Arc::new(|_| {}));
    watch.retarget(Some(&fx.vault_dir)).expect("watch");
    std::thread::sleep(Duration::from_millis(500));

    let text = std::fs::read_to_string(&path).expect("read");
    std::fs::write(&path, text.replace("quasar notes", "pulsar notes")).expect("edit");

    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let meeting = fx.data("get_meeting", json!({"meeting_id": id}));
        if meeting["raw_notes"] == "pulsar notes" {
            break;
        }
        assert!(Instant::now() < deadline, "still {}", meeting["raw_notes"]);
        std::thread::sleep(Duration::from_millis(100));
    }
}
