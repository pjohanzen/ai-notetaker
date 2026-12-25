# AI Notetaker Progress Log

## Cycle 0 — Audit of `e28af73` (Complete)

- **Lead Architect:** Gemini Neon High (High) audit of `e28af73` (Phase 1–4 complete).
- **Verified baseline:**
  - `.app` bundle: `9.96 MiB`
  - Startup JavaScript: `104.71 kB` gzip entry
  - Rust tests: `564`
  - Vitest tests: `255`
- **Outcome:** Baseline confirmed; follow-up findings prioritized in `.agents/roadmap.md`.

## Cycle 1 — Hardening, UI Polish & Documentation (VERIFIED & COMPLETE at `1eddddb`)

| Worker | Scope | Files | Status |
|---|---|---|---|
| Worker A (Backend Hardening & Governance Docs) | Harden `quit.rs` cancelled-logout durability (`JUST_FLUSHED` / `exit(0)`) with unit test; create roadmap/progress docs; ship-ready `README.md` | `.agents/roadmap.md`, `.agents/progress.md`, `README.md`, `src-tauri/src/quit.rs` | Verified (merged in `1eddddb`) |
| Worker B (Frontend Fixes & Compact-Viewport Polish) | Remove `g2` duplicate-key warning; clean `text/plain` clipboard citations; pin `Dialog` header with scrollable body; WAI-ARIA `Home`/`End` navigation on `SettingsDialog` tablist | Frontend-owned files | Verified (merged in `1eddddb`) |
| Worker C (QA / Verification Gate) | Independent re-run of full gate on `1eddddb` | (verification only) | PASS |

### QA Gate Results — `1eddddb` (Cycle 1 Verified)

- `cargo fmt --check`: pass (exit 0).
- `cargo clippy --all-targets -- -D warnings`: pass (exit 0, no warnings).
- `cargo test --lib`: **565 passed; 0 failed; 7 ignored** (exit 0).
- `npm run typecheck`: pass (exit 0, `tsc --noEmit` 0 errors).
- `npx vitest run --maxWorkers=2`: **30 files passed, 256 tests passed, 0 failed**; **0** React duplicate-key warnings in output.
- `npm run build`: entry `dist/assets/index-BCB6yVdF.js` = `362.20 kB` raw / **`104.69 kB` gzip** (below 115 kB gate); entry chunk contains **no** `DOMPurify` and **no** `marked` lexer (`marked`/`lexer`/`DOMPurify` live in the lazy `citations-*.js` chunk; the single `marked` hit in the entry is the aria-live string `"… marked at …"`).
- Security/bloat greps: `src-tauri/Cargo.toml` has zero `features = ["full"]` (only comment line 16) and zero `bundled` SQLite (only comment line 26); no real secrets in `src/` or `src-tauri/src/` (only test fixture strings `sk-ant-test-key` / `sk-ant-test` inside `llm/client.rs` `mod tests`); zero `shadow-`, `gradient`, `uppercase` in `Dialog.tsx`, `SettingsDialog.tsx`, `EnhancedNotes.tsx`.
- Regression audit: `quit.rs` `JUST_FLUSHED = 1s` + `a_cancelled_logout_followed_by_later_exit_flushes_again` test present; `SettingsDialog` uses stable `useCallback` `handleClose` and `Home`/`End`/arrow tab handling; `Dialog` header pinned with scrollable body; `EnhancedNotes` `fragmentToPlainText` strips citations and emits clean `text/plain`.

### Cycle 2 Next Items

- P1: Audit and harden `export/`, `webhooks/`, and `recipes/` error paths and edge cases.
- P2: Make `useFocusTrap.ts` hold `onClose` in a ref so inline closures (e.g. `SpacesDialog` `onClose={() => setSpacesDialogOpen(false)}`) do not re-fire the trap effect and restore/steal focus on every render; migrate remaining dialogs to stable callbacks.
- P2: Preserve `<pre>` code-block whitespace/indentation in `EnhancedNotes` `fragmentToPlainText` (current `replace(/[ \t]+/g, " ").trim()` collapses runs of spaces/tabs and strips indentation).
- P2: Add `Home`/`End` keyboard navigation to `AppShell` main and rail tablists (currently ArrowLeft/ArrowRight only).
- P2: Sticky `Save settings`/`Cancel` footer in `SettingsDialog` and sticky action bar in `SpacesDialog` so actions stay reachable on compact `820×700` viewports with the scrollable `Dialog` body.
- P3: Remaining `Dialog` scroll/focus behavior unit tests.

## Cycle 2 — Focus Trap, Pinned Dialog Footers, Tablist Home/End & `<pre>` Clipboard (VERIFIED & COMPLETE at `797da12`)

| Worker | Scope | Files | Status |
|---|---|---|---|
| Worker B1 (Focus Trap & Pinned Dialog Footers) | Keep `onClose` in a ref so inline callbacks no longer re-run the `useFocusTrap` effect; add a pinned `Dialog` `footer` slot and move `SettingsDialog` / `SpacesDialog` actions into it | `src/hooks/useFocusTrap.ts`, `src/hooks/useFocusTrap.test.tsx`, `src/components/Dialog.tsx`, `src/components/SettingsDialog.tsx`, `src/components/SpacesDialog.tsx` | Verified (merged in `797da12` via `84f619c`) |
| Worker B2 (Tablist Navigation & `<pre>` Clipboard) | Add `Home`/`End` alongside ArrowLeft/ArrowRight on the `AppShell` Note views tablist; preserve `<pre>` indentation/whitespace in `EnhancedNotes` `fragmentToPlainText` | `src/components/AppShell.tsx`, `src/components/AppShell.test.tsx`, `src/components/EnhancedNotes.tsx`, `src/components/EnhancedNotes.test.tsx` | Verified (merged in `797da12` via `0216dec`) |
| Worker C (QA / Verification Gate) | Independent re-run of the full gate on `797da12` | (verification only) | PASS |

### QA Gate Results — `797da12` (Cycle 2 Verified)

