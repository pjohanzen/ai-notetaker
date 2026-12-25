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
