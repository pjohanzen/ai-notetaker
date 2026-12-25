# AI Notetaker Improvement Roadmap

Baseline: **Phase 1–4 shipped at `e28af73`** — `9.96 MiB` `.app` bundle, `104.71 kB` gzip
startup JavaScript, `564` Rust tests and `255` Vitest tests.
Cycle 1 verified at **`1eddddb`** — `104.69 kB` gzip entry, `565` Rust tests (7 ignored),
`256` Vitest tests, zero duplicate-key warnings.
Cycle 2 verified at **`797da12`** — `104.72 kB` gzip entry, `565` Rust tests (7 ignored),
`262` Vitest tests across 31 files, zero duplicate-key/act/focus warnings.
Cycle 3 verified at **`5530e2c`** — `104.72 kB` gzip entry, `569` Rust tests (7 ignored),
`268` Vitest tests across 32 files, zero duplicate-key/act/focus warnings.
Phase 5 final audit verified at **`01bf13d`** — `10.67 MiB` `.app`, `5.61 MiB` `.dmg`,
`104.90 kB` gzip entry, `606` Rust tests (9 ignored), `287` Vitest tests across 33 files,
idle Rust app `25.0 MB` RSS / `30 MB` footprint, `498` crates in `Cargo.lock` (unchanged).
Phase 6 final audit verified at **`bb1aeb0`** — `10.80 MiB` `.app`, `5.66 MiB` `.dmg`,
`105.80 kB` gzip entry (`104,573` bytes `gzip -9`), `653` Rust tests (9 ignored), `319` Vitest
tests across 36 files, idle Rust app `32 MB` footprint, `498` crates in `Cargo.lock`
(unchanged).

Priorities are ordered: **P0** blocks a clean test run, **P1** protects data and core
functionality, **P2** covers compact-viewport and keyboard accessibility polish, and **P3**
completes tests and documentation. Each item names its cycle and owning worker.

## P0 — Stability & Build Health

| Item | Cycle | Owner | Status |
|---|---|---|---|
| [x] Eliminate the React duplicate-key warning (`g2`) in `Settings4.test.tsx` | 1 | Worker B | Done (`1eddddb`, verified Worker C) |

## P1 — Core Functionality & Production Readiness

| Item | Cycle | Owner | Status |
|---|---|---|---|
| [x] Harden `src-tauri/src/quit.rs` cancelled-logout durability (`JUST_FLUSHED` 1s window / `exit(0)` handling) with unit tests | 1 | Worker A | Done (`1eddddb`, verified Worker C) |
| [x] Clean `text/plain` clipboard output in `EnhancedNotes.tsx` so removed citation buttons do not leak raw `[MM:SS]` inconsistently with `text/html` | 1 | Worker B | Done (`1eddddb`, verified Worker C) |
| [x] Audit and harden any remaining `eprintln!` / error-message clarity or edge cases in `export/`, `webhooks/`, and `recipes/` | 3 | Worker A | Done (`5530e2c`, verified Worker C) |
| [x] Preserve `<pre>` code-block whitespace/indentation in `EnhancedNotes` `fragmentToPlainText` (current whitespace-collapse strips indentation) | 2 | Worker B2 | Done (`797da12`, verified Worker C) |

## P2 — UI/UX & Multi-Device / Window-Size Polish

| Item | Cycle | Owner | Status |
|---|---|---|---|
| [x] Pin the `Dialog` header and scroll only the body so the Close button and titles stay accessible on compact `820×700` viewports | 1 | Worker B | Done (`1eddddb`, verified Worker C) |
| [x] Full WAI-ARIA `Home`/`End` keyboard navigation on the `SettingsDialog` tablist | 1 | Worker B | Done (`1eddddb`, verified Worker C) |
| [x] `Home`/`End` keyboard navigation on remaining tablists (`AppShell` main/rail tabs) | 2 | Worker B2 | Done (`797da12`, verified Worker C) |
| [x] `useFocusTrap.ts`: keep `onClose` in a ref so inline closures (e.g. `SpacesDialog` `onClose={() => …}`) do not re-run the trap effect and restore/steal focus on every render; apply across all dialogs | 2 | Worker B1 | Done (`797da12`, verified Worker C) |
| [x] Sticky `Save settings` footer in `SettingsDialog` and sticky action bar in `SpacesDialog` at `820×700` | 2 | Worker B1 | Done (`797da12`, verified Worker C) |

