# AI Notetaker Improvement Roadmap

Baseline: **Phase 1–4 shipped at `e28af73`** — `9.96 MiB` `.app` bundle, `104.71 kB` gzip
startup JavaScript, `564` Rust tests and `255` Vitest tests.

Priorities are ordered: **P0** blocks a clean test run, **P1** protects data and core
functionality, **P2** covers compact-viewport and keyboard accessibility polish, and **P3**
completes tests and documentation. Each item names its cycle and owning worker.

## P0 — Stability & Build Health

| Item | Cycle | Owner | Status |
|---|---|---|---|
| Eliminate the React duplicate-key warning (`g2`) in `Settings4.test.tsx` | 1 | Worker B | Planned |

## P1 — Core Functionality & Production Readiness

| Item | Cycle | Owner | Status |
|---|---|---|---|
| Harden `src-tauri/src/quit.rs` cancelled-logout durability (`JUST_FLUSHED` window / `exit(0)` handling) with unit tests | 1 | Worker A | In progress |
| Clean `text/plain` clipboard output in `EnhancedNotes.tsx` so removed citation buttons do not leak raw `[MM:SS]` inconsistently with `text/html` | 1 | Worker B | Planned |
| Audit and harden any remaining `eprintln!` / error-message clarity or edge cases in `export/`, `webhooks/`, and `recipes/` | 2 | TBD | Planned |

## P2 — UI/UX & Multi-Device / Window-Size Polish

| Item | Cycle | Owner | Status |
|---|---|---|---|
| Pin the `Dialog` header and scroll only the body so the Close button and titles stay accessible on compact `820×700` viewports | 1 | Worker B | Planned |
| Full WAI-ARIA `Home`/`End` keyboard navigation on the `SettingsDialog` tablist; remaining tablists (`AppShell` main/rail tabs) | 1 (Settings), 2 (AppShell) | Worker B (Cycle 1) | Planned |
| Sticky `Save settings` footer in `SettingsDialog` and sticky action bar in `SpacesDialog` at `820×700` | 2 | TBD | Planned |

## P3 — Performance, Tests & Documentation

| Item | Cycle | Owner | Status |
|---|---|---|---|
| Ship-ready `README.md` covering Phase 1–4 architecture, the Local-Only privacy model, `--mcp-stdio` integration, dev/test/release commands, macOS permissions, and the iCloud `node_modules` caveat | 1 | Worker A | In progress |
| Additional unit tests for `Dialog` scroll/focus behavior and `quit.rs` cancelled-logout edge cases | 1–2 | Worker B (Dialog), Worker A (quit) | In progress |
