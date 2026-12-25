use std::{fs, os::unix::fs::symlink, path::Path};

use tempfile::TempDir;

use super::{
    build_redacted_diagnostics_json_with_context, collect_home_variants, db_health,
    evaluate_mcp_health, inbox_health, integrity_from_result, redact_device_name, redact_home_path,
    redacted_counts, scrub_health_report, vault_health, write_diagnostics_file,
};
use crate::{
    contracts::{
        AppError, AppleSpeechAvailability, AppleSpeechStatus, AudioDeviceHealth, CommitmentDraft,
        CommitmentFilter, GlossaryDraft, HealthPermissions, HealthReport, InboxState, InboxStatus,
        LlmProviderKind, MeetingStatus, ModelId, NewRecipeRun, PermissionState, PrivacyMode,
        RecipeDraft, RecipeFormat, SecretsStatus, SegmentDraft, Settings, Track, VaultState,
        WebhookEvent, WebhookFields,
    },
    diagnostics::redact::RedactionContext,
    storage::Store,
};

const CANARY_HOME: &str = "/Users/canaryuser";
const CANARY_ACCOUNT_NAME: &str = "Canary Person";
const CANARY_HOST: &str = "Canarys-MacBook-Pro.local";
const CANARY_DEVICE: &str = "Canary Person's AirPods";
const CANARY_TITLE: &str = "CANARY_TITLE_7731";
const CANARY_TRANSCRIPT: &str = "CANARY_TRANSCRIPT_5512";
const CANARY_RAW_NOTE: &str = "CANARY_NOTES_8840";
const CANARY_SPEAKER: &str = "CANARY_SPEAKER_2290";
const CANARY_GLOSSARY_TERM: &str = "CANARY_TERM_6604";
const CANARY_WEBHOOK_URL: &str = "https://hooks.example.invalid/CANARY_HOOK_3318";
const CANARY_KEY: &str = "sk-CANARY-SECRET-9901";

const CANARY_ENHANCED_NOTE: &str = "CANARY_ENHANCED_NOTE_BOARD_MEMO";
const CANARY_RECIPE_OUTPUT: &str = "CANARY_RECIPE_OUTPUT_PRIVATE";
const CANARY_GLOSSARY_HINT: &str = "CANARY_GLOSSARY_HINT";
const CANARY_WEBHOOK_NAME: &str = "CANARY_WEBHOOK_NAME";
const CANARY_SPACE_NAME: &str = "CANARY_SPACE_NAME";
const CANARY_COMMITMENT_TEXT: &str = "CANARY_COMMITMENT_PRIVATE_TEXT";

const ALL_CANARIES: [&str; 15] = [
    CANARY_HOME,
    CANARY_ACCOUNT_NAME,
    CANARY_HOST,
    CANARY_DEVICE,
    CANARY_TITLE,
    CANARY_TRANSCRIPT,
    CANARY_RAW_NOTE,
    CANARY_SPEAKER,
    CANARY_GLOSSARY_TERM,
    CANARY_WEBHOOK_URL,
    CANARY_KEY,
    CANARY_ENHANCED_NOTE,
    CANARY_RECIPE_OUTPUT,
    CANARY_GLOSSARY_HINT,
    CANARY_WEBHOOK_NAME,
];

fn storage_error(error: impl std::fmt::Display) -> AppError {
    AppError::Storage(error.to_string())
}

fn canary_identity() -> crate::diagnostics::UserIdentity {
    crate::diagnostics::UserIdentity::from_parts(
        Some(CANARY_HOST),
        Some("canaryuser"),
        Some(CANARY_ACCOUNT_NAME),
    )
}

fn canary_context() -> RedactionContext {
    RedactionContext {
        home_variants: vec![CANARY_HOME.to_owned()],
        identity: canary_identity(),
    }
}

struct CanaryEnv {
    _root: TempDir,
    store: Store,
}