## P3 — Performance, Tests & Documentation

| Item | Cycle | Owner | Status |
|---|---|---|---|
| [x] Ship-ready `README.md` covering Phase 1–4 architecture, the Local-Only privacy model, `--mcp-stdio` integration, dev/test/release commands, macOS permissions, and the iCloud `node_modules` caveat | 1 | Worker A | Done (`1eddddb`, verified Worker C) |
| [x] Unit test for `quit.rs` cancelled-logout edge cases | 1 | Worker A | Done (`1eddddb`, verified Worker C) |
| [x] Additional unit tests for `Dialog` scroll/focus behavior | 3 | Worker B | Done (`5530e2c`, verified Worker C) — `useFocusTrap.test.tsx` (4 tests) landed in `797da12`; `Dialog.test.tsx` (6 tests) in `aec7962` |

## Phase 5 — Apple Speech Path A, Diagnostics & Packaging

SDK audit confirmed macOS 27.2.1 / `MacOSX27.2` / Swift 6.4.2, `SpeechTranscriber.isAvailable`,
45 supported locales and 9 installed English locales. Path A (`SpeechAnalyzer` /
`SpeechTranscriber`) adds zero bundled weights, zero Rust crates and zero npm packages.

### P0 — Stability & Build Health

| Item | Cycle | Owner | Status |
|---|---|---|---|
| [x] Cycle 0: SDK Path A contracts (`LocalSttEngine`, `AppleSpeechStatus`, `HealthReport`), weak-linked Swift bridge build setup, Apple Speech/Diagnostics/commands stubs, IPC types, architecture and roadmap docs | 0 | Worker A | Done |
| [ ] Keep `Speech.framework` weak-linked and verify clean launch on macOS 14.2–25.x fallback (`requires_macos26`) | 1 | Worker A | Weak link verified in the release executable (`LC_LOAD_WEAK_DYLIB`, `01bf13d`); live launch on macOS 14.2–25.x is WAITING ON EXTERNAL PARTY (needs an older Mac) — externally blocked |

### P1 — Core Functionality & Production Readiness

| Item | Cycle | Owner | Status |
|---|---|---|---|
| [x] Implement `SpeechTranscriber` live streaming and batch file transcription, including asset install via `AssetInventory` | 1 | Worker A | Done (`9e61be7`, verified C1 integration) |
| [x] Wire Settings → Transcription local engine choice and Apple Speech status/asset download UI | 2 | Worker B | Done (`036e7cc`, `efaca91`, merged in `5a0e13b`; verified Worker C) |
| [x] Implement `get_health_report` (permissions, audio devices, vault/inbox redacted paths, MCP location, SQLite integrity, STT status) | 2 | Worker A | Done (`9e61be7`, verified C1 integration) |
| [x] Implement `export_redacted_diagnostics` with path/secret redaction policy | 2 | Worker A | Done (`9e61be7`, verified C1 integration) |

### P2 — UI/UX & Multi-Device / Window-Size Polish

| Item | Cycle | Owner | Status |
|---|---|---|---|
| [x] Diagnostics/Health panel in Settings with copy/export redacted report, usable at `820×700` | 2 | Worker B | Done (`036e7cc`, `efaca91`, merged in `5a0e13b`; verified Worker C at 820/1280 light and dark) |
| [x] Apple Speech availability states (`ready`, `asset_required`, `requires_macos26`, `unavailable`) and install action feedback in the UI | 1 | Worker B | Done (`036e7cc`, `efaca91`, merged in `5a0e13b`; verified Worker C) |

### P3 — Performance, Tests & Documentation

