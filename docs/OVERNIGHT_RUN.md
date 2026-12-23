# Overnight run: Phase 3.5 (daily-driver polish)

Read this first after any pause. Then `git status`, `git log -n 10 --oneline` and
`git worktree list`, and continue from **Next step**.

- Base: `main` at `b9ede6a` (Phase 3 complete).
- Workers: only `antigravity` / `gemini-4-neon`, `thought_level: medium`. Confirmed with
  `orchestrator_capabilities` on 2026-12-24. Never switch provider or model; if a worker hits a
  usage limit, record it here and wait.
- Never push. Never touch files outside this repository. Tests use temporary HOME and vault
  folders only.
- Before every merge commit on `main`: `cargo fmt --check`, `cargo clippy --all-targets`,
  `cargo test` (in `src-tauri`), `npm run typecheck`, `npm test`.
- Max 2 retries per task, max 2 QA fix rounds.

## Stages

| Stage | Status | Commit | Notes |
|---|---|---|---|
| 0a Audit, crates, plan | COMPLETED | `5251588` | `docs/swarm/phase3.5/PLAN.md` |
| 0b Neon plan challenger | COMPLETED | — | 15 findings, 14 taken as proposed, 1 with a stronger fix (save base check). Table in PLAN.md |
| 0c Wave 0 baseline | COMPLETED | `02b9be2` | Contracts, ipc.ts, 4 settings keys, stubs, wiring, conflict-checked raw save, tray images, 3 briefs. 232 Rust tests, 71 Vitest, clippy and tsc clean |
| 1 W1 tray-detection, W2 vault-watcher, W3 export-clipboard | IN PROGRESS | — | Parallel worktrees from `02b9be2`, delegated 2026-12-24 |
| Gate 1 merge and wiring | PLANNED | — | |
| 2 W4 frontend-perf-layout | PLANNED | — | |
| Gate 2 merge | PLANNED | — | |
| 3 QA-1 backend, QA-2 frontend visual | PLANNED | — | |
| Final fixes, release build, measurements, docs | PLANNED | — | |

## Worktrees

| Worker | Thread | Branch / worktree | Status |
|---|---|---|---|
| Plan challenger (read-only) | t3-09034178 worktree | no commits | COMPLETED |
| W1 tray-detection | delegate-task ae5624c5 | `t3/phase3-5-tray-detection` (t3-c925d1c3) | RUNNING |
| W2 vault-watcher | delegate-task d4ac9e0a | `t3/vault-watcher` (t3-5e6a4a28) | RUNNING |
| W3 export-clipboard | delegate-task 7530bdfb | `t3/phase3-5-export-clipboard` (t3-374c5582) | RUNNING |

## Open QA findings

None yet.

## Limit pauses

None yet.

## Next step

Stage 1 is running (W1, W2, W3). Wait for their completion (do not poll). Meanwhile: run
ui-consistency finding-patterns and write `docs/swarm/phase3.5/4-frontend-perf-layout.md`.
If a worker finished while paused, its branch is listed above: review it for Gate 1.
