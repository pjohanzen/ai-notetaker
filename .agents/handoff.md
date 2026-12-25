---
active_lead: Gemini Neon High
standby_lead: Opus 5.5 High
worker_model: "@deepseek-v4.1-flash:opencode"
current_branch: main
last_green_commit: 0e3a7e8ea9cf015b47b22ba6ae034f45acda7b24
current_cycle: Phase 6 Cycle 2 complete
status: RUNNING
locked_decisions:
  - 'STT Path A: Apple SpeechAnalyzer / SpeechTranscriber (SDK MacOSX27.2, Swift 6.4.2), compiled from src-tauri/swift/SpeechAnalyzerBridge.swift by build.rs, deployment target macOS 14.2, Speech.framework weak-linked; older macOS reports requires_macos26. No third-party Swift packages, no bundled weights.'
  - 'Whisper stays the default local engine (local_stt_engine = whisper); Apple Speech is opt-in in Local-Only mode and never falls back to the cloud.'
  - 'The privacy lock in privacy.rs is unchanged: Local-Only meetings never reach cloud STT, cloud embeddings, webhooks or default --mcp-stdio.'
  - 'Diagnostics export never contains transcripts, notes, recipe output, meeting titles, speaker names, glossary terms, webhook URLs, API keys or raw home paths ($HOME becomes ~).'
  - 'Signing scripts never create or change Keychain items; notarization runs only when its environment variables are set.'
  - 'Footprint ceilings and dependency rules from .agents/orchestration-prompt.md; Phase 1–4 decisions in docs/ARCHITECTURE.md stand.'
  - 'Phase 6: zero unsolicited Accessibility prompts — Accessibility and Voice Typing are strictly opt-in; status checks and the health report never prompt, and Voice Typing registers nothing while off or while voice_typing_hotkey is null.'
  - 'Phase 6: zero new Rust crates and zero new npm packages; Cargo.toml, Cargo.lock, package.json and package-lock.json stay untouched.'
  - 'Phase 6: lazy Cmd+K Command Palette and cross-meeting Commitments Hub; neither adds work to app startup or the 115 kB gzip entry budget.'
  - 'Phase 6: Quick Voice Memos are microphone-only (CaptureMode::MicOnly, meetings.kind = voice_memo), distinct from full meetings while sharing the same vault/SQLite pipeline.'
in_flight_or_open_defects: 'Phase 6 Cycle 2 verified on 0e3a7e8 (637 Rust tests, 319 Vitest across 36 files, 105.80 kB Vite gzip / 104,573 bytes gzip -9 entry; 820×700 & 1280×800 light/dark visual checks zero errors/overflow); external: launch on macOS 14.2–25.x, Developer ID signing and notarization'
next_exact_action: 'Run Phase 6 Cycle 3 final audit: update README/architecture docs for Phase 6, final QA gate, release build and metrics'
handoff_log:
  - date: 2026-12-25
    from: Gemini Neon High
    to: Opus 5.5 High
    reason: 'Antigravity quota reached after the Phase 5 Cycle 0 merge (d88fd04); the Cycle 0 QA gate had not run'
  - date: 2026-12-25
    from: Opus 5.5 High
    to: Gemini Neon High
    reason: 'Phase 6 kickoff on 809ff41'
---
