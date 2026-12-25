use std::sync::{Arc, Mutex};

use objc2::rc::Retained;
use objc2_app_kit::{NSPasteboard, NSPasteboardTypeHTML, NSPasteboardTypeString};
use objc2_foundation::NSString;
use tokio::sync::mpsc;

use super::{
    Dictation, HotkeyAction, MAX_DICTATION_DURATION, effective_engine, health_with_trust,
    hold_release_while_starting, hotkey_action, transcribe_burst,
};
use crate::{
    contracts::{
        AppResult, AudioFrame, BoxFuture, LocalSttEngine, PrivacyMode, SegmentDraft, Settings,
        SttBatchRequest, SttEvent, SttHints, SttProvider, SttStreamRequest, Track,
        VoiceTypingHealthStatus, VoiceTypingHotkey, VoiceTypingMode, VoiceTypingState,
    },
    dictation::paste::{restore_pasteboard_if_unchanged, snapshot_pasteboard, write_dictated_text},
};

/// A private pasteboard: the general one is the user's clipboard.
fn private_pasteboard() -> Retained<NSPasteboard> {
    NSPasteboard::pasteboardWithUniqueName()
}

fn read_pasteboard(pasteboard: &NSPasteboard) -> (Option<String>, Option<String>) {
    // SAFETY: both are constant AppKit string globals.
    let (html, plain) = unsafe { (NSPasteboardTypeHTML, NSPasteboardTypeString) };
    (
        pasteboard.stringForType(html).map(|s| s.to_string()),
        pasteboard.stringForType(plain).map(|s| s.to_string()),
    )
}

fn write_original(pasteboard: &NSPasteboard, html: &str, plain: &str) {
    pasteboard.clearContents();
    let html_ns = NSString::from_str(html);
    let plain_ns = NSString::from_str(plain);
    // SAFETY: both are constant AppKit string globals.
    unsafe {
        assert!(pasteboard.setString_forType(&html_ns, NSPasteboardTypeHTML));
        assert!(pasteboard.setString_forType(&plain_ns, NSPasteboardTypeString));
    }
}

#[test]
fn snapshot_write_and_restore_round_trips_string_and_html() {
    let pasteboard = private_pasteboard();
    write_original(&pasteboard, "<p>original <b>html</b></p>", "original plain");
    let snapshot = snapshot_pasteboard(&pasteboard);
    assert_eq!(snapshot.string.as_deref(), Some("original plain"));
    assert_eq!(
        snapshot.html.as_deref(),
        Some("<p>original <b>html</b></p>")
    );

    let change_count = write_dictated_text(&pasteboard, "dictated text").unwrap();
    assert_eq!(
        read_pasteboard(&pasteboard),
        (None, Some("dictated text".to_owned()))
    );

    assert!(restore_pasteboard_if_unchanged(
        &pasteboard,
        change_count,
        &snapshot
    ));
    assert_eq!(
        read_pasteboard(&pasteboard),
        (
            Some("<p>original <b>html</b></p>".to_owned()),
            Some("original plain".to_owned()),
        )
    );
    pasteboard.clearContents();
}

#[test]
fn restore_does_not_clobber_a_copy_made_during_the_paste_window() {
    let pasteboard = private_pasteboard();
    write_original(&pasteboard, "<p>original</p>", "original plain");
    let snapshot = snapshot_pasteboard(&pasteboard);

    let change_count = write_dictated_text(&pasteboard, "dictated text").unwrap();
    // The user copies something else while the synthetic Cmd+V is in flight.
    write_original(&pasteboard, "<p>user copy</p>", "user copy");

    assert!(!restore_pasteboard_if_unchanged(
        &pasteboard,
        change_count,
        &snapshot
    ));
    assert_eq!(
        read_pasteboard(&pasteboard),
        (
            Some("<p>user copy</p>".to_owned()),
            Some("user copy".to_owned())
        )
    );
    pasteboard.clearContents();
}

#[test]
fn restore_of_an_empty_snapshot_leaves_the_pasteboard_cleared() {
    let pasteboard = private_pasteboard();
    pasteboard.clearContents();
    let snapshot = snapshot_pasteboard(&pasteboard);
    assert_eq!(
        (snapshot.string.as_deref(), snapshot.html.as_deref()),
        (None, None)
    );

    let change_count = write_dictated_text(&pasteboard, "dictated text").unwrap();
    assert!(restore_pasteboard_if_unchanged(
        &pasteboard,
        change_count,
        &snapshot
    ));
    assert_eq!(read_pasteboard(&pasteboard), (None, None));
    pasteboard.clearContents();
}

