---
active_lead: Opus 5.5 High
standby_lead: Gemini Neon High
worker_model: "@deepseek-v4.1-flash:opencode"
current_branch: main
last_green_commit: 9e61be7
current_cycle: Phase 5 Cycle 2
status: RUNNING
locked_decisions:
  - 'STT Path A: Apple SpeechAnalyzer / SpeechTranscriber (SDK MacOSX27.2, Swift 6.4.2), compiled from src-tauri/swift/SpeechAnalyzerBridge.swift by build.rs, deployment target macOS 14.2, Speech.framework weak-linked; older macOS reports requires_macos26. No third-party Swift packages, no bundled weights.'
  - 'Whisper stays the default local engine (local_stt_engine = whisper); Apple Speech is opt-in in Local-Only mode and never falls back to the cloud.'
  - 'The privacy lock in privacy.rs is unchanged: Local-Only meetings never reach cloud STT, cloud embeddings, webhooks or default --mcp-stdio.'
  - 'Diagnostics export never contains transcripts, notes, recipe output, meeting titles, speaker names, glossary terms, webhook URLs, API keys or raw home paths ($HOME becomes ~).'
  - 'Signing scripts never create or change Keychain items; notarization runs only when its environment variables are set.'
  - 'Footprint ceilings and dependency rules from .agents/orchestration-prompt.md; Phase 1–4 decisions in docs/ARCHITECTURE.md stand.'
in_flight_or_open_defects:
  - 'none open; Cycle 2 not yet started'
next_exact_action: 'Cycle 2: Worker B (frontend, owns src/components/, src/stores/, src/lib/ and new tests): Settings → Transcription local-engine choice (Whisper or Apple Speech) with honest Apple Speech states (ready, asset_required with a Download button calling install_apple_speech_asset, requires_macos26, unavailable) and install feedback; a lazy Settings Health tab showing get_health_report as status pills, links to System Settings for denied permissions (existing openPrivacySettings), and an Export Redacted Diagnostics button calling export_redacted_diagnostics; usable at 820×700; entry JS < 115 kB gzip; 0 new npm packages. Worker C: QA gate plus WKWebView light and dark at 820 and 1280 px. Then Cycle 3: adversarial QA, npx tauri build --bundles app,dmg, footprint, RAM, live --mcp-stdio in a throwaway HOME.'
handoff_log:
  - date: 2026-12-25
    from: Gemini Neon High
    to: Opus 5.5 High
    reason: 'Antigravity quota reached after the Phase 5 Cycle 0 merge (d88fd04); the Cycle 0 QA gate had not run'
---