impl CanaryEnv {
    fn new() -> Self {
        let root = TempDir::new().unwrap();
        let base = root.path();
        let audio = base.join("audio");
        let vault = base.join("vault");
        let inbox = base.join("inbox");
        for dir in [&audio, &vault, &inbox] {
            fs::create_dir_all(dir).unwrap();
        }
        let store = Store::open(&base.join("notetaker.sqlite3"), &audio).unwrap();
        let settings = Settings {
            vault_path: Some(vault.to_string_lossy().into_owned()),
            inbox_enabled: true,
            inbox_path: Some(inbox.to_string_lossy().into_owned()),
            privacy_mode: PrivacyMode::LocalOnly,
            local_stt_engine: crate::contracts::LocalSttEngine::AppleSpeech,
            mcp_allow_local_only: true,
            ..Settings::default()
        };
        store.save_settings(&settings).unwrap();
        Self { _root: root, store }
    }

    /// Points the stored settings at the simulated HOME `/Users/canaryuser` without needing
    /// write access to `/Users`, which is outside the test's temporary directory.
    fn point_settings_at_simulated_home(&self) {
        self.store
            .with_conn(|conn| {
                conn.execute(
                    "INSERT OR REPLACE INTO settings (key, value) VALUES ('vault_path', ?1)",
                    rusqlite::params![format!("{CANARY_HOME}/Vault")],
                )
                .map_err(storage_error)?;
                conn.execute(
                    "INSERT OR REPLACE INTO settings (key, value) VALUES ('inbox_path', ?1)",
                    rusqlite::params![format!("{CANARY_HOME}/Inbox")],
                )
                .map_err(storage_error)?;
                Ok(())
            })
            .unwrap();
    }
}

/// Writes distinct canary strings into every sensitive area of the store that diagnostics must
/// never expose.
fn insert_canaries(store: &Store) -> String {
    let meeting = store
        .create_meeting(Some(CANARY_TITLE), MeetingStatus::Ready)
        .unwrap();
    store
        .save_raw_notes(&meeting.id, CANARY_RAW_NOTE, &[])
        .unwrap();
    store
        .save_enhanced_notes(&meeting.id, CANARY_ENHANCED_NOTE)
        .unwrap();
    store
        .insert_segments(
            &meeting.id,
            &[SegmentDraft {
                track: Track::Others,
                speaker_label: "Speaker 1".to_owned(),
                start_ms: 0,
                end_ms: 1_500,
                text: CANARY_TRANSCRIPT.to_owned(),
                is_final: true,
            }],
        )
        .unwrap();

    let recipe = store
        .create_recipe(&RecipeDraft {
            name: "Canary recipe".to_owned(),
            instructions: "Summarize the meeting.".to_owned(),
            output_format: RecipeFormat::PlainText,
        })
        .unwrap();
    store
        .save_recipe_run(&NewRecipeRun {
            meeting_id: meeting.id.clone(),
            recipe_id: recipe.id,
            recipe_name: recipe.name,
            output_format: recipe.output_format,
            output: CANARY_RECIPE_OUTPUT.to_owned(),
            llm_provider: LlmProviderKind::Anthropic,
            llm_model: "canary-model".to_owned(),
        })
        .unwrap();

    store
        .add_glossary_term(&GlossaryDraft {
            term: CANARY_GLOSSARY_TERM.to_owned(),
            hint: Some(CANARY_GLOSSARY_HINT.to_owned()),
        })
        .unwrap();
    store
        .insert_webhook(
            "canary-webhook",
            &WebhookFields {
                name: CANARY_WEBHOOK_NAME.to_owned(),
                url: CANARY_WEBHOOK_URL.to_owned(),
                enabled: true,
                event_types: vec![WebhookEvent::MeetingEnhanced],
                header_names: vec!["Authorization".to_owned()],
            },
            "webhook.canary-webhook.signing",
        )
        .unwrap();
    store
        .create_commitment(
            &meeting.id,
            &CommitmentDraft {
                owner: Some("Canary Owner".to_owned()),
                text: CANARY_COMMITMENT_TEXT.to_owned(),
                due_hint: None,
                timestamp_ms: None,
            },
        )
        .unwrap();
    store.create_space(CANARY_SPACE_NAME).unwrap();

    store
        .with_conn(|conn| {
            conn.execute(
                "INSERT INTO speakers (id, name, created_at) VALUES (?1, ?2, ?3)",
                rusqlite::params!["canary-speaker", CANARY_SPEAKER, "2026-01-01T00:00:00Z"],
            )
            .map_err(storage_error)?;
            conn.execute(
                "INSERT INTO meeting_speakers
                    (meeting_id, label, speaker_id, match_state, speech_ms)
                 VALUES (?1, 'Speaker 1', 'canary-speaker', 'confirmed', 0)",
                rusqlite::params![&meeting.id],
            )
            .map_err(storage_error)?;
            // Simulated stored credential. Real keys live in the Keychain; an unknown settings
            // row proves the collector never dumps the settings table either.
            conn.execute(
                "INSERT OR REPLACE INTO settings (key, value) VALUES ('canary_api_key', ?1)",
                rusqlite::params![CANARY_KEY],
            )
            .map_err(storage_error)?;
            Ok(())
        })
        .unwrap();

    meeting.id
}