- `npm run typecheck`: pass (exit 0, `tsc --noEmit` 0 errors).
- `npx vitest run --maxWorkers=2`: **31 files passed, 262 tests passed, 0 failed** (exit 0, 21.34s); **0** React duplicate-key, act, or focus warnings (only jsdom's benign `Not implemented: HTMLMediaElement's load() method`). An initial run under a host load average of ~100 saw 2 lazy-chunk timeout flakes in `dialogsAndKeyboard.qa4.test.tsx`; the isolated file passed 16/16 and the clean full rerun passed 31/31, 262/262.
- `npm run build`: entry `dist/assets/index-CSdZ9b4w.js` = `362.26 kB` raw / **`104.72 kB` gzip** (Vite report; `gzip -9` = 103,499 bytes), below the 115 kB gate. Entry grep: **0** `DOMPurify`/`purify`/`lexer` hits; the 2 `marked` hits are UI strings only (`marked at`, `Marked line at`). `DOMPurify`/`Lexer`/`marked` remain in lazy `citations-CJ2YOzTT.js` (`103.07 kB` / `35.05 kB` gzip); all other lazy chunks remain split out of the entry.
- `cargo fmt --check`: pass (exit 0).
- `cargo clippy --all-targets -- -D warnings`: pass (exit 0, no warnings).
- `cargo test --lib`: **565 passed; 0 failed; 7 ignored** (572 run, exit 0).
- Security/style greps on `useFocusTrap.ts`, `Dialog.tsx`, `SettingsDialog.tsx`, `SpacesDialog.tsx`, `AppShell.tsx`, `EnhancedNotes.tsx`: zero `shadow-`, `gradient`, `uppercase`, raw hex colors, `@ts-ignore`/`@ts-expect-error`, or `any`. `src-tauri/Cargo.toml`: no `features = ["full"]`, no bundled SQLite (comment lines only). Secrets: only test-fixture strings `sk-ant-test-key` / `sk-ant-test` in `src-tauri/src/llm/client.rs` `mod tests`; none in `src/`.
- Regression audit: `useFocusTrap` deps are `[containerRef, active]`, `onCloseRef.current` updates each render and is called on Escape, `trapStack` push/topmost check/splice cleanup + focus restore intact; `Dialog` footer slot is outside the scrollable body (`shrink-0 border-t`), `SettingsDialog` Save uses `form="settings-form"`, `SpacesDialog` New Space form submits from the footer; `AppShell` Home/End/Arrow keys cycle `TAB_ORDER` and focus `tab-<id>` without pulling lazy chunks into the entry; `EnhancedNotes` `extractPreText` + preserved-line segments keep `<pre>` indentation while `stripProvenanceFromFragment` + `fragmentToPlainText` still strip citation buttons from HTML and plain text.

## Cycle 3 — Export Filename Hardening & `Dialog` Layout/Behavior Tests (VERIFIED & COMPLETE at `5530e2c`)

| Worker | Scope | Files | Status |
|---|---|---|---|
| Worker A (Export Filename Hardening) | Sanitize `source_label` before measuring title room in `export_file_name`; never emit a leading `- ` when the title truncates to empty; add four export-name unit tests | `src-tauri/src/export/commands.rs` | Verified (merged in `5530e2c` via `2b761be`) |
| Worker B (Dialog Unit Tests) | Add `Dialog` semantics, layout (`shrink-0` header/footer, scrollable body, `max-w-md`/`max-w-lg`), close interactions, and inline-`onClose` focus-retention unit tests | `src/components/Dialog.test.tsx` | Verified (merged in `5530e2c` via `aec7962`) |
| Worker C (QA / Verification Gate) | Independent re-run of the full gate on `5530e2c` | (verification only) | PASS |

### QA Gate Results — `5530e2c` (Cycle 3 Verified)

- `cargo fmt --check`: pass (exit 0).
- `cargo clippy --all-targets -- -D warnings`: pass (exit 0, no warnings).
- `cargo test --lib`: **569 passed; 0 failed; 7 ignored** (exit 0, finished in 20.51s).
- `npm run typecheck`: pass (exit 0, `tsc --noEmit` 0 errors).
- `npx vitest run --maxWorkers=2`: **32 files passed, 268 tests passed, 0 failed** (exit 0, 40.91s); **0** React duplicate-key, act, or focus warnings (only jsdom's benign `Not implemented: HTMLMediaElement's load() method`).
- `npm run build`: exit 0; entry `dist/assets/index-CSdZ9b4w.js` = `362.26 kB` raw / **`104.72 kB` gzip** (Vite report; `gzip -9` = 103,499 bytes), below the 115 kB gate. Entry grep: **0** `DOMPurify`/`purify`/`lexer`/`Lexer` hits; the single `marked` hit is the UI string `marked at` / `Marked line at`. `DOMPurify`/`Lexer`/`marked` remain in lazy `citations-CJ2YOzTT.js` (`103.07 kB` / `35.05 kB` gzip).
- Security/bloat greps: `src-tauri/Cargo.toml` has zero active `features = ["full"]` (only comment line 16) and zero `bundled` SQLite (only comment line 26). No hardcoded secrets in `src/` or `src-tauri/src/`: matches are test fixtures only (`sk-ant-test-key`/`sk-ant-test`/`sk-openai-test` in `llm/client.rs` `mod tests`, `sk-super-secret-value-987654` in `llm/client.rs` tests, `s3cret` in `calendar/join.rs` tests, `emb-top-secret-42` in `memory/tests.rs`, and `whsec_test_once_only_value`/`rotated_secret_value` in `src/components/Phase3.test.tsx`); zero private-key/`ghp_`/`AIza`/`xox` patterns.
- Cycle 3 diff audit (`ab14e39..5530e2c`): `src-tauri/src/export/commands.rs` — `export_file_name` now sanitizes the label before computing byte room, guards `room > 0`, returns `"{label_stem}.md"` instead of a leading `- ` when the title truncates to empty, and adds 4 tests (all passing; no `.only`/`.skip`/`.todo`). `src/components/Dialog.test.tsx` — 6 tests covering ARIA labelling/description, layout classes/footer slot, width variants, Close/backdrop/Escape behavior, and focus retention with inline `onClose`; no `.only`/`.skip`/`.todo`. Only `eprintln!` in `export/`, `webhooks/`, `recipes/` is the intentional diagnostic at `export/commands.rs:220`; no production `unwrap()`/`panic!` in those modules (all `unwrap()` hits are inside `mod tests`).

### Remaining Backlog

- None — all P0–P3 items in `.agents/roadmap.md` are complete and verified.

## Phase 5 Cycle 0 QA and lead change

- **Lead change (2026-12-25):** Gemini Neon High → Opus 5.5 High. Reason: "Antigravity quota reached after the Phase 5 Cycle 0 merge (`d88fd04`); the Cycle 0 QA gate had not run". Gemini Neon High remains standby lead; Opus 5.5 High is active lead.
- **Worker model:** `@deepseek-v4.1-flash:opencode` (DeepSeek V4.1 Flash 1214 High), `isolation: worktree`.
- **Partial gate by the previous lead passed:** `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo check --tests`, contracts and privacy tests, `npm run typecheck`, and `Speech.framework` weak-linked. The full gate below is the complete record.
- **Task 1 setup:** `src-tauri/target.nosync` cloned with `cp -Rpc`; the `cp -Rpc` of `node_modules` stalled on iCloud-dataless files, so `node_modules` was installed with `npm ci --prefer-offline --no-audit --no-fund` (109 packages, no manifest/lock changes).

### QA Gate Results — `d88fd04` (Phase 5 Cycle 0 Verified)

- `cargo fmt --check`: pass (exit 0).
- `cargo clippy --all-targets -- -D warnings`: pass (exit 0, no warnings; finished dev profile in 2m 03s).
- `cargo test --lib`: **571 passed; 0 failed; 7 ignored** (exit 0, finished in 24.74s).
- `npm run typecheck`: pass (exit 0, `tsc --noEmit` 0 errors).
- `npx vitest run --maxWorkers=2`: **32 files passed, 268 tests passed, 0 failed** (exit 0, 70.69s); **0** React duplicate-key, act, or focus warnings (only jsdom's benign `Not implemented: HTMLMediaElement's load() method`). An initial run under host load average ~230 saw 1 timeout failure in `src/stores/notesModel.qa.test.ts` ("QA-3: randomized event-order model for typed notes", 30000ms timeout); the isolated file passed 1/1 in 8.29s and the clean full rerun passed 32/32, 268/268.
- `npm run build`: exit 0; entry `dist/assets/index-FokLhH3z.js` = `362.51 kB` raw / **`104.82 kB` gzip** (Vite report; `gzip -9` = 103,594 bytes), below the 115 kB gate. Entry grep: **0** `DOMPurify`, **0** `Lexer`, **0** `purify` hits; the only `marked` hits are UI strings (`marked at`, `Marked line at`). `DOMPurify` (4) and `Lexer` (5) remain in lazy `citations-C0MvoEwr.js` (`103.07 kB` / `35.05 kB` gzip).
- `Speech.framework` weak linking: fresh `cargo test --lib` binary `src-tauri/target.nosync/debug/build/ai-notetaker/3fa2eef1734f9075/out/ai_notetaker_lib-3fa2eef1734f9075` (63,641,664 bytes, built 16:28) shows `cmd LC_LOAD_WEAK_DYLIB` for `/System/Library/Frameworks/Speech.framework/Versions/A/Speech` (14 `LC_LOAD_WEAK_DYLIB` load commands). `otool -L` reports Speech as `(…, weak)`; `libswift*` weak-linked lines: AVFoundation, CoreAudio, CoreFoundation, CoreImage, CoreMIDI, Darwin, IOKit, Metal, ObjectiveC, QuartzCore, UniformTypeIdentifiers, XPC, simd; non-weak: `libswiftCore`, `libswiftDispatch`, `libswift_Concurrency`.
- `grep -n 'features = \["full"\]\|bundled' src-tauri/Cargo.toml`: comment lines only (`16` and `26`); zero active `features = ["full"]` and zero bundled SQLite.
- Defect tickets from Task 1: **none** (`C1-D1`… none). The initial Vitest timeout was a load-induced flake, not a code defect (isolated and full reruns passed).
- **Cycle 0 status: VERIFIED** (`d88fd04`, all checks passed). Lead handoff written to `.agents/handoff.md` with `status: RUNNING`; Cycle 1 workers 1A, 1B and 1C are in flight, with open packaging ticket `P5-A3-D1` (`sign-local.sh` `find-identity -v`) being fixed.

### Phase 5 Cycle 1 Next Items (from lead handoff)

- Review and merge Cycle 1A (Apple Speech), 1B (diagnostics) and 1C (packaging, after `P5-A3-D1` fix).
- Cycle 2: Worker B (frontend: Settings → Transcription Apple Speech engine and asset UI, lazy Settings Health tab with export button) and Worker C (QA gate).
- Cycle 3: adversarial QA, `npx tauri build --bundles app,dmg`, footprint and live `--mcp-stdio` checks; TCC-preserving signing/DMG verification.

## Phase 5 Cycle 1 — Apple Speech, diagnostics, packaging (VERIFIED at `9e61be7`)

| Worker | Scope | Branch / Tip | Model | Status |
|---|---|---|---|---|
| 1A (Apple Speech) | `SpeechTranscriber` live streaming and batch file transcription with asset install via `AssetInventory`; Swift bridge | `t3/phase5-cycle1-nextgen-stt` at `87a47c8` | DeepSeek V4.1 Flash 1214 High via opencode | Verified (merged in `6fadd00`) |
| 1B (Diagnostics) | `get_health_report` and `export_redacted_diagnostics` with path/secret redaction policy and canary tests | `t3/phase5-cycle1-diagnostics-health` at `0272145` | DeepSeek V4.1 Flash 1214 High via opencode | Verified (merged in `9e61be7`) |
| 1C (Packaging) | macOS icons, `scripts/sign-local.sh`, `scripts/release-macos.sh`, DMG target, README docs | `t3/phase5-cycle1-packaging-icons` at `18491bb` | DeepSeek V4.1 Flash 1214 High via opencode | Verified (merged in `958defe`) |
| Worker C (QA and handoff) | Cycle 0 QA gate, orchestration prompt and handoff rules | `t3/phase5-cycle1-qa-sync` at `46d195b` | DeepSeek V4.1 Flash 1214 High via opencode | Verified (merged in `65fbf3c`) |

- **Lead:** Gemini Neon High until its quota ran out, then Opus 5.5 High.
- **Review findings fixed:**
  - `P5-A3-D1`: untrusted self-signed identity looked missing in `sign-local.sh` (used `find-identity -v`); now detected correctly.
  - `P5-A3-D2`: hardened-runtime note corrected/documented.
  - `P5-1A-D1`: install test reserved real system speech assets; now ignored.
  - `P5-1A-D2`: simpler blocking status.
- **Cancelled duplicates:** two duplicate Cycle 1 workers were cancelled.

### QA Gate Results — `9e61be7` (Phase 5 Cycle 1 Verified)

- `cargo fmt --check`: pass (exit 0).
- `cargo clippy --all-targets -- -D warnings`: pass (exit 0, no warnings; finished dev profile in 3m 49s).
- `cargo test --lib`: **585 passed; 0 failed; 9 ignored** (exit 0, finished in 22.39s).
- `npm run typecheck`: pass (exit 0, `tsc --noEmit` 0 errors).
- `npx vitest run --maxWorkers=2`: **32 files passed, 268 tests passed, 0 failed** (exit 0, 97.39s); **0** React duplicate-key, act, or focus warnings (only jsdom's benign `Not implemented: HTMLMediaElement's load() method`). Environment note: the first two runs failed to start workers because most `node_modules` files in this iCloud Documents checkout were `dataless` (truncated reads); `npm ci --prefer-offline --no-audit --no-fund` restored them (109 packages, no manifest/lock change) and the clean full run passed.
- `npm run build`: exit 0; entry `dist/assets/index-FokLhH3z.js` = `362.51 kB` raw / **`104.82 kB` gzip** (Vite report; `gzip -9` = 103,594 bytes), below the 115 kB gate. Entry grep: **0** `DOMPurify`, **0** `Lexer` hits.
- Packaging scripts: `bash -n scripts/sign-local.sh scripts/release-macos.sh` exit 0; `./scripts/release-macos.sh --dry-run` exit 0 with no build; `SIGNING_IDENTITY="NoSuchCert123" ./scripts/sign-local.sh --check` exit 2 (identity not found, Keychain untouched).
- `Speech.framework` weak linking: fresh `cargo build` binary `src-tauri/target.nosync/debug/ai-notetaker` (87,652,736 bytes) shows `cmd LC_LOAD_WEAK_DYLIB` for `/System/Library/Frameworks/Speech.framework/Versions/A/Speech`.
- `grep -n 'features = \["full"\]\|bundled' src-tauri/Cargo.toml`: comment lines only (`16` and `26`); zero active `features = ["full"]` and zero bundled SQLite. `git diff --stat d88fd04..HEAD -- package.json package-lock.json src-tauri/Cargo.toml src-tauri/Cargo.lock`: empty — no new npm packages and no new crates.

## Phase 5 Cycle 2 — Apple Speech settings, Health tab, diagnostics export UI (VERIFIED at `5a0e13b`)

| Worker | Scope | Branch / Commits | Model | Status |
|---|---|---|---|---|
| Worker B (Frontend) | Settings → Transcription local-engine choice (Whisper / Apple Speech) with honest Apple Speech states and asset download, retranscribe Apple Speech option, lazy Settings Health tab with status pills, Open System Settings for denied permissions, Export redacted diagnostics button | `t3/phase5-cycle2-worker-b-frontend-apple-speech-health` at `efaca91` (`036e7cc`, `efaca91`); lead review fixes P5-C2B-D1..D3 (plain health status labels, model names, local generated time) landed in `efaca91` | DeepSeek V4.1 Flash 1214 High via opencode | Verified (merged in `5a0e13b`) |
| Worker C (QA / Verification Gate) | Independent merge, full gate on `5a0e13b`, WKWebView visual check (light/dark, 820/1280), checkpoint | (verification only; QA mock/steps in `.toolchain.nosync/qa-tools/look/mock5.js`, `steps5.json`, `out5/`) | DeepSeek V4.1 Flash 1214 High via opencode | PASS (one P3 ticket) |

### QA Gate Results — `5a0e13b` (Phase 5 Cycle 2 Verified)

- Merge: `git merge --no-ff t3/phase5-cycle2-worker-b-frontend-apple-speech-health -m "Merge Phase 5 C2 Worker B: Apple Speech settings, Health tab, diagnostics export UI"` → `5a0e13b826c38cfd16187d97b513c1d73b9df849`, clean (no conflicts). Main was at `c17c8ea`, worker branch at `efaca91`.
- `git diff --stat c17c8ea..5a0e13b -- package.json package-lock.json src-tauri/Cargo.toml src-tauri/Cargo.lock`: empty (0 new npm packages, 0 new crates).
- `git diff --stat c17c8ea..5a0e13b`: exactly the 10 frontend files from Worker B (`Phase5WorkerB.test.tsx`, `RetranscribeDialog.tsx`, `Settings4.test.tsx`, `SettingsDialog.tsx`, `SettingsHealthTab.tsx`, `SettingsTranscriptionTab.tsx`, `lazy.tsx`, `testSupport.ts`, `lib/appleSpeech.ts`, `stores/appStore.ts`; 1374 insertions, 21 deletions).
- `cargo fmt --check`: pass (exit 0).
- `cargo clippy --all-targets -- -D warnings`: pass (exit 0, 0 warning lines; finished dev profile in 5.59s).
- `cargo test --lib`: **585 passed; 0 failed; 9 ignored** (exit 0, finished in 27.19s).
- `npm run typecheck`: pass (exit 0, `tsc --noEmit` 0 errors).
- `npx vitest run --maxWorkers=2`: **33 files passed, 286 tests passed, 0 failed** (exit 0, 58.76s then 51.34s on a logged rerun); **0** React duplicate-key, act, focus or other warnings (only jsdom's benign `Not implemented: HTMLMediaElement's load() method`). No timeout this cycle.
- `npm run build`: exit 0; entry `dist/assets/index-BqkqMM4b.js` = `362.74 kB` raw / **`104.89 kB` gzip** (Vite report; raw 362,741 bytes, gzip level 9 103,632 bytes), below the 115 kB gate. `dist/assets/SettingsHealthTab-BOn1dsML.js` = `9.44 kB` / `2.73 kB` gzip is its own lazy chunk: `SettingsHealthTab` appears in the entry only in the `__vite__mapDeps` list and the `lazy(() => import(\`./SettingsHealthTab-BOn1dsML.js\`)…)` expression (no static import); the `get_health_report` / `export_redacted_diagnostics` strings in the entry are only the shared IPC invoke wrapper (`getHealthReport:()=>E(\`get_health_report\`)`, `exportRedactedDiagnostics:()=>E(\`export_redacted_diagnostics\`)`), not the Health UI.
- WKWebView visual check (`./look ../../../dist mock5.js steps5.json out5`, `.toolchain.nosync/qa-tools/look/out5/`): mock5.js copies mock4.js and adds `apple_speech_status` (`asset_required` for English until downloaded, then `ready` with 2 installed locales), `install_apple_speech_asset` (returns `ready`), `get_health_report` (full realistic report: microphone/system audio granted, **calendars denied**, vault watching, inbox waiting 2/3, MCP ok, schema 5, `local_only` + Apple Speech ready, installed models Whisper Base/Small/Voice embeddings, Deepgram/Anthropic set), `export_redacted_diagnostics` (records the call, returns `ai-notetaker-diagnostics-2026-12-25.json`). Runs returned `"e":[]` (no JS errors) and no `overflow()` hits (nothing past the window, no `overflow-x` spills, no wrapped buttons) for every shot; **no** DEFECT lines from the footer/Export/scroll checks.
  - 8 required screenshots: `v-transcription-820.png`, `v-transcription-1280.png`, `v-transcription-820-dark.png`, `v-transcription-1280-dark.png`, `v-health-820.png`, `v-health-1280.png`, `v-health-820-dark.png`, `v-health-1280-dark.png`.
  - Extra evidence: `x-transcription-ready-820.png` / `-dark.png` (after Download, Apple Speech box shows "Ready" and the Download button disappears), `x-health-bottom-export-820.png` / `-dark.png` / `-1280.png` / `-1280-dark.png` (dialog body scrolled from the top, scrollTop 1345 before the export with max 1345, then 1345/1368 after the Saved status line added 23 px at 820; 1260/1283 at 1280; clicking Export fires `export_redacted_diagnostics` once and shows the Saved status; Save settings footer stays visible with bottom at 637 (<700) and 729 (<800)).
  - What I saw: light and dark both readable (titles, body, muted helper text and control borders distinct); status pills `OK` (granted) and `Needs attention` (calendar denied) legible in both themes; 820×700 has no horizontal overflow or clipped headings/tabs (General…Health tab row fits once); Transcription's Local engine block shows Whisper/Apple Speech radios, the `asset_required` message "The Apple Speech model for this language needs to be downloaded." and a `Download` button, followed by Local Whisper models; Health top shows Refresh, Permissions (Microphone Allowed OK, System audio Allowed OK, Calendar Denied Needs attention with `Open System Settings`), Audio devices and start of Storage, with content clipped only at the scroll boundary above the pinned Cancel/Save settings footer; Health bottom shows Installed models, API keys, App and macOS (Generated 5:15 PM local) and Diagnostics with the Export button.
  - Environment note: the first shot of a fresh `look` process raced cold app start twice (first full run: `FAILED ReferenceError: Can't find variable: tap`; single-shot rerun: `FAILED Error: not found: Settings`); adding a short `_warmup` first shot in the same process fixed it and all 14 real shots passed. Not a product defect.
- Ticket **P5-C2-D1 (P3, minor UI polish)**: `src/components/SettingsHealthTab.tsx` Diagnostics fieldset. After clicking `Export redacted diagnostics`, the `Saved ai-notetaker-diagnostics-2026-12-25.json` status line renders below the button and is inserted at the current scroll position, so at 820×700 and 1280×800 (light and dark) only its top sliver is visible at the bottom edge of the scroll body above the pinned footer until the user scrolls. The export call itself succeeds (`exports=1`, `savedStatus=["Saved ai-notetaker-diagnostics-2026-12-25.json"]`) and the button/click path is reachable; fix is to scroll the confirmation into view (e.g. `scrollIntoView`/bottom padding). Evidence: `out5/x-health-bottom-export-*.png`.
- Defect tickets P0/P1: **none**. Checkpoint proceeds.

## Phase 5 Cycle 3 part 1 — Diagnostics redaction hardening and P5-C2-D1 (VERIFIED at `07910e7`)

| Worker | Scope | Branch / Commits | Model | Status |
|---|---|---|---|---|
| Worker A (Diagnostics redaction hardening & adversarial tests) | Harden diagnostics redaction and add Phase 5 adversarial tests across diagnostics, privacy and Apple Speech gating | `t3/phase5-cycle3-backend-qa` at `1ea0fd3` (merged in `2622be4`) | DeepSeek V4.1 Flash 1214 High via opencode | P5-C3A-D1 (P0) fixed; P5-C3A-D2 (P1) fixed; P5-C3A-D3 (P2) being fixed by Worker A2; P5-C3A-D4 (P3) noted |
| Worker B (Diagnostics scroll fix P5-C2-D1) | Scroll the diagnostics `Saved <file>` line into view after export in `SettingsHealthTab` | `t3/fix-diagnostics-status-scroll-into-view` at `76a1ba5` (merged in `07910e7`) | DeepSeek V4.1 Flash 1214 High via opencode | P5-C2-D1 fixed (`76a1ba5`, verified Worker C) |

- Merge: `main` verified at `589632c` (clean except untracked prompt), then `--no-ff` merges of `1ea0fd3` (message "Merge Phase 5 C3 Worker A: diagnostics redaction hardening and adversarial tests", `2622be4`) and `76a1ba5` (message "Merge Phase 5 C3: scroll the diagnostics Saved line into view (P5-C2-D1)", `07910e7`); no conflicts. `git diff 589632c HEAD -- .agents` after the first merge was empty (main's `.agents/*.md` preserved).
- `git diff --stat 589632c..HEAD -- package.json package-lock.json src-tauri/Cargo.toml src-tauri/Cargo.lock`: empty (0 new npm packages, 0 new crates).
- `git diff --stat 589632c..HEAD`: exactly the 7 files — 5 Rust files from Worker A (`src-tauri/src/diagnostics/mod.rs`, `redact.rs`, `tests.rs`, `src-tauri/src/privacy.rs`, `src-tauri/src/stt/apple_speech.rs`) and 2 frontend files from the fix (`src/components/Phase5WorkerB.test.tsx`, `src/components/SettingsHealthTab.tsx`); 925 insertions, 36 deletions.
- Context: P5-C3A-D1 is P0 fixed; P5-C3A-D2 is P1 fixed; P5-C3A-D3 (P2, Apple Speech batch reads whole recording) is being fixed by Worker A2; P5-C3A-D4 (P3, Swift `stream_cancel` is not idempotent, no reachable caller) noted.

### QA Gate Results — `07910e7` (Phase 5 Cycle 3 part 1 Verified)

- `cargo fmt --check`: pass (exit 0).
- `cargo clippy --all-targets -- -D warnings`: pass (exit 0, no warnings; finished dev profile in 19.20s).
- `cargo test --lib`: **603 passed; 0 failed; 9 ignored** (exit 0, finished in 20.81s).
- `npm run typecheck`: pass (exit 0, `tsc --noEmit` 0 errors).
- `npx vitest run --maxWorkers=2`: **33 files passed, 287 tests passed, 0 failed** (exit 0, 33.55s); **0** React duplicate-key, act, or focus warnings (only jsdom's benign `Not implemented: HTMLMediaElement's load() method`). No timeouts.
- `npm run build`: exit 0; entry `dist/assets/index-CNHNHnJc.js` = `362.74 kB` raw / **`104.90 kB` gzip** (Vite report), below the 115 kB gate. `citations-Dvcf9XgE.js` (`103.07 kB` / `35.05 kB` gzip), `SettingsHealthTab-CkvI2zaS.js` (`9.74 kB` / `2.83 kB` gzip) and all other tabs remain lazy chunks.
- Environment: iCloud-dataless checkout files fetched with `brctl download`; `node_modules` restored with `npm ci --prefer-offline --no-audit --no-fund` (109 packages, no manifest/lock changes); Rust builds with `CARGO_BUILD_JOBS=2`.

## Phase 5 Cycle 3 final audit (READY_TO_SHIP at G `01bf13d`)

| Worker | Scope | Branch / Commits | Model | Status |
|---|---|---|---|---|
| Worker A2 (P5-C3A-D3) | Bound Apple Speech batch reads to 30 s windows; bound Swift input buffering and move pushes off tokio workers; Swift session registry closes P5-C3A-D4 | `t3/p5-c3a-d3-apple-speech-windowing` at `0d9cadb` (`a53e7cc`, `0d9cadb`); merged `01bf13d` | DeepSeek V4.1 Flash 1214 High via opencode | Verified (final audit) |
| Worker C (final release audit) | Merge, full gate, release build, footprint, idle RAM, model helper, live `--mcp-stdio`, `tauri dev` boot/exit, docs | (verification only; scratch scripts `.toolchain.nosync/qa-tools/phase5c3/`) | DeepSeek V4.1 Flash 1214 High via opencode | PASS (no open tickets) |

### Merge

- `main` verified at `d74fea7` with only `?? universal_multi_agent_orchestration_prompt.md`; feature branch verified at `0d9cadb`.
- `git merge --no-ff t3/p5-c3a-d3-apple-speech-windowing -m "Merge Phase 5 C3: bounded Apple Speech batch windows and Swift input backpressure (P5-C3A-D3)"` → **`01bf13d939eb7da9284b81a6b42c4bb6ed5cd1cd`** (clean, no conflicts).
- `git diff d74fea7 HEAD --stat`: only `src-tauri/src/stt/apple_speech.rs` and `src-tauri/swift/SpeechAnalyzerBridge.swift` (704 insertions, 116 deletions); `git diff d74fea7 HEAD --stat -- .agents`: empty.

### QA gate on `01bf13d` (G)

- Environment: tracked iCloud-dataless files fetched via `brctl download` and reads; `npm ci --prefer-offline --no-audit --no-fund` → 109 packages, no manifest/lock change; `CARGO_BUILD_JOBS=2`.
- `cargo fmt --check`: exit 0.
- `cargo clippy --all-targets -- -D warnings`: exit 0, 0 warning/error lines (finished dev profile in 1m 32s).
- `cargo test --lib`: **606 passed; 0 failed; 9 ignored** (exit 0, finished in 19.18s).
- `npm run typecheck`: exit 0, 0 errors.
- `npx vitest run --maxWorkers=2`: **33 files passed, 287 tests passed, 0 failed** (exit 0); 0 duplicate-key/act/focus warnings; only the benign jsdom `Not implemented: HTMLMediaElement's load() method` line.
- `npm run build`: exit 0; entry `dist/assets/index-CNHNHnJc.js` = `362.74 kB` raw (`362,741` bytes) / Vite `104.90 kB` gzip (`gzip -9` = `103,659` bytes), below 115 kB. Entry grep: 0 `DOMPurify`, 0 `Lexer`, 0 `purify`, 1 `marked` (UI string). Lazy JS: 27 chunks, 241,453 bytes raw, 80,156 bytes gzip-9 (80.16 kB); largest `citations-Dvcf9XgE.js` 103.07 kB / 35.05 kB gzip.
- `bash -n scripts/sign-local.sh scripts/release-macos.sh`: exit 0.
- `./scripts/release-macos.sh --dry-run`: exit 0; pre-flight ok; signing `-`; notarization disabled; no build/sign/notarize performed.
- `git diff --stat e28af73..HEAD -- package.json package-lock.json`: empty; `... -- src-tauri/Cargo.toml src-tauri/Cargo.lock`: empty (0 new npm packages, 0 new crates since Phase 4).
- `grep -n 'features = \["full"\]\|bundled' src-tauri/Cargo.toml`: comment lines only (`16`, `26`); zero active `features = ["full"]`, zero bundled SQLite.

### Release build and footprint

- Disk before build: `df -h .` → 11 GiB free (228 GiB, 191 GiB used, 95%), above the 6 GiB floor. No `APPLE_*` env vars set; `tauri.conf.json` `signingIdentity` `-`.
- `npx tauri build --bundles app,dmg`: exit 0; release finished in 4m 16s; ad-hoc signing with `-`; notarization skipped (no credentials).
- `.app` size: `du -sk` = **10,932 KiB (10.67 MiB)**, under 12 MiB. `.dmg` = **5,880,822 bytes (5.61 MiB)**. Executable = **10,680,032 bytes (10.19 MiB)**.
- SHA-256: `.dmg` `caa7f0baa34f884600b2872855cc7b7c204e5b35676cd174004bbb536eaf7f0e`; executable `e0dad3b649011781c0de481237ed2b5b8a1abd9421fc787bead0bdd8f6e52f65`.
- `otool -l` on release executable: `cmd LC_LOAD_WEAK_DYLIB` for `/System/Library/Frameworks/Speech.framework/Versions/A/Speech`; `otool -L` marks Speech `(…, weak)`. Non-system dylibs: **none** (all `/usr/lib/` or `/System/`).
- `codesign -dv --verbose=2`: `Signature=adhoc`, `flags=0x10002(adhoc,runtime)`, `Identifier=com.ainotetaker.desktop`, `TeamIdentifier=not set`. `codesign --verify --deep --strict --verbose=2`: valid on disk, satisfies its Designated Requirement (exit 0).
- Crate count: `Cargo.lock` `^name =` = **498** (Phase 4 method, unchanged from Phase 4); `cargo tree -e normal --prefix none | sort -u | wc -l` = **398** (current-target normal tree).
- Bundled weights check (`find .app -iname '*.bin' -o '*.gguf' -o '*.onnx' -o '*.mlmodel*' -o '*.mlpackage' -o '*.mlmodelc' -o '*.safetensors'`): none; app contains only executable, `Info.plist`, `icon.icns`, `CodeResources`.

### Runtime checks (throwaway HOME each run)

- Idle RAM (`.toolchain.nosync/qa-tools/phase5c3/ram.sh`, release executable, fresh `mktemp -d` HOME, 20 s): Rust app **25.0 MB RSS / Footprint 30 MB** (20 threads, 0.1% CPU) — target 25–40 MB met. WebKit spawned since launch: WebContent 7.2 MB RSS / 51 MB footprint; Networking ×2 2.5 MB RSS each (6.7 MB and 6.4 MB footprint); GPU 6.5 MB RSS / 16 MB footprint. App quit via `osascript` terminate → wait exit 0; no leftover app or WebKit process; real data folder unchanged.
- Model helper: spawned release executable `--model-helper whisper` with throwaway HOME; wrote `NTHELP1\n`; idle before model load 10,896 KB RSS / footprint 2,064 KB; test request naming a missing model returned status `1` `Could not load the transcription model: Failed to create a new whisper context.`; stdin close → exit 0; `pgrep` none, `ps` lookup gone → **0 MB retained**. In-use loaded-model footprint: NOT MEASURED (would require downloading a model into the throwaway HOME).
- Live `--mcp-stdio` (`.toolchain.nosync/qa-tools/phase5c3/smoke.py` copy, throwaway HOME seeded with migrations + one normal and one `local_only=1` meeting): **all 17 checks passed**; initialize 2025-11-25 and name `ai-notetaker`; five read-only tools; `search_meetings` hides Local-Only by default (`m-visible` only); `get_meeting` refuses `m-private`; visible transcript has `[12:34]` and no audio/vault paths; commitments hide Local-Only; speakers carry no embedding; brief answers without EventKit; unknown write tool refused; after opt-in setting Local-Only appears without restart; exit 0 on stdin close (session 1 took 153 ms, stderr empty); second lifecycle `server/discover` + `tools/list` 2026-07-28 passed and exit 0.
- `tauri dev --no-watch` (`.toolchain.nosync/qa-tools/phase5c3/devboot.sh`, fresh throwaway HOME): first run hit the script's 400 s wait while the debug build compiled (`cargo build --no-default-features` later measured 7m 22s; environment slowness, not app failure). After warming the dev binary, rerun booted in 5 s (pid 76329, debug RSS 42,016 KB), throwaway DB schema 5, dev log showed `Finished`/`Running` with no Rust panic or error lines, terminated cleanly, no leftover `ai-notetaker`/`tauri dev` processes, no port 1420 listener, real data folder unchanged.
- Optional earlier `live4.py` copy: not a product failure — it seeds a version-4 DB and queries MCP immediately; while the app migrated it to v5, MCP correctly replied `The meetings database belongs to a different version of AI Notetaker. Open the app once so it can update, then try again.` (harness race). A direct check of the release app on a v4-seeded throwaway HOME migrated to schema 5 and exited 0 on the quit event.

### Tickets and status

- Open tickets: **none**. P5-C3A-D1 (P0) and P5-C3A-D2 (P1) fixed in `07910e7`; P5-C3A-D3 (P2) fixed in `01bf13d`; P5-C3A-D4 (P3) resolved by the Swift session registry in `01bf13d`; P5-C2-D1 fixed in `07910e7`.
- No P0/P1 open; every Step 2 gate passed; `.app` 10.67 MiB < 12 MiB; entry JS 104.90 kB gzip < 115 kB; idle Rust 25.0 MB RSS / 30 MB footprint within 25–40 MB; live MCP and dev boot passed. `status: READY_TO_SHIP`. Externally blocked only: live launch on macOS 14.2–25.x, real Developer ID signing + notarization, live Apple Speech on macOS < 26.

## Phase 6 Cycle 0 — Contracts, Migration 0006 & Stubs (Implemented on `t3/phase6-cycle0-contracts`)

- **Lead transition:** Opus 5.5 High → Gemini Neon High on `809ff41`.
- **Delivered:** `MeetingKind`/`CaptureMode` contracts, `0006_phase6_voice_memos.sql` + schema v6 settings KV keys, Commitments Hub / Voice Typing / Voice Memo stubs and command registration, IPC contract mirror, `.agents/handoff.md`, `.agents/roadmap.md`, `docs/ARCHITECTURE.md`.
- **Verification:** `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test --lib` (608 passed, 9 ignored), `npm run typecheck`, `npx vitest run --maxWorkers=2` (287 passed).
- **Next:** Phase 6 Cycle 1 backend workers A1 (Commitments Hub), A2 (Quick Voice Memos), A3 (Voice Typing) plus frontend Worker B.

## Phase 6 Cycle 1 — Backend Integration & Universal QA Gate (VERIFIED at `c536cc8`)

- **Merged on `main` (`49c3510`, Cycle 0):** `--no-ff` merges of `78a89c2` (Worker A1: Commitments Hub query, merge `285be47`), `d806d5a` (Worker A2: Quick Voice Memo mic-only capture & tray, merge `dcf9b71`), and `ab7f8a2` (Worker A3: Opt-in Local Voice Typing & Diagnostics, merge `ab82668`); all clean, no conflicts.
- **Integration wiring (`c536cc8b8ca4c6d96b4a91119913e9f639693ab9`):**
  - `lib.rs` setup wires `audio::start_mic_stream` through `Dictation::set_mic_starter` via `dictation::MicStreamBurst`; `RunEvent::Exit` calls `dictation.shutdown()`. Removed the stale `#[allow]` attributes.
  - `dictation/mod.rs`: Hold-mode quick release sets `stop_while_starting` while `starting == true`, and `start_reserved` fires `stop_tx.send(())` immediately on reaching `Listening`; `DeliveryOutcome::ClipboardFallback` reports `pasted: Some(false)`; state transitions refresh the tray.
  - `tray/hotkey.rs`: `VoiceTypingHotkey` presets use `Code::KeyD` via `voice_typing_modifiers/hotkey/symbols/register_error`, with unit tests proving `KeyD != KeyR`, unique ids, and zero media keys.
  - `tray/mod.rs`: `Hotkeys.voice_typing` + `Tray.voice_typing_hotkey_id`; `set_voice_typing_hotkey` registers only when enabled and unregisters cleanly; `on_hotkey` dispatches both Pressed and Released for Voice Typing to `dictation::handle_hotkey` (recording hotkey keeps its 500 ms debounce); tray title shows `Listening…` / `Transcribing…` while not recording.
  - `commands.rs` `save_settings`: registers/unregisters the Voice Typing hotkey before saving and rolls back both shortcuts on failure.
  - `mcp/tools.rs` untouched: `list_commitments` `local_only = 1` filtering intact; all 21 MCP tests pass.
- **QA gate on `c536cc8`:**
  - `cargo fmt --check`: pass.
  - `cargo clippy --all-targets -- -D warnings`: pass (0 warnings).
  - `cargo test --lib`: **637 passed; 0 failed; 9 ignored**.
  - `npm run typecheck`: pass (0 errors).
  - `npx vitest run --maxWorkers=2`: **33 files passed, 287 tests passed, 0 failed**; 0 React duplicate-key/act/focus warnings (only the benign jsdom `HTMLMediaElement` load note).
  - `npm run build`: pass; entry `dist/assets/index-BPfRqd0s.js` = `363.07 kB` raw / **`104.99 kB` gzip** (Vite; `gzip -9` = 103,748 bytes), below the 115 kB entry budget. Entry chunk has 0 `DOMPurify`/`purify`/`Lexer` hits; the single `marked` hit is the UI announcement string `"${t} marked at ..."` (no `marked` library code).
  - Dependency invariants: `git diff 49c3510 -- src-tauri/Cargo.toml src-tauri/Cargo.lock package.json package-lock.json` empty (zero new crates, zero new npm packages).
- **Next:** Cycle 2 frontend workers B1 & B2; review and merge, then run Cycle 2 QA & visual check.

## Phase 6 Cycle 2 — Frontend UI Merge, Universal QA Gate & Visual Verification (VERIFIED at `0e3a7e8`)

- **Merges on `main` (`757c36f`):** `--no-ff` merges, clean, no conflicts:
  - `95d553bf7a80448883c163e2f8dba8e7d75d5c17` (Worker B1: lazy Cmd+K Command Palette and Commitments Hub UI) → merge commit `adf66ca7816b84bf2c1e82adbbc881c90ddc5686` ("Merge Phase 6 Cycle 2: lazy Cmd+K Command Palette and Commitments Hub UI").
  - `a8c2b6e6a37d31a078d471aea57fb22a47d941b1` (Worker B2: Quick Voice Memo and Voice Typing Settings, Health and Events UI) → merge commit `0e3a7e8ea9cf015b47b22ba6ae034f45acda7b24` ("Merge Phase 6 Cycle 2: Quick Voice Memo and Voice Typing Settings, Health and Events UI"), HEAD.
- **QA gate on `0e3a7e8`:**
  - `cargo fmt --check`: pass (exit 0).
  - `cargo clippy --all-targets -- -D warnings`: pass (exit 0, 0 warnings).
  - `cargo test --lib`: **637 passed; 0 failed; 9 ignored**.
  - `npm run typecheck`: pass (0 errors).
  - `npx vitest run --maxWorkers=2`: **36 files passed, 319 tests passed, 0 failed**; **0** React duplicate-key/act/focus warnings (only benign jsdom `HTMLMediaElement` load note).
  - `npm run build`: exit 0; entry `dist/assets/index-DOKMVfpn.js` = `366,734` bytes raw (`366.73 kB`) / Vite `105.80 kB` gzip / `gzip -9` = **`104,573` bytes**, below 115 kB. Separate lazy chunks `CommandPalette-X4FLD50-.js` (`7.83 kB` / `3.19 kB` gzip) and `CommitmentsHub-uDmt_oV6.js` (`9.40 kB` / `2.93 kB` gzip). Entry chunk: 0 `DOMPurify`/`purify`/`Lexer` hits; single `marked` hit is the UI announcement string `"${t} marked at …"` (no `marked` library code; `citations-CUE8THbu.js` holds the sanitizer/markdown bundle).
  - Dependencies: `git diff 809ff41..HEAD -- src-tauri/Cargo.toml src-tauri/Cargo.lock package.json package-lock.json` empty (zero new crates, zero new npm packages).
- **Real macOS `WKWebView` visual check (`look dist /tmp/p6-look/mock6.js /tmp/p6-look/steps6.json /tmp/p6-look/out`):**
  - 24 screenshots (6 views × 2 widths × light/dark; plus `_warmup`): `palette`, `hub`, `general-quick`, `general-voice`, `health-voice`, `health-export` at `820×700` and `1280×800`, light and dark, in `/tmp/p6-look/out/` (not committed). Mock/steps copied and extended only under `/tmp/p6-look/`; `.toolchain.nosync/qa-tools/look/` untouched.
  - Mock extensions: `list_commitments_hub` (filters/counts/owners with Local-Only item and `[MM:SS]` timestamps), `start_voice_memo`, `voice_typing_status`, `request_accessibility_permission`, `get_health_report.voice_typing` + schema v6, console.error capture, document/body horizontal-overflow checks.
  - Verified visible: Command Palette quick actions/Spaces/Meetings; Commitments Hub Open (5)/Done (2)/All pills, Space/Owner/Search filters, Local-Only badge, `[00:40]`-style buttons; Settings → General Quick Voice Memo Space (`Product`), opt-in Voice Typing shortcut/mode/engine + Accessibility clipboard-fallback controls and buttons; Settings → Health Voice Typing row (clipboard fallback, engine/mode, Open System Settings) and Diagnostics Export button; pinned Save footer visible.
  - **Zero console/page JS errors** and **zero document/body horizontal overflow** across every view, width and theme (`scrollWidth <= clientWidth`). Only non-blocking note: pre-existing mock element heuristic reports the readonly Audio Inbox path input's internal text overflow (`scrollWidth > clientWidth` on the `<input>` itself), not page/layout overflow; no P0/P1 defects.
- **Roadmap/handoff updated:** Cycle 2 UI items marked `[x]`; `last_green_commit` = `0e3a7e8ea9cf015b47b22ba6ae034f45acda7b24`, `current_cycle: Phase 6 Cycle 2 complete`.
- **Next:** Phase 6 Cycle 3 final audit (README/architecture docs, final QA gate, release build, metrics).

## Phase 6 Cycle 3A — Adversarial Rust QA (VERIFIED, merged at `bb1aeb0`)

- **Merge:** `6fed2f21a0a940fc5c75e4403c27a904be9f8aba` ("Phase 6 Cycle 3 adversarial Rust QA: harden Voice Typing, Quick Voice Memo, Hub, and diagnostics tests") merged `--no-ff` onto `main` as `bb1aeb0ae3bc092560e671bdf8995d8a7a0798bf` (`FINAL_CODE_COMMIT`), clean with no conflicts (10 files, +1106/-115).
- **Hardening:**
  - **Voice Typing:** `DictationInner::enter_listening` now centralizes the Hold-release-during-startup stop signal; `dictation::registered_hotkey` registers only when Voice Typing is enabled and a hotkey is chosen, shared by `save_settings` rollback. Tests cover default off with no probe/registration, clipboard fallback preserving dictated text, pasteboard snapshot/restore (Unicode/multiline/HTML, non-clobber), local-only engine never opening cloud/Deepgram, health status, and shortcut isolation.
  - **Quick Voice Memo:** `uses_system_tap(CaptureMode)` guarantees `MicOnly` never selects the system-audio tap; `ensure_voice_memo_microphone` maps every non-granted microphone state to `MicrophoneDenied`, never `SystemAudioDenied`; Space routing explicit → configured → root; migration 6 kind round-trip plus distinct frontmatter kind / `local_only` / SQLite reopen tests.
  - **Commitments Hub:** Space filter now matches exact folded stored Space names through `json_each` instead of `LIKE`, rejecting backslash, traversal and wildcard inputs; owner/query LIKE filters escape `%`, `_` and `\`; extreme limit/offset clamping; tombstone persistence across reopen/extractions; SQL-injection payloads return zero rows.
  - **MCP/diagnostics:** adversarial test confirms Local-Only Voice Memos stay hidden from meeting and commitment tools by default and backslash Space filters are refused; diagnostics canaries for voice memo, commitments, glossary, webhooks and home-path variants never leak.
- **Result:** `cargo test --lib` grew by 16 tests from Cycle 2 (`637` → **`653 passed; 0 failed; 9 ignored`**).

## Phase 6 Cycle 3B — Final Release Audit, Footprint & Docs (VERIFIED at `bb1aeb0`; READY_TO_SHIP)

- **Full gate on `bb1aeb0`:**
  - `cargo fmt --check`: pass. `cargo clippy --all-targets -- -D warnings`: pass (0 warnings). `cargo test --lib`: **653 passed; 0 failed; 9 ignored** (662 total).
  - `npm run typecheck`: pass. `npx vitest run --maxWorkers=2`: **36 files passed, 319 tests passed, 0 failed**; 0 React warnings (only jsdom's benign `Not implemented: HTMLMediaElement's load() method`).
  - `npm run build`: exit 0; entry `dist/assets/index-DOKMVfpn.js` = **366,734 bytes (366.73 kB) raw / 105.80 kB Vite gzip / 104,573 bytes `gzip -9`**, under 115 kB. Lazy chunks: `CommandPalette-X4FLD50-.js` 7.83 kB / 3.19 kB gzip, `CommitmentsHub-uDmt_oV6.js` 9.40 kB / 2.93 kB gzip, `citations-CUE8THbu.js` 103.07 kB / 35.05 kB gzip; 30 lazy JS chunks total 266,143 bytes raw / 87,345 bytes `gzip -9`. Entry chunk has 0 `DOMPurify` and no `marked` library code (single `marked` hit is the UI string `marked at`); `DOMPurify`/`marked` live in `citations`.
  - `bash -n scripts/sign-local.sh scripts/release-macos.sh`: pass. `git diff 809ff41..bb1aeb0 -- src-tauri/Cargo.toml src-tauri/Cargo.lock package.json package-lock.json`: empty; `Cargo.lock` **498** crates unchanged; zero active `features = ["full"]`, zero bundled SQLite.
- **Fresh release build** (`source scripts/env.sh && export CARGO_BUILD_JOBS=2 && npx tauri build --bundles app,dmg`, no `APPLE_*` env vars): the first two full runs built the `.app` but exited on a transient `hdiutil couldn't unmount disk4 - Resource busy` while Finder wrote `.DS_Store`; stale image detached, then the full command reran to exit 0 (release build 3m 57s, ad-hoc `-`, notarization skipped). `.app` **11,060 KiB (10.80 MiB)**, under 12 MiB; `.dmg` **5,662,344 bytes (5.66 MiB)**, SHA-256 `c52942b8160f1c5b2160e84718e6073ca522647636c70d8891fe12dfa3403157`; executable **10,812,512 bytes (10.31 MiB)**, SHA-256 `ad5cb540099f500d56b7557ce7ddbea35ebf14f394c5106f268b513236663f25`. `Speech.framework` is `LC_LOAD_WEAK_DYLIB`; zero non-system dylibs; system `/usr/lib/libsqlite3.dylib`; zero bundled ML weights (`.bin`, `.gguf`, `.mlmodel*`, `.onnx`, `.safetensors`); `codesign --verify --deep --strict` valid (adhoc/runtime).
- **Idle memory (throwaway HOME, 5 s):** Rust app footprint **31–32 MB** (final 32 MB; target 25–40 MB met), RSS **99,152 KB (96.8 MiB)** final (83,872–101,248 KB range). WebKit spawned: WebContent 40,064 KB RSS / 39 MB footprint, GPU 18,992 KB RSS / 16 MB footprint, Networking 7,520 KB RSS / 6,480 KB footprint (61.5 MB footprint total). SIGTERM exited cleanly; no leftover app or WebKit process.
- **Live `--mcp-stdio` smoke** (`.toolchain.nosync/qa-tools/mcp-smoke/smoke.py`, throwaway data dir): **all 17 checks passed** (`RESULT: all passed`, exit 0); 2025-11-25 initialize/tools list/read-only/Local-Only hidden then opt-in without restart, five read-only tools, transcript `[MM:SS]`, no path leaks, unknown write tool refused, session 1 21 ms with empty stderr; 2026-07-28 `server/discover` + `tools/list` lifecycle passed and exit 0 on stdin close.
- **`npx tauri dev --no-watch`** (throwaway `/tmp/p6-dev-home`): booted in 45 s after debug compile (43.18 s), debug app RSS 103,680 KB, throwaway DB schema 6, dev log clean (zero Rust panics/errors), terminated cleanly with no leftover `ai-notetaker`/`tauri dev`/Vite on port 1420, real data folder unchanged.
- **Docs & sign-off:** updated `docs/STATUS.md` (Phase 6 table + measured results), `docs/ARCHITECTURE.md` (Phase 6 footprint column + decisions), `README.md` (Phase 6 summary), `.agents/roadmap.md` (all Phase 6 P0–P3 `[x]`), `.agents/progress.md`, and `.agents/handoff.md` (`last_green_commit: bb1aeb0`, `current_cycle: Phase 6 complete`, `status: READY_TO_SHIP`, open defects none, `next_exact_action` cleared).
- **Externally blocked:** live dogfooding of real `Cmd+K` navigation/search, Quick Voice Memo capture, Voice Typing paste into external macOS apps with a real Accessibility grant; launch on macOS 14.2–25.x; real Developer ID signing/notarization; live Apple Speech below macOS 26, hardware microphone/System Audio/Calendar permissions and cloud keys.
