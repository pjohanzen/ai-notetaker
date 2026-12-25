---
active_lead: Opus 5.5 High
standby_lead: Gemini Neon High
worker_model: "@deepseek-v4.1-flash:opencode"
current_branch: main
last_green_commit: d88fd04
current_cycle: Phase 5 Cycle 1
status: RUNNING
locked_decisions:
  - 'STT Path A: Apple SpeechAnalyzer / SpeechTranscriber (SDK MacOSX27.2, Swift 6.4.2), compiled from src-tauri/swift/SpeechAnalyzerBridge.swift by build.rs, deployment target macOS 14.2, Speech.framework weak-linked; older macOS reports requires_macos26. No third-party Swift packages, no bundled weights.'
  - 'Whisper stays the default local engine (local_stt_engine = whisper); Apple Speech is opt-in in Local-Only mode and never falls back to the cloud.'
  - 'The privacy lock in privacy.rs is unchanged: Local-Only meetings never reach cloud STT, cloud embeddings, webhooks or default --mcp-stdio.'
  - 'Diagnostics export never contains transcripts, notes, recipe output, meeting titles, speaker names, glossary terms, webhook URLs, API keys or raw home paths ($HOME becomes ~).'
  - 'Signing scripts never create or change Keychain items; notarization runs only when its environment variables are set.'
  - 'Footprint ceilings and dependency rules from .agents/orchestration-prompt.md; Phase 1–4 decisions in docs/ARCHITECTURE.md stand.'
in_flight_or_open_defects:
  - '"Phase 5 Cycle 1A" (Apple Speech) on branch t3/phase5-cycle1-nextgen-stt'
  - '"Phase 5 Cycle 1B" (diagnostics) on branch t3/phase5-cycle1-diagnostics-health'
  - '"Phase 5 Cycle 1C" (packaging: icons, scripts/sign-local.sh, scripts/release-macos.sh, tauri.conf.json with dmg, README) on branch t3/phase5-cycle1-packaging-icons, at 3f9c351, with open ticket P5-A3-D1: sign-local.sh used find-identity -v, so an untrusted self-signed certificate looked missing; the fix is in progress.'
  - 'The earlier "C1 Worker A1/A2" were duplicates and are cancelled.'
  - 'No C1-D tickets from the Task 1 QA gate on d88fd04.'
next_exact_action: 'Review and merge Cycle 1A, 1B and 1C (after P5-A3-D1 is fixed), then Cycle 2: Worker B (frontend: Settings → Transcription Apple Speech engine and asset UI, lazy Settings Health tab with the export button; owns src/components/, src/stores/, src/lib/) and Worker C (QA gate). Then Cycle 3: adversarial QA, npx tauri build --bundles app,dmg, footprint and live --mcp-stdio checks.'
handoff_log:
  - date: 2026-12-25
    from: Gemini Neon High
    to: Opus 5.5 High
    reason: 'Antigravity quota reached after the Phase 5 Cycle 0 merge (d88fd04); the Cycle 0 QA gate had not run'
---