fn fixture_inbox_status() -> InboxStatus {
    InboxStatus {
        state: InboxState::Waiting,
        waiting: 2,
        existing: 1,
        // Even an internal status message naming the inbox folder must never reach the export.
        message: Some(format!("Waiting on {CANARY_HOME}/Inbox")),
        recent: Vec::new(),
    }
}

fn build_fixture_health(
    env: &CanaryEnv,
    context: &RedactionContext,
    exe_path: &Path,
) -> HealthReport {
    let settings = env.store.settings().unwrap();
    let inbox_status = fixture_inbox_status();
    let (db_schema_version, sqlite_integrity_ok, sqlite_integrity_summary) =
        db_health(&env.store, &context.home_variants).unwrap();
    let mut report = HealthReport {
        app_version: env!("CARGO_PKG_VERSION").to_owned(),
        macos_version: "26.0".to_owned(),
        db_schema_version,
        sqlite_integrity_ok,
        sqlite_integrity_summary,
        permissions: HealthPermissions {
            microphone: PermissionState::Granted,
            system_audio: PermissionState::Granted,
            calendars: PermissionState::Denied,
        },
        audio_devices: AudioDeviceHealth {
            default_input: Some(CANARY_DEVICE.to_owned()),
            default_output: Some(format!("{CANARY_ACCOUNT_NAME}'s MacBook Pro Speakers")),
        },
        vault: vault_health(&settings, VaultState::Watching, &context.home_variants),
        inbox: inbox_health(&settings, &inbox_status, &context.home_variants),
        mcp: evaluate_mcp_health(
            Some(exe_path),
            settings.mcp_allow_local_only,
            &context.home_variants,
        ),
        privacy_mode: settings.privacy_mode,
        local_stt_engine: settings.local_stt_engine,
        apple_speech: AppleSpeechStatus {
            availability: AppleSpeechAvailability::Unavailable,
            message: format!("Apple Speech unavailable on {CANARY_HOST} for {CANARY_ACCOUNT_NAME}"),
            installed_locales: 0,
            locale_installed: false,
        },
        installed_models: vec![ModelId::WhisperBase],
        secrets_configured: SecretsStatus {
            deepgram: false,
            anthropic: false,
            openai_compatible: false,
            embeddings: false,
        },
        generated_at: super::now_rfc3339(),
    };
    scrub_health_report(&mut report, context);
    report
}

