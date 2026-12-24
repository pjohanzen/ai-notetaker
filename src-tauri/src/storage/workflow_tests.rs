//! Tests for `workflow_repo.rs`, commitment tombstones and the v3 to v4 migration. Owned by
//! `phase3-storage`.

use std::fs;

use rusqlite::Connection;
use tempfile::TempDir;

use super::workflow_repo::MAX_DELIVERIES;
use super::*;
use crate::contracts::{
    AgendaOwner, AgendaSource, AppError, CommitmentDraft, CommitmentFilter, CommitmentStatus,
    DeliveryStatus, DeliveryUpdate, LlmProviderKind, MarkerKind, MeetingStatus, NewDelivery,
    NewRecipeRun, RecipeDraft, RecipeFormat, Settings, WebhookEvent, WebhookFields, WebhookTrigger,
};

struct TestEnv {
    _root: TempDir,
    store: Store,
}

impl TestEnv {
    fn new() -> Self {
        let root = TempDir::new().unwrap();
        let db_path = root.path().join("data").join("notetaker.sqlite3");
        let audio_dir = root.path().join("audio");
        let vault_dir = root.path().join("vault");
        fs::create_dir_all(&audio_dir).unwrap();
        fs::create_dir_all(&vault_dir).unwrap();

        let store = Store::open_with_trasher(
            &db_path,
            &audio_dir,
            Box::new(|path| fs::remove_file(path).map_err(|e| AppError::Storage(e.to_string()))),
        )
        .unwrap();

        store
            .save_settings(&Settings {
                vault_path: Some(vault_dir.to_string_lossy().into_owned()),
                ..Settings::default()
            })
            .unwrap();

        Self { _root: root, store }
    }

    fn create_meeting(&self, title: &str) -> Meeting {
        self.store
            .create_meeting(Some(title), MeetingStatus::Ready)
            .unwrap()
    }
}

fn commitment_draft(text: &str) -> CommitmentDraft {
    CommitmentDraft {
        owner: None,
        text: text.to_owned(),
        due_hint: None,
        timestamp_ms: Some(1_000),
    }
}

fn sample_webhook_fields(name: &str) -> WebhookFields {
    WebhookFields {
        name: name.to_owned(),
        url: "http://127.0.0.1:8080/hook".to_owned(),
        enabled: true,
        event_types: vec![WebhookEvent::MeetingEnhanced, WebhookEvent::RecipeCompleted],
        header_names: vec!["X-Custom".to_owned(), "Authorization".to_owned()],
    }
}

#[test]
fn v3_to_v4_migration_preserves_existing_rows_and_creates_empty_phase3_tables() {
    let root = TempDir::new().unwrap();
    let db_path = root.path().join("v3.sqlite3");
    let audio_dir = root.path().join("audio");
    fs::create_dir_all(&audio_dir).unwrap();

    {
        let conn = Connection::open(&db_path).unwrap();
        conn.pragma_update(None, "foreign_keys", "ON").unwrap();
        conn.execute_batch(include_str!("../../migrations/0001_init.sql"))
            .unwrap();
        conn.execute_batch(include_str!(
            "../../migrations/0002_phase2_memory_calendar.sql"
        ))
        .unwrap();
        conn.execute_batch(include_str!(
            "../../migrations/0003_local_only_meetings.sql"
        ))
        .unwrap();
        conn.execute_batch(
            "INSERT INTO meetings
                (id, title, created_at, duration_sec, status, vault_path, local_only)
             VALUES ('m1', 'Board Sync', '2026-05-01T10:00:00Z', 1200, 'ready', '/vault/m1.md', 1);
             INSERT INTO transcript_segments
                (id, meeting_id, track, speaker_label, start_ms, end_ms, text, is_final)
             VALUES ('s1', 'm1', 'others', 'Speaker 1', 100, 1500, 'Let us ship Friday', 1);
             INSERT INTO commitments
                (id, meeting_id, owner, text, status, due_hint, timestamp_ms, created_at, user_owned)
             VALUES ('c1', 'm1', 'Alex', 'Send release notes', 'open', 'Friday', 100, '2026-05-01T10:05:00Z', 1);
             INSERT INTO speakers (id, name, created_at)
             VALUES ('sp1', 'Alex', '2026-05-01T10:00:00Z');
             INSERT INTO settings (key, value) VALUES ('stt_model', 'nova-3-general');
             PRAGMA user_version = 3;",
        )
        .unwrap();
    }

    let store = Store::open(&db_path, &audio_dir).unwrap();

    let version: i64 = store
        .with_conn(|conn| {
            conn.pragma_query_one(None, "user_version")
                .map_err(super::db::storage_err)
        })
        .unwrap();
    assert_eq!(version, 5);

    let meetings = store.list_meetings().unwrap();
    assert_eq!(meetings.len(), 1);
    assert_eq!(meetings[0].id, "m1");
    assert_eq!(meetings[0].title, "Board Sync");
    assert!(meetings[0].local_only);

    let commitments = store
        .list_commitments(&CommitmentFilter::default())
        .unwrap();
    assert_eq!(commitments.len(), 1);
    assert_eq!(commitments[0].id, "c1");
    assert_eq!(commitments[0].text, "Send release notes");

    let settings = store.settings().unwrap();
    assert_eq!(settings.stt_model, "nova-3-general");

    store
        .with_conn(|conn| {
            let seg_count: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM transcript_segments WHERE meeting_id = 'm1'",
                    [],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(seg_count, 1);

            let speaker_name: String = conn
                .query_row("SELECT name FROM speakers WHERE id = 'sp1'", [], |r| {
                    r.get(0)
                })
                .unwrap();
            assert_eq!(speaker_name, "Alex");

            for table in [
                "recipes",
                "recipe_runs",
                "webhooks",
                "webhook_deliveries",
                "agenda_items",
                "meeting_markers",
                "commitment_tombstones",
                "calendar_cache",
            ] {
                let count: i64 = conn
                    .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0))
                    .unwrap();
                assert_eq!(count, 0, "expected new table {table} to be empty");
            }
            Ok(())
        })
        .unwrap();
}