#[test]
fn clipboard_fallback_leaves_dictated_text_on_the_pasteboard() {
    let pasteboard = private_pasteboard();
    write_original(&pasteboard, "<p>old</p>", "old clipboard");

    write_dictated_text(&pasteboard, "dictated fallback text").unwrap();
    assert_eq!(
        read_pasteboard(&pasteboard),
        (None, Some("dictated fallback text".to_owned()))
    );
    pasteboard.clearContents();
}

struct FakeProvider {
    seen: Arc<Mutex<Option<SttStreamRequest>>>,
}

impl SttProvider for FakeProvider {
    fn stream<'a>(
        &'a self,
        request: SttStreamRequest,
        mut frames: mpsc::Receiver<AudioFrame>,
        events: mpsc::Sender<SttEvent>,
    ) -> BoxFuture<'a, AppResult<()>> {
        *self.seen.lock().unwrap() = Some(request);
        Box::pin(async move {
            while frames.recv().await.is_some() {}
            let segment = |text: &str, start_ms: i64, is_final: bool| {
                SttEvent::Segment(SegmentDraft {
                    track: Track::Me,
                    speaker_label: "You".to_owned(),
                    start_ms,
                    end_ms: start_ms + 500,
                    text: text.to_owned(),
                    is_final,
                })
            };
            events
                .send(segment("ignored interim", 500, false))
                .await
                .unwrap();
            events.send(segment(" world ", 2_000, true)).await.unwrap();
            events.send(segment(" hello ", 1_000, true)).await.unwrap();
            events.send(segment("   ", 1_500, true)).await.unwrap();
            Ok(())
        })
    }

    fn transcribe_file<'a>(
        &'a self,
        _request: SttBatchRequest,
    ) -> BoxFuture<'a, AppResult<Vec<SegmentDraft>>> {
        Box::pin(async { Ok(Vec::new()) })
    }
}

#[tokio::test]
async fn transcribe_burst_orders_final_segments_and_forwards_hints() {
    let seen = Arc::new(Mutex::new(None));
    let provider = FakeProvider {
        seen: Arc::clone(&seen),
    };
    let (frames_tx, frames_rx) = mpsc::channel(4);
    frames_tx
        .send(AudioFrame {
            start_ms: 0,
            samples: vec![0; 16],
        })
        .await
        .unwrap();
    drop(frames_tx);

    let hints = SttHints {
        language: Some("en".to_owned()),
        terms: vec!["CanaryTerm".to_owned(), "Second".to_owned()],
    };
    let text = transcribe_burst(Box::new(provider), frames_rx, hints.clone())
        .await
        .unwrap();
    assert_eq!(text, "hello world");

    let request = seen.lock().unwrap().take().unwrap();
    assert_eq!(request.track, Track::Me);
    assert!(!request.diarize);
    assert!(request.api_key.is_none());
    assert_eq!(request.hints, hints);
}

#[test]
fn health_with_trust_never_probes_when_disabled() {
    let settings = Settings {
        voice_typing_enabled: false,
        voice_typing_hotkey: Some(VoiceTypingHotkey::CtrlOptionD),
        voice_typing_mode: VoiceTypingMode::Hold,
        voice_typing_engine: Some(LocalSttEngine::AppleSpeech),
        ..Settings::default()
    };
    let health = health_with_trust(&settings, || {
        panic!("disabled Voice Typing must not call the trust probe")
    });
    assert!(!health.enabled);
    assert!(!health.accessibility_granted);
    assert_eq!(health.status, VoiceTypingHealthStatus::Disabled);
    assert_eq!(health.engine, LocalSttEngine::AppleSpeech);
    assert_eq!(health.hotkey, Some(VoiceTypingHotkey::CtrlOptionD));
    assert_eq!(health.mode, VoiceTypingMode::Hold);
}

#[test]
fn health_with_trust_reports_ready_and_clipboard_fallback() {
    let mut settings = Settings {
        voice_typing_enabled: true,
        ..Settings::default()
    };

    let mut probes = 0;
    let trusted = health_with_trust(&settings, || {
        probes += 1;
        true
    });
    assert_eq!(probes, 1);
    assert!(trusted.enabled);
    assert!(trusted.accessibility_granted);
    assert_eq!(trusted.status, VoiceTypingHealthStatus::Ready);

    let untrusted = health_with_trust(&settings, || false);
    assert!(untrusted.enabled);
    assert!(!untrusted.accessibility_granted);
    assert_eq!(untrusted.status, VoiceTypingHealthStatus::ClipboardFallback);

    settings.voice_typing_engine = Some(LocalSttEngine::Whisper);
    let explicit = health_with_trust(&settings, || true);
    assert_eq!(explicit.engine, LocalSttEngine::Whisper);
}