#[test]
fn diagnostics_bundle_never_leaks_store_identity_or_home_canaries() {
    let env = CanaryEnv::new();
    let meeting_id = insert_canaries(&env.store);
    env.point_settings_at_simulated_home();

    // The fixture really holds every canary in its sensitive store area.
    let detail = env.store.meeting(&meeting_id).unwrap();
    assert_eq!(detail.meeting.title, CANARY_TITLE);
    assert_eq!(detail.raw_notes, CANARY_RAW_NOTE);
    assert_eq!(detail.enhanced_notes.as_deref(), Some(CANARY_ENHANCED_NOTE));
    assert_eq!(detail.segments[0].text, CANARY_TRANSCRIPT);
    assert_eq!(
        detail.speakers[0].speaker_name.as_deref(),
        Some(CANARY_SPEAKER)
    );
    assert_eq!(
        env.store.list_recipe_runs(&meeting_id).unwrap()[0].output,
        CANARY_RECIPE_OUTPUT
    );
    let glossary = env.store.list_glossary().unwrap();
    assert_eq!(glossary[0].term, CANARY_GLOSSARY_TERM);
    assert_eq!(glossary[0].hint.as_deref(), Some(CANARY_GLOSSARY_HINT));
    let webhooks = env.store.list_webhooks().unwrap();
    assert_eq!(webhooks[0].name, CANARY_WEBHOOK_NAME);
    assert_eq!(webhooks[0].url, CANARY_WEBHOOK_URL);
    let commitments = env
        .store
        .list_commitments(&CommitmentFilter::default())
        .unwrap();
    assert_eq!(commitments[0].text, CANARY_COMMITMENT_TEXT);

    let context = canary_context();
    let exe_path =
        Path::new(CANARY_HOME).join("Downloads/AI Notetaker.app/Contents/MacOS/ai-notetaker");
    let report = build_fixture_health(&env, &context, &exe_path);
    assert_eq!(
        report.audio_devices.default_input.as_deref(),
        Some("<user>'s AirPods")
    );
    assert_eq!(
        report.audio_devices.default_output.as_deref(),
        Some("<user>'s MacBook Pro Speakers")
    );
    let counts = redacted_counts(&env.store).unwrap();
    let json = build_redacted_diagnostics_json_with_context(report, counts, &context).unwrap();
    assert!(json.ends_with('\n'));

    let parsed: serde_json::Value = serde_json::from_str(&json).unwrap();
    assert_eq!(parsed["schema_version"], 1);
    let policy = parsed["redaction_policy"].as_str().unwrap();
    for excluded in [
        "Transcripts",
        "notes",
        "titles",
        "speaker names",
        "glossary terms",
        "webhook URLs",
        "API keys",
        "raw home paths",
    ] {
        assert!(
            policy.contains(excluded),
            "policy misses {excluded}: {policy}"
        );
    }
    assert_eq!(parsed["health"]["sqlite_integrity_ok"], true);
    assert_eq!(parsed["health"]["db_schema_version"], 5);
    assert_eq!(parsed["health"]["sqlite_integrity_summary"], "ok");
    assert_eq!(parsed["counts"]["meetings"], 1);
    assert_eq!(parsed["counts"]["spaces"], 1);
    assert_eq!(parsed["counts"]["glossary_terms"], 1);
    assert_eq!(parsed["counts"]["webhooks"], 1);
    assert_eq!(parsed["counts"]["open_commitments"], 1);

    let vault_path = parsed["health"]["vault"]["redacted_path"].as_str().unwrap();
    assert_eq!(vault_path, "~/Vault");
    let inbox_path = parsed["health"]["inbox"]["redacted_path"].as_str().unwrap();
    assert_eq!(inbox_path, "~/Inbox");
    let binary_path = parsed["health"]["mcp"]["redacted_binary_path"]
        .as_str()
        .unwrap();
    assert_eq!(
        binary_path,
        "~/Downloads/AI Notetaker.app/Contents/MacOS/ai-notetaker"
    );
    assert_eq!(
        parsed["health"]["audio_devices"]["default_input"],
        "<user>'s AirPods"
    );
    assert_eq!(
        parsed["health"]["audio_devices"]["default_output"],
        "<user>'s MacBook Pro Speakers"
    );
    assert_eq!(
        parsed["health"]["apple_speech"]["message"],
        "Apple Speech unavailable on <host> for <user>"
    );
    for path in [vault_path, inbox_path, binary_path] {
        assert!(path.starts_with("~/"), "path is not home-relative: {path}");
    }

    assert!(!json.contains("/Users/"), "raw /Users/ path leaked: {json}");
    assert!(!json.to_ascii_lowercase().contains("canaryuser"));
    assert!(!json.contains(CANARY_HOST));
    assert!(!json.contains("Canarys-MacBook-Pro.local"));
    for canary in ALL_CANARIES {
        assert!(
            !json.contains(canary),
            "canary leaked into diagnostics: {canary}"
        );
    }
    // Every required canary plus account identity contains "canary" in some casing; none of
    // the allowed report fields do.
    assert!(
        !json.to_ascii_lowercase().contains("canary"),
        "canary identifier leaked: {json}"
    );
}