| Item | Cycle | Owner | Status |
|---|---|---|---|
| [x] Unit and integration tests for Apple Speech status codes, `RetranscribeEngine::AppleSpeech`, and Diagnostics redaction | 2 | Worker A | Done: Apple Speech and diagnostics canary tests (`9e61be7`); adversarial QA in Cycle 3 (`1ea0fd3`, merged in `07910e7`); P5-C3A-D3 fixed in `01bf13d`; P5-C3A-D4 resolved by the Swift session registry (`01bf13d`) |
| [x] TCC-preserving signing and DMG pipeline: stable signing identity, entitlements preserved, no re-sign after packaging, docs updated | 3 | Worker A | Done: icons, `sign-local.sh`, `release-macos.sh`, DMG target (`9e61be7`); release `.app` and `.dmg` built and verified at `01bf13d`. Real Developer ID signing and notarization WAITING ON EXTERNAL PARTY (requires Apple credentials) |
| [x] Phase 5 QA gate: `cargo fmt --check`, `cargo clippy -D warnings`, Rust/Vitest/typecheck, bundle footprint and launch verification | 3 | Worker C | Done (`01bf13d`, final audit commit): 606 Rust / 287 Vitest, 104.90 kB gzip entry, 10.67 MiB `.app`, 25.0 MB RSS / 30 MB footprint idle, live MCP and dev boot pass |
| [x] Health tab: scroll the `Saved <file>` export confirmation into view so it is not clipped under the pinned footer (ticket P5-C2-D1, P3) | 3 | Worker B | Done (`76a1ba5`, merged in `07910e7`, verified Worker C) |

## Phase 6 — All-Day Utility: Cmd+K, Commitments Hub, Quick Voice Memos & Opt-In Voice Typing

Baseline: **Phase 5 shipped at `809ff41`** — schema v5, `606` Rust tests (9 ignored), `287`
Vitest tests. Phase 6 adds zero Rust crates and zero npm packages, keeps startup JavaScript under
115 kB gzip, and never adds an unsolicited Accessibility prompt.

### P0 — Stability & Build Health

| Item | Cycle | Owner | Status |
|---|---|---|---|
| [x] Cycle 0: Phase 6 contracts (`MeetingKind`, `CaptureMode`, Commitments Hub, Voice Typing, Phase 6 `Settings`/`HealthReport`), migration `0006_phase6_voice_memos.sql`, dictation/hub/voice-memo stubs, IPC types, architecture and roadmap docs | 0 | Worker A | Done (`49c3510`, verified in Cycle 1 integration `c536cc8`) |
| [x] Keep `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test --lib`, `npm run typecheck`, `npx vitest run --maxWorkers=2` and `npm run build` green after every merge | 1–3 | Worker C | Done (`bb1aeb0` final gate: fmt/clippy pass; `653` Rust passed, `0` failed, `9` ignored; typecheck pass; `36` files/`319` Vitest passed; build exit 0) |
| [x] Verify zero new Rust crates and zero new npm packages at each cycle checkpoint | 1–3 | Worker C | Done (`git diff 809ff41..bb1aeb0 -- src-tauri/Cargo.toml src-tauri/Cargo.lock package.json package-lock.json` empty; `498` crates in `Cargo.lock` unchanged) |

### P1 — Core Functionality & Production Readiness