#[test]
fn effective_engine_only_resolves_to_local_engines_even_in_cloud_fast() {
    let mut settings = Settings {
        privacy_mode: PrivacyMode::CloudFast,
        local_stt_engine: LocalSttEngine::Whisper,
        voice_typing_engine: None,
        ..Settings::default()
    };
    assert_eq!(effective_engine(&settings), LocalSttEngine::Whisper);

    settings.local_stt_engine = LocalSttEngine::AppleSpeech;
    assert_eq!(effective_engine(&settings), LocalSttEngine::AppleSpeech);

    settings.voice_typing_engine = Some(LocalSttEngine::Whisper);
    assert_eq!(effective_engine(&settings), LocalSttEngine::Whisper);

    for mode in [PrivacyMode::CloudFast, PrivacyMode::LocalOnly] {
        for engine in [LocalSttEngine::Whisper, LocalSttEngine::AppleSpeech] {
            let settings = Settings {
                privacy_mode: mode,
                voice_typing_enabled: true,
                local_stt_engine: LocalSttEngine::Whisper,
                voice_typing_engine: Some(engine),
                ..Settings::default()
            };
            assert!(matches!(
                effective_engine(&settings),
                LocalSttEngine::Whisper | LocalSttEngine::AppleSpeech
            ));
        }
    }
}

#[test]
fn hotkey_action_maps_toggle_and_hold_edges() {
    use HotkeyAction::{None as NoAction, Start, Stop};
    use VoiceTypingMode::{Hold, Toggle};
    use VoiceTypingState::{Disabled, Idle, Listening, Transcribing};

    assert_eq!(hotkey_action(Toggle, false, Idle, false), NoAction);
    assert_eq!(hotkey_action(Toggle, true, Idle, false), Start);
    assert_eq!(hotkey_action(Toggle, true, Disabled, false), Start);
    assert_eq!(hotkey_action(Toggle, true, Listening, false), Stop);
    assert_eq!(hotkey_action(Toggle, true, Transcribing, false), NoAction);
    assert_eq!(hotkey_action(Toggle, true, Idle, true), NoAction);

    assert_eq!(hotkey_action(Hold, true, Idle, false), Start);
    assert_eq!(hotkey_action(Hold, true, Disabled, false), Start);
    assert_eq!(hotkey_action(Hold, true, Listening, false), NoAction);
    assert_eq!(hotkey_action(Hold, true, Transcribing, false), NoAction);
    assert_eq!(hotkey_action(Hold, false, Listening, false), Stop);
    assert_eq!(hotkey_action(Hold, false, Idle, false), NoAction);
    assert_eq!(hotkey_action(Hold, false, Transcribing, false), NoAction);
}

#[test]
fn hold_release_while_starting_sets_stop_while_starting() {
    let dictation = Dictation::default();
    {
        let mut inner = dictation.lock();
        inner.state = VoiceTypingState::Idle;
        inner.starting = true;
        assert_eq!(
            hotkey_action(VoiceTypingMode::Hold, false, inner.state, inner.starting),
            HotkeyAction::None
        );
        assert!(hold_release_while_starting(
            VoiceTypingMode::Hold,
            false,
            &mut inner
        ));
        assert!(inner.stop_while_starting);
    }

    // Toggle releases and Hold presses never set the flag.
    for (mode, pressed) in [
        (VoiceTypingMode::Toggle, false),
        (VoiceTypingMode::Toggle, true),
        (VoiceTypingMode::Hold, true),
    ] {
        let dictation = Dictation::default();
        let mut inner = dictation.lock();
        inner.starting = true;
        assert!(!hold_release_while_starting(mode, pressed, &mut inner));
        assert!(!inner.stop_while_starting);
    }

    // A Hold release once listening is already handled by the state machine, not this flag.
    let dictation = Dictation::default();
    let mut inner = dictation.lock();
    inner.state = VoiceTypingState::Listening;
    inner.starting = false;
    assert!(!hold_release_while_starting(
        VoiceTypingMode::Hold,
        false,
        &mut inner
    ));
    assert!(!inner.stop_while_starting);
    assert_eq!(
        hotkey_action(VoiceTypingMode::Hold, false, inner.state, inner.starting),
        HotkeyAction::Stop
    );
}

#[test]
fn burst_cap_is_sixty_seconds() {
    assert_eq!(MAX_DICTATION_DURATION, std::time::Duration::from_secs(60));
}