#[test]
fn evaluate_mcp_health_flags_applications_downloads_and_translocation() {
    let variants = vec!["/Users/alice".to_owned()];

    let installed = evaluate_mcp_health(
        Some(Path::new(
            "/Applications/AI Notetaker.app/Contents/MacOS/ai-notetaker",
        )),
        false,
        &variants,
    );
    assert!(installed.install_location_ok);
    assert!(!installed.translocated);
    assert_eq!(installed.warning, None);
    assert_eq!(
        installed.redacted_binary_path.as_deref(),
        Some("/Applications/AI Notetaker.app/Contents/MacOS/ai-notetaker")
    );
    assert!(!installed.allow_local_only);

    let downloads = evaluate_mcp_health(
        Some(Path::new(
            "/Users/alice/Downloads/AI Notetaker.app/Contents/MacOS/ai-notetaker",
        )),
        true,
        &variants,
    );
    assert!(!downloads.install_location_ok);
    assert!(!downloads.translocated);
    assert!(downloads.allow_local_only);
    let warning = downloads.warning.as_deref().unwrap();
    assert!(
        warning.contains("Install AI Notetaker in /Applications"),
        "{warning}"
    );
    assert_eq!(
        downloads.redacted_binary_path.as_deref(),
        Some("~/Downloads/AI Notetaker.app/Contents/MacOS/ai-notetaker")
    );

    let translocated_path = Path::new(
        "/private/var/folders/abc/T/AppTranslocation/1234/d/AI Notetaker.app/Contents/MacOS/ai-notetaker",
    );
    let translocated = evaluate_mcp_health(Some(translocated_path), false, &variants);
    assert!(translocated.translocated);
    assert!(!translocated.install_location_ok);
    let warning = translocated.warning.as_deref().unwrap();
    assert!(
        warning.contains("Move AI Notetaker to /Applications first"),
        "{warning}"
    );
    assert_eq!(
        translocated.redacted_binary_path.as_deref(),
        translocated_path.to_str()
    );

    let unknown = evaluate_mcp_health(None, false, &variants);
    assert!(!unknown.install_location_ok);
    assert!(!unknown.translocated);
    assert!(unknown.redacted_binary_path.is_none());
    assert!(unknown.warning.is_some());
}

#[test]
fn device_names_replace_full_first_and_short_account_names() {
    let identity = canary_identity();
    assert_eq!(
        redact_device_name(CANARY_DEVICE, &identity),
        "<user>'s AirPods"
    );
    assert_eq!(
        redact_device_name("Canary's USB Microphone", &identity),
        "<user>'s USB Microphone"
    );
    assert_eq!(
        redact_device_name("canaryuser Headphones", &identity),
        "<user> Headphones"
    );
    assert_eq!(
        redact_device_name("Built-in Output", &identity),
        "Built-in Output"
    );
    assert_eq!(
        redact_device_name("Canyon Speaker", &identity),
        "Canyon Speaker"
    );

    assert_eq!(
        identity.scrub_text("Canary Person on Canarys-MacBook-Pro.local"),
        "<user> on <host>"
    );
    assert_eq!(
        identity.scrub_text("Canarys-MacBook-Pro speaker"),
        "<host> speaker"
    );
}

#[test]
fn redact_home_path_handles_exact_trailing_nested_unrelated_and_similar_prefixes() {
    let variants = vec![
        "/Users/alice/".to_owned(),
        "/Users/alice".to_owned(),
        "/private/Users/alice".to_owned(),
    ];

    assert_eq!(redact_home_path("/Users/alice", &variants), "~");
    assert_eq!(redact_home_path("/Users/alice/", &variants), "~/");
    assert_eq!(
        redact_home_path("/Users/alice/Documents/Vault", &variants),
        "~/Documents/Vault"
    );
    assert_eq!(
        redact_home_path("/private/Users/alice/Library/Caches", &variants),
        "~/Library/Caches"
    );
    assert_eq!(
        redact_home_path("/Applications/AI Notetaker.app", &variants),
        "/Applications/AI Notetaker.app"
    );
    assert_eq!(
        redact_home_path("/Users/alice2/Documents", &variants),
        "/Users/alice2/Documents"
    );
    assert_eq!(
        redact_home_path(
            "Could not open /Users/alice/Documents/Vault: permission denied",
            &variants
        ),
        "Could not open ~/Documents/Vault: permission denied"
    );
    assert_eq!(
        redact_home_path("/Users/canaryuser/Vault", &[CANARY_HOME.to_owned()]),
        "~/Vault"
    );

    let context = canary_context();
    assert_eq!(
        context.scrub_text(
            "Could not open /Users/canaryuser/Vault for Canary Person on Canarys-MacBook-Pro.local"
        ),
        "Could not open ~/Vault for <user> on <host>"
    );
    assert_eq!(context.redact_path("/Users/canaryuser/Inbox"), "~/Inbox");
}

