---
active_lead: Opus 5.5 High
standby_lead: Gemini Neon High
worker_model: "@deepseek-v4.1-flash:opencode"
current_branch: main
last_green_commit: 01bf13d
current_cycle: Phase 5 complete
status: READY_TO_SHIP
locked_decisions:
  - 'STT Path A: Apple SpeechAnalyzer / SpeechTranscriber (SDK MacOSX27.2, Swift 6.4.2), compiled from src-tauri/swift/SpeechAnalyzerBridge.swift by build.rs, deployment target macOS 14.2, Speech.framework weak-linked; older macOS reports requires_macos26. No third-party Swift packages, no bundled weights.'
  - 'Whisper stays the default local engine (local_stt_engine = whisper); Apple Speech is opt-in in Local-Only mode and never falls back to the cloud.'
  - 'The privacy lock in privacy.rs is unchanged: Local-Only meetings never reach cloud STT, cloud embeddings, webhooks or default --mcp-stdio.'
  - 'Diagnostics export never contains transcripts, notes, recipe output, meeting titles, speaker names, glossary terms, webhook URLs, API keys or raw home paths ($HOME becomes ~).'
  - 'Signing scripts never create or change Keychain items; notarization runs only when its environment variables are set.'
  - 'Footprint ceilings and dependency rules from .agents/orchestration-prompt.md; Phase 1–4 decisions in docs/ARCHITECTURE.md stand.'
in_flight_or_open_defects: 'none open; external: launch on macOS 14.2–25.x, Developer ID signing and notarization'
next_exact_action: 'Ship the ad-hoc build or set APPLE_SIGNING_IDENTITY plus notarization credentials (APPLE_NOTARY_PROFILE, or APPLE_ID + APPLE_TEAM_ID + APPLE_APP_SPECIFIC_PASSWORD) and run ./scripts/release-macos.sh for Developer ID signing/notarization; install and test on an older Mac running macOS 14.2–25.x for the requires_macos26 fallback and live Apple Speech on macOS < 26.'
handoff_log:
  - date: 2026-12-25
    from: Gemini Neon High
    to: Opus 5.5 High
    reason: 'Antigravity quota reached after the Phase 5 Cycle 0 merge (d88fd04); the Cycle 0 QA gate had not run'
---
