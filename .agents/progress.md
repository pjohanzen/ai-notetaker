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
