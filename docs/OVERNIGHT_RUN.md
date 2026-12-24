# Run ledger: Phase 4 (1.0 call reliability, Spaces, Audio Inbox)

Read this first after any pause. Then `git status`, `git log -n 10 --oneline` and
`git worktree list`, and continue from **Next step**. The Phase 3.5 ledger is
`docs/swarm/phase3.5/OVERNIGHT_RUN.md`.

- Base: `main` at `c45e875` (Phase 3.5 complete). Started 2026-12-24 15:14 PST. The user wants it
  ready to ship by the end of the day, with the work running all day.
- Plan: `docs/swarm/phase4/PLAN.md`. Briefs beside it.
- Never push. Never touch files outside this repository. Tests use temporary HOME and vault
  folders only.
- Before every merge commit on `main`: `cargo fmt --check`, `cargo clippy --all-targets`,
  `cargo test` (in `src-tauri`), `npm run typecheck`, `npm test`.
- Max 2 retries per failed task, then a blocker note. A quota stop is not a retry. Max 2 QA fix
  rounds.

## Model routing

| Tasks | Primary | When it hits a limit |
|---|---|---|
| Plan challenger, Rust concurrency and DSP workers, both QA workers | Gemini Neon, medium | Antigravity Claude Opus 5.5, then the Claude provider |
| Scoped UI and utility work | Gemini Helium, high | Antigravity Claude Sonnet 5.5, then the Claude provider |

- Neon and Helium share one Gemini quota, so one is no failover for the other.
- On a limit: look at the worktree's diff first, then hand over only what is left, in the same
  worktree and branch.
- When every worker model is limited, Opus finishes the current milestone. The thread only pauses
  when Opus is limited.

Registered on 2026-12-24 at 15:15 (`orchestrator_capabilities`): Antigravity (`gemini-4-neon`,
`gemini-helium`, `gemini-4-carbon`, `gemini-4-hydrogen`, `claude-opus-5-5`, `claude-sonnet-5-5`) and
the Claude provider (Opus 5.6, Sonnet 5.6, Opus 5.5, Sonnet 5.5, Fable 5.2, Haiku 5.5). Codex is not
signed in. Cursor, OpenCode, fx, Kiro, Muse and Pi are disabled.

### Routing and failover log

| Time (PST) | Task | From | To | Why, and what happened |
|---|---|---|---|---|
| 15:21 | Deepgram docs lookup (read-only) | — | Claude provider, web-fetch subagent of Opus | A lookup, not a worker. Done in half a minute; the limits are in the plan |
| 15:20 | Stage 0 plan challenger | — | Gemini Neon, medium | Primary for this task. Done at about 15:27: 16 findings, all taken (`PLAN.md`, "Stage 0b") |

## Stages

| Stage | Status |
|---|---|
| 0. Plan, challenger, Wave 0 (migration 0005, contracts, stubs, wiring) | COMPLETED: 16 challenger findings taken; 362 Rust (6 ignored) and 121 frontend tests |
| 1. W1 hardening, W2 audio and transcription, W3 Spaces and calendar, W4 Audio Inbox; Gate 1 | PLANNED |
| 2. W5 frontend; Gate 2 | PLANNED |
| 3. QA-1 backend, QA-2 frontend and visual; fixes; final build | PLANNED |

## Notes for whoever continues

- The Mac has 6 cores, 8 GB of memory and about 16 GB of free disk, and other projects run on it.
  Workers clone the main checkout's build output copy-on-write (`COMMON.md`, "Setup") and build with
  two jobs. Do not build in the main checkout while they clone. About 130 GB of build output sits in the
  worktrees of earlier phases; pruning those is the user's to do.
- `#[expect(dead_code)]` with a worker's name marks a stub not used yet.

## Next step

Launch W1 to W4 in worktrees from the Wave 0 commit (briefs `docs/swarm/phase4/1` to `4`), then
Gate 1 in the order W1, W3, W2, W4. After each merge remove the stub marks that are left and run the
full checks.