#[test]
fn foreign_keys_cascades_and_check_constraints() {
    let env = TestEnv::new();
    let meeting = env.create_meeting("Cascade Check");

    let run = env
        .store
        .save_recipe_run(&NewRecipeRun {
            meeting_id: meeting.id.clone(),
            recipe_id: "builtin:summary".into(),
            recipe_name: "Summary".into(),
            output_format: RecipeFormat::Markdown,
            output: "- Done".into(),
            llm_provider: LlmProviderKind::Anthropic,
            llm_model: "claude-sonnet".into(),
        })
        .unwrap();

    let webhook = env
        .store
        .insert_webhook(
            "wh-1",
            &sample_webhook_fields("Ops"),
            "webhook.wh-1.signing",
        )
        .unwrap();
    let delivery = env
        .store
        .create_delivery(&NewDelivery {
            webhook_id: webhook.id.clone(),
            meeting_id: Some(meeting.id.clone()),
            recipe_run_id: Some(run.id.clone()),
            event: WebhookEvent::RecipeCompleted,
            trigger: WebhookTrigger::Manual,
            status: DeliveryStatus::Pending,
            error: None,
        })
        .unwrap();

    env.store
        .add_agenda_item(
            &AgendaOwner::Meeting {
                meeting_id: meeting.id.clone(),
            },
            "Review Q3",
            AgendaSource::User,
        )
        .unwrap();

    let action_marker = env
        .store
        .create_marker(
            &meeting.id,
            MarkerKind::Action,
            5_000,
            "Follow up with legal",
        )
        .unwrap();
    let cid = action_marker.commitment_id.clone().unwrap();

    // Deleting the commitment clears the marker's commitment_id and records a tombstone.
    env.store.delete_commitment(&cid).unwrap();
    let markers = env.store.list_markers(&meeting.id).unwrap();
    assert_eq!(markers.len(), 1);
    assert_eq!(markers[0].commitment_id, None);

    // Deleting the meeting cascades runs, agenda items, markers, and tombstones,
    // while keeping deliveries with meeting_id and recipe_run_id cleared to NULL.
    env.store.delete_meeting(&meeting.id).unwrap();
    assert!(env.store.list_recipe_runs(&meeting.id).unwrap().is_empty());
    assert!(
        env.store
            .agenda_items(&AgendaOwner::Meeting {
                meeting_id: meeting.id.clone(),
            })
            .unwrap()
            .is_empty()
    );
    assert!(env.store.list_markers(&meeting.id).unwrap().is_empty());

    let tombstones: i64 = env
        .store
        .with_conn(|conn| {
            conn.query_row(
                "SELECT COUNT(*) FROM commitment_tombstones WHERE meeting_id = ?1",
                [&meeting.id],
                |r| r.get(0),
            )
            .map_err(super::db::storage_err)
        })
        .unwrap();
    assert_eq!(tombstones, 0);

    let kept_delivery = env.store.delivery(&delivery.id).unwrap();
    assert_eq!(kept_delivery.meeting_id, None);
    assert_eq!(kept_delivery.recipe_run_id, None);

    // Deleting the webhook cascades its deliveries.
    env.store.delete_webhook(&webhook.id).unwrap();
    assert!(matches!(
        env.store.delivery(&delivery.id),
        Err(AppError::NotFound(_))
    ));

    // CHECK constraints reject bad values.
    let m2 = env.create_meeting("Constraint Check");
    let wh2 = env
        .store
        .insert_webhook(
            "wh-2",
            &sample_webhook_fields("Audit"),
            "webhook.wh-2.signing",
        )
        .unwrap();
    env.store
        .with_conn(|conn| {
            // Blank recipe name
            assert!(
                conn.execute(
                    "INSERT INTO recipes (id, name, instructions, output_format, created_at, updated_at)
                     VALUES ('r-bad', '   ', 'do it', 'markdown', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')",
                    [],
                )
                .is_err()
            );
            // Invalid recipe format
            assert!(
                conn.execute(
                    "INSERT INTO recipes (id, name, instructions, output_format, created_at, updated_at)
                     VALUES ('r-bad2', 'Good', 'do it', 'yaml', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')",
                    [],
                )
                .is_err()
            );
            // Invalid webhook enabled flag
            assert!(
                conn.execute(
                    "INSERT INTO webhooks (id, name, url, enabled, signing_secret_ref, created_at, updated_at)
                     VALUES ('w-bad', 'Bad', 'http://127.0.0.1', 2, 'ref', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')",
                    [],
                )
                .is_err()
            );
            // Invalid delivery status and negative attempts
            assert!(
                conn.execute(
                    "INSERT INTO webhook_deliveries
                        (id, webhook_id, event_type, trigger_kind, status, attempts, created_at, updated_at)
                     VALUES ('d-bad', ?1, 'test', 'manual', 'unknown', 0, '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')",
                    [&wh2.id],
                )
                .is_err()
            );
            assert!(
                conn.execute(
                    "INSERT INTO webhook_deliveries
                        (id, webhook_id, event_type, trigger_kind, status, attempts, created_at, updated_at)
                     VALUES ('d-bad2', ?1, 'test', 'manual', 'pending', -1, '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')",
                    [&wh2.id],
                )
                .is_err()
            );
            // Agenda item with both owners set, or neither set, or negative checked_at_ms
            assert!(
                conn.execute(
                    "INSERT INTO agenda_items (id, meeting_id, event_id, position, text, source, created_at)
                     VALUES ('a-bad1', ?1, 'ev-1', 0, 'Both', 'user', '2026-01-01T00:00:00Z')",
                    [&m2.id],
                )
                .is_err()
            );
            assert!(
                conn.execute(
                    "INSERT INTO agenda_items (id, meeting_id, event_id, position, text, source, created_at)
                     VALUES ('a-bad2', NULL, NULL, 0, 'Neither', 'user', '2026-01-01T00:00:00Z')",
                    [],
                )
                .is_err()
            );
            assert!(
                conn.execute(
                    "INSERT INTO agenda_items (id, meeting_id, event_id, position, text, checked, checked_at_ms, source, created_at)
                     VALUES ('a-bad3', ?1, NULL, 0, 'Neg', 1, -5, 'user', '2026-01-01T00:00:00Z')",
                    [&m2.id],
                )
                .is_err()
            );
            // Marker with invalid kind, negative timestamp, or blank text
            assert!(
                conn.execute(
                    "INSERT INTO meeting_markers (id, meeting_id, kind, timestamp_ms, text, created_at)
                     VALUES ('mk-bad1', ?1, 'note', 10, 'Hello', '2026-01-01T00:00:00Z')",
                    [&m2.id],
                )
                .is_err()
            );
            assert!(
                conn.execute(
                    "INSERT INTO meeting_markers (id, meeting_id, kind, timestamp_ms, text, created_at)
                     VALUES ('mk-bad2', ?1, 'decision', -1, 'Hello', '2026-01-01T00:00:00Z')",
                    [&m2.id],
                )
                .is_err()
            );
            assert!(
                conn.execute(
                    "INSERT INTO meeting_markers (id, meeting_id, kind, timestamp_ms, text, created_at)
                     VALUES ('mk-bad3', ?1, 'decision', 0, '   ', '2026-01-01T00:00:00Z')",
                    [&m2.id],
                )
                .is_err()
            );
            Ok(())
        })
        .unwrap();
}

#[test]
fn recipes_and_recipe_runs_crud_ordering_and_not_found() {
    let env = TestEnv::new();
    let meeting = env.create_meeting("Product Review");
    env.store
        .save_raw_notes(&meeting.id, "- raw line", &[])
        .unwrap();
    env.store
        .save_enhanced_notes(&meeting.id, "- enhanced line")
        .unwrap();

    // Built-in and unknown ids are NotFound.
    assert!(matches!(
        env.store.custom_recipe("builtin:summary"),
        Err(AppError::NotFound(_))
    ));
    assert!(matches!(
        env.store.custom_recipe("missing"),
        Err(AppError::NotFound(_))
    ));
    assert!(matches!(
        env.store.update_recipe(
            "builtin:summary",
            &RecipeDraft {
                name: "Hack".into(),
                instructions: "No".into(),
                output_format: RecipeFormat::Markdown,
            }
        ),
        Err(AppError::NotFound(_))
    ));
    assert!(matches!(
        env.store.delete_recipe("missing"),
        Err(AppError::NotFound(_))
    ));

    let z = env
        .store
        .create_recipe(&RecipeDraft {
            name: "Zebra brief".into(),
            instructions: "Summarize concisely".into(),
            output_format: RecipeFormat::PlainText,
        })
        .unwrap();
    let a = env
        .store
        .create_recipe(&RecipeDraft {
            name: "alpha json".into(),
            instructions: "Return JSON".into(),
            output_format: RecipeFormat::Json,
        })
        .unwrap();
    assert!(!z.id.starts_with("builtin:"));
    assert!(!z.built_in);

    let list = env.store.list_custom_recipes().unwrap();
    assert_eq!(list.len(), 2);
    assert_eq!(list[0].id, a.id);
    assert_eq!(list[1].id, z.id);

    let fetched = env.store.custom_recipe(&a.id).unwrap();
    assert_eq!(fetched, a);

    let updated = env
        .store
        .update_recipe(
            &z.id,
            &RecipeDraft {
                name: "Beta brief".into(),
                instructions: "Updated instructions".into(),
                output_format: RecipeFormat::Markdown,
            },
        )
        .unwrap();
    assert_eq!(updated.name, "Beta brief");
    assert_eq!(updated.output_format, RecipeFormat::Markdown);

    // Save two runs for the meeting; newest first even when created within the same second.
    let run1 = env
        .store
        .save_recipe_run(&NewRecipeRun {
            meeting_id: meeting.id.clone(),
            recipe_id: updated.id.clone(),
            recipe_name: updated.name.clone(),
            output_format: RecipeFormat::Markdown,
            output: "First output".into(),
            llm_provider: LlmProviderKind::OpenaiCompatible,
            llm_model: "gpt-4o".into(),
        })
        .unwrap();
    let run2 = env
        .store
        .save_recipe_run(&NewRecipeRun {
            meeting_id: meeting.id.clone(),
            recipe_id: a.id.clone(),
            recipe_name: a.name.clone(),
            output_format: RecipeFormat::Json,
            output: r#"{"ok":true}"#.into(),
            llm_provider: LlmProviderKind::Ollama,
            llm_model: "llama3".into(),
        })
        .unwrap();

    // Unknown meeting returns NotFound.
    assert!(matches!(
        env.store.save_recipe_run(&NewRecipeRun {
            meeting_id: "no-such-meeting".into(),
            recipe_id: a.id.clone(),
            recipe_name: a.name.clone(),
            output_format: RecipeFormat::Json,
            output: "{}".into(),
            llm_provider: LlmProviderKind::Anthropic,
            llm_model: "claude".into(),
        }),
        Err(AppError::NotFound(_))
    ));

    // Deleting the recipe leaves saved runs intact with their stored name.
    env.store.delete_recipe(&updated.id).unwrap();
    let runs = env.store.list_recipe_runs(&meeting.id).unwrap();
    assert_eq!(runs.len(), 2);
    assert_eq!(runs[0].id, run2.id);
    assert_eq!(runs[1].id, run1.id);
    assert_eq!(runs[1].recipe_name, "Beta brief");
    assert_eq!(env.store.recipe_run(&run1.id).unwrap(), run1);

    // Saving runs never touches raw or enhanced notes.
    let detail = env.store.meeting(&meeting.id).unwrap();
    assert_eq!(detail.raw_notes, "- raw line");
    assert_eq!(detail.enhanced_notes.as_deref(), Some("- enhanced line"));

    env.store.delete_recipe_run(&run1.id).unwrap();
    assert!(matches!(
        env.store.recipe_run(&run1.id),
        Err(AppError::NotFound(_))
    ));
    assert!(matches!(
        env.store.delete_recipe_run(&run1.id),
        Err(AppError::NotFound(_))
    ));
}

#[test]
fn webhooks_and_deliveries_cap_ordering_and_not_found() {
    let env = TestEnv::new();
    let meeting = env.create_meeting("Webhook Sync");

    assert!(matches!(
        env.store.webhook("missing"),
        Err(AppError::NotFound(_))
    ));
    assert!(matches!(
        env.store.webhook_secret_ref("missing"),
        Err(AppError::NotFound(_))
    ));
    assert!(matches!(
        env.store
            .update_webhook("missing", &sample_webhook_fields("X")),
        Err(AppError::NotFound(_))
    ));
    assert!(matches!(
        env.store.delete_webhook("missing"),
        Err(AppError::NotFound(_))
    ));

    let wh_b = env
        .store
        .insert_webhook(
            "wh-b",
            &sample_webhook_fields("Zapier"),
            "webhook.wh-b.signing",
        )
        .unwrap();
    let wh_a = env
        .store
        .insert_webhook(
            "wh-a",
            &sample_webhook_fields("alerting"),
            "webhook.wh-a.signing",
        )
        .unwrap();

    let listed = env.store.list_webhooks().unwrap();
    assert_eq!(listed.len(), 2);
    assert_eq!(listed[0].id, wh_a.id);
    assert_eq!(listed[1].id, wh_b.id);
    assert_eq!(
        env.store.webhook_secret_ref("wh-a").unwrap(),
        "webhook.wh-a.signing"
    );

    let updated = env
        .store
        .update_webhook(
            "wh-a",
            &WebhookFields {
                name: "Alerting v2".into(),
                url: "https://example.com/hook".into(),
                enabled: false,
                event_types: vec![WebhookEvent::MeetingEnhanced],
                header_names: vec!["X-Token".into()],
            },
        )
        .unwrap();
    assert_eq!(updated.name, "Alerting v2");
    assert!(!updated.enabled);
    assert_eq!(updated.header_names, vec!["X-Token"]);
    assert_eq!(updated.created_at, wh_a.created_at);

    // Broken foreign keys in create_delivery return NotFound.
    assert!(matches!(
        env.store.create_delivery(&NewDelivery {
            webhook_id: "no-webhook".into(),
            meeting_id: None,
            recipe_run_id: None,
            event: WebhookEvent::Test,
            trigger: WebhookTrigger::Manual,
            status: DeliveryStatus::Pending,
            error: None,
        }),
        Err(AppError::NotFound(_))
    ));
    assert!(matches!(
        env.store.create_delivery(&NewDelivery {
            webhook_id: wh_a.id.clone(),
            meeting_id: Some("no-meeting".into()),
            recipe_run_id: None,
            event: WebhookEvent::MeetingEnhanced,
            trigger: WebhookTrigger::Automatic,
            status: DeliveryStatus::Pending,
            error: None,
        }),
        Err(AppError::NotFound(_))
    ));
    assert!(matches!(
        env.store.create_delivery(&NewDelivery {
            webhook_id: wh_a.id.clone(),
            meeting_id: Some(meeting.id.clone()),
            recipe_run_id: Some("no-run".into()),
            event: WebhookEvent::RecipeCompleted,
            trigger: WebhookTrigger::Manual,
            status: DeliveryStatus::Pending,
            error: None,
        }),
        Err(AppError::NotFound(_))
    ));

    // Delivery starts with 0 attempts and updates all 4 fields.
    let first = env
        .store
        .create_delivery(&NewDelivery {
            webhook_id: wh_a.id.clone(),
            meeting_id: Some(meeting.id.clone()),
            recipe_run_id: None,
            event: WebhookEvent::MeetingEnhanced,
            trigger: WebhookTrigger::Automatic,
            status: DeliveryStatus::Pending,
            error: None,
        })
        .unwrap();
    assert_eq!(first.attempts, 0);
    assert_eq!(first.response_status, None);

    let updated_del = env
        .store
        .update_delivery(
            &first.id,
            &DeliveryUpdate {
                status: DeliveryStatus::Failed,
                attempts: 3,
                response_status: Some(502),
                error: Some("Bad Gateway".into()),
            },
        )
        .unwrap();
    assert_eq!(updated_del.status, DeliveryStatus::Failed);
    assert_eq!(updated_del.attempts, 3);
    assert_eq!(updated_del.response_status, Some(502));
    assert_eq!(updated_del.error.as_deref(), Some("Bad Gateway"));

    assert!(matches!(
        env.store.update_delivery(
            "no-delivery",
            &DeliveryUpdate {
                status: DeliveryStatus::Delivered,
                attempts: 1,
                response_status: Some(200),
                error: None,
            }
        ),
        Err(AppError::NotFound(_))
    ));

    // Insert 504 more deliveries (total 505): log stays capped at MAX_DELIVERIES (500)
    // and oldest entries (including `first`) are dropped.
    let mut created_ids = vec![first.id.clone()];
    for i in 0..504 {
        let wid = if i % 2 == 0 { &wh_a.id } else { &wh_b.id };
        let d = env
            .store
            .create_delivery(&NewDelivery {
                webhook_id: wid.clone(),
                meeting_id: None,
                recipe_run_id: None,
                event: WebhookEvent::Test,
                trigger: WebhookTrigger::Manual,
                status: DeliveryStatus::Delivered,
                error: None,
            })
            .unwrap();
        created_ids.push(d.id);
    }

    let all = env
        .store
        .list_deliveries(None, MAX_DELIVERIES + 100)
        .unwrap();
    assert_eq!(all.len(), MAX_DELIVERIES as usize);
    // Newest first.
    assert_eq!(all[0].id, *created_ids.last().unwrap());
    assert_eq!(all[499].id, created_ids[5]);
    // The 5 oldest were pruned.
    for dropped_id in &created_ids[..5] {
        assert!(matches!(
            env.store.delivery(dropped_id),
            Err(AppError::NotFound(_))
        ));
    }

    let only_a = env.store.list_deliveries(Some(&wh_a.id), 10).unwrap();
    assert_eq!(only_a.len(), 10);
    assert!(only_a.iter().all(|d| d.webhook_id == wh_a.id));
}

#[test]
fn agenda_positions_seed_claim_and_prune() {
    let env = TestEnv::new();
    let meeting = env.create_meeting("Weekly Standup");
    let m_owner = AgendaOwner::Meeting {
        meeting_id: meeting.id.clone(),
    };
    let e_owner = AgendaOwner::Event {
        event_id: "cal-evt-1".into(),
    };

    // Unknown meeting returns NotFound on writes.
    assert!(matches!(
        env.store.add_agenda_item(
            &AgendaOwner::Meeting {
                meeting_id: "missing".into(),
            },
            "Item",
            AgendaSource::User,
        ),
        Err(AppError::NotFound(_))
    ));
    assert!(matches!(
        env.store.seed_agenda(
            &AgendaOwner::Meeting {
                meeting_id: "missing".into(),
            },
            &["A".into()],
        ),
        Err(AppError::NotFound(_))
    ));
    assert!(matches!(
        env.store.claim_event_agenda("cal-evt-1", "missing"),
        Err(AppError::NotFound(_))
    ));

    // Seed only when empty.
    let seeded = env
        .store
        .seed_agenda(&e_owner, &["Topic 1".into(), "Topic 2".into()])
        .unwrap();
    assert_eq!(seeded.len(), 2);
    assert_eq!(seeded[0].position, 0);
    assert_eq!(seeded[1].position, 1);
    assert!(seeded.iter().all(|i| i.source == AgendaSource::Calendar));

    let seeded_again = env
        .store
        .seed_agenda(&e_owner, &["Should be ignored".into()])
        .unwrap();
    assert_eq!(seeded_again.len(), 2);
    assert_eq!(seeded_again[0].text, "Topic 1");

    // Add, update, check/uncheck, delete closes gaps.
    let items = env
        .store
        .add_agenda_item(&m_owner, "First", AgendaSource::User)
        .unwrap();
    assert_eq!(items.len(), 1);
    let items = env
        .store
        .add_agenda_item(&m_owner, "Second", AgendaSource::User)
        .unwrap();
    assert_eq!(items.len(), 2);
    let items = env
        .store
        .add_agenda_item(&m_owner, "Third", AgendaSource::User)
        .unwrap();
    assert_eq!(
        items.iter().map(|i| i.position).collect::<Vec<_>>(),
        vec![0, 1, 2]
    );

    let items = env
        .store
        .update_agenda_item(&items[1].id, "Second edited")
        .unwrap();
    assert_eq!(items[1].text, "Second edited");

    let items = env
        .store
        .set_agenda_item_checked(&items[1].id, true, Some(12_345))
        .unwrap();
    assert!(items[1].checked);
    assert_eq!(items[1].checked_at_ms, Some(12_345));

    // Unchecking clears checked_at_ms even if a timestamp is passed.
    let items = env
        .store
        .set_agenda_item_checked(&items[1].id, false, Some(99_999))
        .unwrap();
    assert!(!items[1].checked);
    assert_eq!(items[1].checked_at_ms, None);

    // Deleting middle item closes the gap to [0, 1].
    let items = env.store.delete_agenda_item(&items[1].id).unwrap();
    assert_eq!(items.len(), 2);
    assert_eq!(items[0].text, "First");
    assert_eq!(items[0].position, 0);
    assert_eq!(items[1].text, "Third");
    assert_eq!(items[1].position, 1);

    assert!(matches!(
        env.store.update_agenda_item("missing", "x"),
        Err(AppError::NotFound(_))
    ));
    assert!(matches!(
        env.store.set_agenda_item_checked("missing", true, None),
        Err(AppError::NotFound(_))
    ));
    assert!(matches!(
        env.store.delete_agenda_item("missing"),
        Err(AppError::NotFound(_))
    ));

    // Claiming event agenda appends event's items after meeting's own items.
    let claimed = env
        .store
        .claim_event_agenda("cal-evt-1", &meeting.id)
        .unwrap();
    assert_eq!(claimed.len(), 4);
    assert_eq!(
        claimed.iter().map(|i| i.text.as_str()).collect::<Vec<_>>(),
        vec!["First", "Third", "Topic 1", "Topic 2"]
    );
    assert_eq!(
        claimed.iter().map(|i| i.position).collect::<Vec<_>>(),
        vec![0, 1, 2, 3]
    );
    assert!(claimed.iter().all(|i| i.owner == m_owner));
    assert!(env.store.agenda_items(&e_owner).unwrap().is_empty());

    // Prune removes only unclaimed event-owned items older than `before`.
    let old_event = AgendaOwner::Event {
        event_id: "old-evt".into(),
    };
    let fresh_event = AgendaOwner::Event {
        event_id: "fresh-evt".into(),
    };
    env.store
        .add_agenda_item(&old_event, "Stale topic", AgendaSource::Calendar)
        .unwrap();
    env.store
        .add_agenda_item(&fresh_event, "Fresh topic", AgendaSource::Calendar)
        .unwrap();
    env.store
        .with_conn(|conn| {
            conn.execute(
                "UPDATE agenda_items SET created_at = '2020-01-01T00:00:00Z'
                 WHERE event_id = 'old-evt' OR meeting_id = ?1",
                [&meeting.id],
            )
            .map_err(super::db::storage_err)?;
            Ok(())
        })
        .unwrap();

    let pruned = env
        .store
        .prune_event_agendas("2025-01-01T00:00:00Z")
        .unwrap();
    assert_eq!(pruned, 1);
    assert!(env.store.agenda_items(&old_event).unwrap().is_empty());
    assert_eq!(env.store.agenda_items(&fresh_event).unwrap().len(), 1);
    // Meeting-owned items were untouched even with an old created_at.
    assert_eq!(env.store.agenda_items(&m_owner).unwrap().len(), 4);
}

#[test]
fn markers_transactions_commitments_and_tombstones() {
    let env = TestEnv::new();
    let meeting = env.create_meeting("Design Review");

    assert!(matches!(
        env.store
            .create_marker("missing", MarkerKind::Decision, 100, "Decided"),
        Err(AppError::NotFound(_))
    ));
    assert!(matches!(
        env.store.update_marker("missing", "New"),
        Err(AppError::NotFound(_))
    ));
    assert!(matches!(
        env.store.delete_marker("missing"),
        Err(AppError::NotFound(_))
    ));

    // Action marker with invalid timestamp rolls back both commitment and marker.
    assert!(
        env.store
            .create_marker(&meeting.id, MarkerKind::Action, -10, "Bad time")
            .is_err()
    );
    assert!(
        env.store
            .list_commitments(&CommitmentFilter::default())
            .unwrap()
            .is_empty()
    );

    let decision = env
        .store
        .create_marker(&meeting.id, MarkerKind::Decision, 9_000, "Use SQLite WAL")
        .unwrap();
    assert_eq!(decision.commitment_id, None);

    let action = env
        .store
        .create_marker(
            &meeting.id,
            MarkerKind::Action,
            3_000,
            "Ship v3->v4 migration",
        )
        .unwrap();
    let cid = action.commitment_id.clone().unwrap();

    // Ordered by timestamp_ms ascending.
    let markers = env.store.list_markers(&meeting.id).unwrap();
    assert_eq!(markers.len(), 2);
    assert_eq!(markers[0].id, action.id);
    assert_eq!(markers[1].id, decision.id);

    // Action marker created an open, user-owned commitment visible in list_commitments.
    let commitments = env
        .store
        .list_commitments(&CommitmentFilter {
            meeting_id: Some(meeting.id.clone()),
            status: Some(CommitmentStatus::Open),
        })
        .unwrap();
    assert_eq!(commitments.len(), 1);
    assert_eq!(commitments[0].id, cid);
    assert_eq!(commitments[0].owner, None);
    assert_eq!(commitments[0].due_hint, None);
    assert_eq!(commitments[0].timestamp_ms, Some(3_000));
    assert_eq!(commitments[0].text, "Ship v3->v4 migration");

    // Updating the action marker rewrites the commitment and tombstones the old text.
    let updated = env
        .store
        .update_marker(&action.id, "Ship phase 3 storage")
        .unwrap();
    assert_eq!(updated.text, "Ship phase 3 storage");
    let commitments = env
        .store
        .list_commitments(&CommitmentFilter::default())
        .unwrap();
    assert_eq!(commitments[0].text, "Ship phase 3 storage");

    // Re-extracting the old text must not resurrect it.
    env.store
        .replace_extracted_commitments(&meeting.id, &[commitment_draft("Ship v3->v4 migration")])
        .unwrap();
    let commitments = env
        .store
        .list_commitments(&CommitmentFilter::default())
        .unwrap();
    assert_eq!(commitments.len(), 1);
    assert_eq!(commitments[0].text, "Ship phase 3 storage");

    // Deleting the action marker deletes the commitment and tombstones its current text.
    env.store.delete_marker(&action.id).unwrap();
    assert!(
        env.store
            .list_commitments(&CommitmentFilter::default())
            .unwrap()
            .is_empty()
    );
    env.store
        .replace_extracted_commitments(&meeting.id, &[commitment_draft("Ship phase 3 storage")])
        .unwrap();
    assert!(
        env.store
            .list_commitments(&CommitmentFilter::default())
            .unwrap()
            .is_empty()
    );

    // Updating or deleting an action marker whose commitment was already deleted still succeeds.
    let orphan = env
        .store
        .create_marker(&meeting.id, MarkerKind::Action, 12_000, "Temp action")
        .unwrap();
    env.store
        .delete_commitment(orphan.commitment_id.as_deref().unwrap())
        .unwrap();
    let updated_orphan = env
        .store
        .update_marker(&orphan.id, "Still editable")
        .unwrap();
    assert_eq!(updated_orphan.commitment_id, None);
    assert_eq!(updated_orphan.text, "Still editable");
    env.store.delete_marker(&orphan.id).unwrap();
}

#[test]
fn commitment_tombstones_survive_re_enhancement_and_are_per_meeting() {
    let env = TestEnv::new();
    let m1 = env.create_meeting("Meeting 1");
    let m2 = env.create_meeting("Meeting 2");

    // Extract A and B.
    env.store
        .replace_extracted_commitments(
            &m1.id,
            &[
                commitment_draft("Send Q3 deck."),
                commitment_draft("Book user interviews"),
            ],
        )
        .unwrap();
    let initial = env
        .store
        .list_commitments(&CommitmentFilter {
            meeting_id: Some(m1.id.clone()),
            status: None,
        })
        .unwrap();
    assert_eq!(initial.len(), 2);
    let item_a = initial
        .iter()
        .find(|c| c.text == "Send Q3 deck.")
        .unwrap()
        .clone();
    let item_b = initial
        .iter()
        .find(|c| c.text == "Book user interviews")
        .unwrap()
        .clone();

    // Delete A, then re-extract A (with different case/punctuation), B, and C.
    env.store.delete_commitment(&item_a.id).unwrap();
    env.store
        .replace_extracted_commitments(
            &m1.id,
            &[
                commitment_draft("  send   q3 deck! "),
                commitment_draft("Book user interviews"),
                commitment_draft("Draft launch blog"),
            ],
        )
        .unwrap();

    let after_re = env
        .store
        .list_commitments(&CommitmentFilter {
            meeting_id: Some(m1.id.clone()),
            status: None,
        })
        .unwrap();
    let texts: Vec<&str> = after_re.iter().map(|c| c.text.as_str()).collect();
    assert_eq!(after_re.len(), 2);
    assert!(!texts.iter().any(|t| t.to_lowercase().contains("q3 deck")));
    assert!(texts.contains(&"Book user interviews"));
    assert!(texts.contains(&"Draft launch blog"));

    // Rewriting B and extracting old B again does not duplicate it.
    let current_b = after_re
        .iter()
        .find(|c| c.text == "Book user interviews")
        .unwrap();
    assert_ne!(current_b.id, item_b.id);
    env.store
        .update_commitment(
            &current_b.id,
            &commitment_draft("Book 5 customer interviews"),
        )
        .unwrap();
    env.store
        .replace_extracted_commitments(
            &m1.id,
            &[
                commitment_draft("Book user interviews"),
                commitment_draft("Book 5 customer interviews"),
            ],
        )
        .unwrap();
    let after_rewrite = env
        .store
        .list_commitments(&CommitmentFilter {
            meeting_id: Some(m1.id.clone()),
            status: None,
        })
        .unwrap();
    assert_eq!(after_rewrite.len(), 1);
    assert_eq!(after_rewrite[0].text, "Book 5 customer interviews");

    // User-created then deleted commitment is not extracted later.
    let manual = env
        .store
        .create_commitment(&m1.id, &commitment_draft("Prepare demo script"))
        .unwrap();
    env.store.delete_commitment(&manual.id).unwrap();
    env.store
        .replace_extracted_commitments(&m1.id, &[commitment_draft("prepare demo script.")])
        .unwrap();
    let after_manual = env
        .store
        .list_commitments(&CommitmentFilter {
            meeting_id: Some(m1.id.clone()),
            status: None,
        })
        .unwrap();
    assert_eq!(after_manual.len(), 1);
    assert_eq!(after_manual[0].text, "Book 5 customer interviews");

    // Another meeting still gets A.
    env.store
        .replace_extracted_commitments(&m2.id, &[commitment_draft("Send Q3 deck.")])
        .unwrap();
    let m2_items = env
        .store
        .list_commitments(&CommitmentFilter {
            meeting_id: Some(m2.id.clone()),
            status: None,
        })
        .unwrap();
    assert_eq!(m2_items.len(), 1);
    assert_eq!(m2_items[0].text, "Send Q3 deck.");

    // Punctuation-only text has an empty normalized key and records no tombstone.
    let punct = env
        .store
        .create_commitment(&m2.id, &commitment_draft("!!!"))
        .unwrap();
    env.store.delete_commitment(&punct.id).unwrap();
    let m2_tombstones: i64 = env
        .store
        .with_conn(|conn| {
            conn.query_row(
                "SELECT COUNT(*) FROM commitment_tombstones WHERE meeting_id = ?1",
                [&m2.id],
                |r| r.get(0),
            )
            .map_err(super::db::storage_err)
        })
        .unwrap();
    assert_eq!(m2_tombstones, 0);
}

#[test]
fn corrupted_stored_enum_or_json_is_a_storage_error() {
    let env = TestEnv::new();
    let wh = env
        .store
        .insert_webhook("wh-corrupt", &sample_webhook_fields("Test"), "ref")
        .unwrap();
    env.store
        .with_conn(|conn| {
            conn.execute(
                "UPDATE webhooks SET event_types = '{not-json' WHERE id = ?1",
                [&wh.id],
            )
            .map_err(super::db::storage_err)?;
            Ok(())
        })
        .unwrap();
    assert!(matches!(
        env.store.webhook(&wh.id),
        Err(AppError::Storage(_))
    ));
}

#[test]
fn injection_style_strings_round_trip_unchanged() {
    let env = TestEnv::new();
    let tricky = "O'Brien; DROP TABLE meetings; -- %_ \"quoted\" 'OR 1=1'";
    let meeting = env.create_meeting(tricky);

    let recipe = env
        .store
        .create_recipe(&RecipeDraft {
            name: tricky.into(),
            instructions: tricky.into(),
            output_format: RecipeFormat::Markdown,
        })
        .unwrap();
    assert_eq!(env.store.custom_recipe(&recipe.id).unwrap().name, tricky);

    let run = env
        .store
        .save_recipe_run(&NewRecipeRun {
            meeting_id: meeting.id.clone(),
            recipe_id: tricky.into(),
            recipe_name: tricky.into(),
            output_format: RecipeFormat::PlainText,
            output: tricky.into(),
            llm_provider: LlmProviderKind::Anthropic,
            llm_model: tricky.into(),
        })
        .unwrap();
    assert_eq!(env.store.recipe_run(&run.id).unwrap().output, tricky);

    let wh = env
        .store
        .insert_webhook(
            tricky,
            &WebhookFields {
                name: tricky.into(),
                url: format!("http://127.0.0.1:9000/{tricky}"),
                enabled: true,
                event_types: vec![WebhookEvent::MeetingEnhanced],
                header_names: vec![tricky.into()],
            },
            tricky,
        )
        .unwrap();
    let fetched_wh = env.store.webhook(&wh.id).unwrap();
    assert_eq!(fetched_wh.name, tricky);
    assert_eq!(fetched_wh.header_names, vec![tricky]);
    assert_eq!(env.store.webhook_secret_ref(&wh.id).unwrap(), tricky);

    let event_owner = AgendaOwner::Event {
        event_id: tricky.into(),
    };
    let agenda = env
        .store
        .add_agenda_item(&event_owner, tricky, AgendaSource::User)
        .unwrap();
    assert_eq!(agenda[0].text, tricky);

    let marker = env
        .store
        .create_marker(&meeting.id, MarkerKind::Action, 42, tricky)
        .unwrap();
    assert_eq!(marker.text, tricky);
    let markers = env.store.list_markers(&meeting.id).unwrap();
    assert_eq!(markers[0].text, tricky);

    // Table is still intact.
    assert_eq!(env.store.list_meetings().unwrap().len(), 1);
}
