# AI Notetaker Improvement Roadmap

Baseline: **Phase 1–4 shipped at `e28af73`** — `9.96 MiB` `.app` bundle, `104.71 kB` gzip
startup JavaScript, `564` Rust tests and `255` Vitest tests.
Cycle 1 verified at **`1eddddb`** — `104.69 kB` gzip entry, `565` Rust tests (7 ignored),
`256` Vitest tests, zero duplicate-key warnings.
Cycle 2 verified at **`797da12`** — `104.72 kB` gzip entry, `565` Rust tests (7 ignored),
`262` Vitest tests across 31 files, zero duplicate-key/act/focus warnings.
Cycle 3 verified at **`5530e2c`** — `104.72 kB` gzip entry, `569` Rust tests (7 ignored),
`268` Vitest tests across 32 files, zero duplicate-key/act/focus warnings.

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