| Item | Cycle | Owner | Status |
|---|---|---|---|
| [x] Cross-meeting Commitments Hub query (`list_commitments_hub`: status/space/owner/query filters, pagination, totals, open/done counts, owners, Local-Only scope) with unit tests | 1 | Worker A1 | Done (`78a89c2`, merged `285be47`; verified in Cycle 1 integration `c536cc8`) |
| [x] Quick Voice Memo mic-only capture (`start_voice_memo`, `CaptureMode::MicOnly`, `meetings.kind = voice_memo`, `voice_memo_space` default, vault and pipeline reuse) with tests | 1 | Worker A2 | Done (`d806d5a`, merged `dcf9b71`; verified in Cycle 1 integration `c536cc8`) |
| [x] Opt-in Local Voice Typing (Accessibility check without prompting, explicit prompt, hotkey registration only when enabled, clipboard save/restore/fallback, local STT reuse, `voice-typing-status` events) with tests | 1 | Worker A3 | Done (`ab7f8a2`, merged `ab82668`; verified in Cycle 1 integration `c536cc8`) |
| [x] Wire Voice Typing apply-runtime-settings lifecycle (hotkey/engine on save, stop on quit, no prompt at startup) | 2 | Worker A3 | Done (`c536cc8`; `registered_hotkey` helper and rollback hardened in `bb1aeb0` — registers only when enabled + key chosen, `RunEvent::Exit` shuts down dictation, no startup probe) |
| [x] Commitments Hub UI and quick status updates wired to `listCommitmentsHub` | 2 | Worker B | Done (`95d553b`, merged `adf66ca`; verified Worker C at `0e3a7e8`) |
| [x] Quick Voice Memo capture UI and Voice Typing opt-in settings/status UI | 2 | Worker B | Done (`a8c2b6e`, merged `0e3a7e8`; verified Worker C at `0e3a7e8`) |
| [x] Lazy `Cmd+K` Command Palette across navigation, search, meetings and actions | 2 | Worker B | Done (`95d553b`, merged `adf66ca`; verified Worker C at `0e3a7e8`) |
| [x] Phase 6 QA gate and final audit | 3 | Worker C | Done (`bb1aeb0`: full gate pass; `.app` `10.80 MiB` < 12 MiB; `.dmg` `5.66 MiB` SHA-256 `c52942b8…403157`; idle Rust `32 MB` footprint within 25–40 MB; live `--mcp-stdio` 17/17 checks; `tauri dev --no-watch` clean boot/exit) |

### P2 — UI/UX & Multi-Device / Window-Size Polish

| Item | Cycle | Owner | Status |
|---|---|---|---|
| [x] Command Palette and Commitments Hub usable at `820×700` with full keyboard navigation and focus trap | 2 | Worker B | Done (verified Worker C at `0e3a7e8` — 820×700 and 1280×800 light/dark, zero console errors/overflow) |
| [x] Voice Typing status and clipboard fallback explained clearly; never an unsolicited Accessibility prompt | 2 | Worker B | Done (`a8c2b6e`, merged `0e3a7e8`; verified Worker C) |
| [x] Health tab shows Voice Typing enabled/accessibility/engine/hotkey/mode without triggering prompts | 2 | Worker B | Done (`a8c2b6e`, merged `0e3a7e8`; verified Worker C) |

### P3 — Performance, Tests & Documentation

| Item | Cycle | Owner | Status |
|---|---|---|---|
| [x] Startup JavaScript entry stays under 115 kB gzip with lazy Cmd+K and Commitments Hub chunks | 1–3 | Worker C | Done (`bb1aeb0`: entry `index-DOKMVfpn.js` `366.73 kB` raw / `105.80 kB` Vite gzip / `104,573` bytes `gzip -9`; lazy `CommandPalette` `7.83 kB` (`3.19 kB` gzip), `CommitmentsHub` `9.40 kB` (`2.93 kB` gzip), `citations` `103.07 kB` (`35.05 kB` gzip); 30 lazy chunks `87.3 kB` `gzip -9`; 0 `DOMPurify`/`marked` library in entry) |
| [x] Unit and integration tests for Commitments Hub filters/counts, voice memo migration/kind round-trip, Voice Typing health/events and shortcut isolation | 1–2 | Workers A1/A2/A3/B | Done (`78a89c2`, `d806d5a`, `ab7f8a2`, `95d553b`, `a8c2b6e`, Cycle 3A `6fed2f2`/merge `bb1aeb0`: Rust `653` passed, `9` ignored, +16 from adversarial QA; Vitest `36` files, `319` tests; covers hub filters/wildcard escaping/tombstones, migration 6/kind round-trip, Voice Typing health/events/shortcut isolation and Space filter backslash rejection) |
| [x] Update README/architecture docs for Phase 6 and record final metrics in roadmap/progress | 3 | Worker C | Done (final audit commit: README Phase 6 summary, ARCHITECTURE Phase 6 decisions + footprint column, STATUS, roadmap, progress, handoff at `bb1aeb0`) |
