---
active_lead: Opus 5.5 High
standby_lead: Gemini Neon High
worker_model: "@deepseek-v4.1-flash:opencode"
current_branch: main
last_green_commit: 5a0e13b
current_cycle: Phase 5 Cycle 3
status: RUNNING
locked_decisions:
  - 'STT Path A: Apple SpeechAnalyzer / SpeechTranscriber (SDK MacOSX27.2, Swift 6.4.2), compiled from src-tauri/swift/SpeechAnalyzerBridge.swift by build.rs, deployment target macOS 14.2, Speech.framework weak-linked; older macOS reports requires_macos26. No third-party Swift packages, no bundled weights.'
  - 'Whisper stays the default local engine (local_stt_engine = whisper); Apple Speech is opt-in in Local-Only mode and never falls back to the cloud.'
  - 'The privacy lock in privacy.rs is unchanged: Local-Only meetings never reach cloud STT, cloud embeddings, webhooks or default --mcp-stdio.'
  - 'Diagnostics export never contains transcripts, notes, recipe output, meeting titles, speaker names, glossary terms, webhook URLs, API keys or raw home paths ($HOME becomes ~).'
  - 'Signing scripts never create or change Keychain items; notarization runs only when its environment variables are set.'
  - 'Footprint ceilings and dependency rules from .agents/orchestration-prompt.md; Phase 1–4 decisions in docs/ARCHITECTURE.md stand.'
in_flight_or_open_defects:
  - 'P5-C2-D1 (P3, open, UI polish): src/components/SettingsHealthTab.tsx — after clicking "Export redacted diagnostics", the "Saved <file>" status line is inserted below the fold at 820×700 and 1280×800 (light/dark), showing only its top sliver above the pinned footer until scrolled; export itself succeeds. Evidence: .toolchain.nosync/qa-tools/look/out5/x-health-bottom-export-*.png'
next_exact_action: 'Cycle 3: adversarial QA (redaction canaries, Apple Speech gating, Local-Only privacy lock, scripts); npx tauri build --bundles app,dmg; .app/.dmg size, startup vs lazy JS, idle Rust and WebKit RAM, live --mcp-stdio in a throwaway HOME, tauri dev --no-watch clean boot/exit; then docs/STATUS.md and READY_TO_SHIP.'
handoff_log:
  - date: 2026-12-25
    from: Gemini Neon High
    to: Opus 5.5 High
    reason: 'Antigravity quota reached after the Phase 5 Cycle 0 merge (d88fd04); the Cycle 0 QA gate had not run'
---