#[test]
fn integrity_check_reports_honest_unknown_never_ok_on_failure() {
    let variants = vec![CANARY_HOME.to_owned()];

    let (ok, summary) = integrity_from_result(Ok("ok".to_owned()), &variants);
    assert!(ok);
    assert_eq!(summary, "ok");

    let (ok, summary) = integrity_from_result(
        Ok("*** in database main ***\nOn tree page 3: corrupt".to_owned()),
        &variants,
    );
    assert!(!ok);
    assert!(!summary.contains("ok"), "{summary}");
    assert!(summary.contains("corrupt"), "{summary}");

    let (ok, summary) = integrity_from_result(
        Err(AppError::Storage(format!(
            "Could not read {CANARY_HOME}/notetaker.sqlite3: locked"
        ))),
        &variants,
    );
    assert!(!ok);
    assert_eq!(
        summary,
        "unknown: Could not read ~/notetaker.sqlite3: locked"
    );
    assert!(!summary.contains("ok"), "{summary}");
}

#[test]
fn collect_home_variants_is_deduplicated_and_longest_first() {
    if std::env::var_os("HOME").is_none() {
        return;
    }
    let variants = collect_home_variants();
    assert!(!variants.is_empty());
    for pair in variants.windows(2) {
        assert!(
            pair[0].len() >= pair[1].len(),
            "variants must be longest first: {pair:?}"
        );
        assert_ne!(pair[0], pair[1]);
    }
}

fn directory_names(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

#[test]
fn diagnostics_export_writes_atomically_and_leaves_no_temp_file() {
    let dir = TempDir::new().unwrap();
    let dest = dir.path().join("ai-notetaker-diagnostics.json");
    let first = "{\"schema_version\":1}\n";
    write_diagnostics_file(&dest, first).unwrap();
    assert_eq!(fs::read_to_string(&dest).unwrap(), first);
    assert_eq!(
        directory_names(dir.path()),
        ["ai-notetaker-diagnostics.json"]
    );

    let second = "{\"schema_version\":2}\n";
    write_diagnostics_file(&dest, second).unwrap();
    assert_eq!(fs::read_to_string(&dest).unwrap(), second);
    assert_eq!(
        directory_names(dir.path()),
        ["ai-notetaker-diagnostics.json"]
    );
}

#[test]
fn diagnostics_export_refuses_a_directory_destination_and_cleans_up() {
    let dir = TempDir::new().unwrap();
    let dest = dir.path().join("diagnostics.json");
    fs::create_dir(&dest).unwrap();

    let err = write_diagnostics_file(&dest, "payload\n").unwrap_err();
    assert!(matches!(err, AppError::Storage(_)), "{err:?}");
    assert!(dest.is_dir());
    assert_eq!(directory_names(dir.path()), ["diagnostics.json"]);
}

#[test]
fn diagnostics_export_replaces_a_symlink_without_touching_its_target() {
    let dir = TempDir::new().unwrap();
    let target = dir.path().join("target.json");
    fs::write(&target, "old target\n").unwrap();
    let dest = dir.path().join("diagnostics.json");
    symlink(&target, &dest).unwrap();

    write_diagnostics_file(&dest, "new diagnostics\n").unwrap();
    assert!(fs::symlink_metadata(&dest).unwrap().is_file());
    assert_eq!(fs::read_to_string(&dest).unwrap(), "new diagnostics\n");
    assert_eq!(fs::read_to_string(&target).unwrap(), "old target\n");
    assert_eq!(
        directory_names(dir.path()),
        ["diagnostics.json", "target.json"]
    );
}
