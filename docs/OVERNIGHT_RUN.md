# Overnight run: Phase 3.5 (daily-driver polish)

Read this first after any pause. Then `git status`, `git log -n 10 --oneline` and
`git worktree list`, and continue from **Next step**.

- Base: `main` at `b9ede6a` (Phase 3 complete).
- Workers: routed by task, with logged failover. See "Model routing" (policy changed by the user on
  2026-12-24 at about 02:39 PST; before that, only Gemini Neon was allowed).
- Never push. Never touch files outside this repository. Tests use temporary HOME and vault
  folders only.
- Before every merge commit on `main`: `cargo fmt --check`, `cargo clippy --all-targets`,
  `cargo test` (in `src-tauri`), `npm run typecheck`, `npm test`.
- Max 2 retries per failed task, then a blocker note. A quota stop is not a retry. Max 2 QA fix
  rounds.

## Model routing

| Tier | Tasks | Primary | When it hits a limit |
|---|---|---|---|
| 1: complex or risky | Plan challenger, Core Audio listener and teardown, vault watcher and privacy lock, backend QA | Gemini Neon, medium | Another registered high-reasoning model; otherwise Gemini Helium, high, with a narrower task and a stricter review |
| 2: scoped | Copy and export, code splitting, 820 px layout, tests, frontend visual QA | Gemini Helium, high | Gemini Neon, medium |

- Every choice and every failover goes in the log below: time, task, from, to, why.
- On a limit, look at the worktree's diff first and hand over only what is left, in the same
  worktree and branch (`t3_thread_configure`, then `t3_thread_send` to the child thread).
- When a Tier 1 task moves to another model: explicit edge cases in the prompt, a line-by-line
  review by Opus (Local-Only, thread and listener teardown, manifest changes), and QA by a
  different model than the one that wrote the code.
- When every worker model is limited, Opus finishes the current milestone itself. The thread only
  pauses when Opus is limited.

Registered on 2026-12-24 (`orchestrator_capabilities`): Antigravity has `gemini-4-neon`,
`gemini-helium`, `gemini-4-carbon`, `gemini-4-hydrogen`, `claude-opus-5-5` and
`claude-sonnet-5-5`. The Claude provider has Opus 5.6, Sonnet 5.6 and others, on the same quota as
Opus the orchestrator, so they come last. Codex is not signed in; the rest are disabled.

**Antigravity's Gemini models share one quota.** Helium was refused with the same reset time as
Neon, so Neon to Helium is no failover while that quota is out. It resets at about 05:43 PST.

### Routing and failover log

| Time (PST) | Task | From | To | Why, and what happened |
|---|---|---|---|---|
| before 02:10 | Stage 0b plan challenger | — | Neon, medium | Tier 1 primary. Completed |
| 02:10 | W1, W2, W3 | — | Neon, medium | Only model allowed then. All three stopped on the quota, 02:14 to 02:16, with uncommitted work |
| 02:41 | W3 | Neon, medium | Helium, high | Tier 2 primary under the new policy. Refused at once: "Individual quota reached … Resets in 3h1m51s". No file changed |
| 02:43 | W3 | Helium, high | Antigravity Claude Sonnet 5.5, high | Quota (Gemini, shared) |

## Stages

| Stage | Status | Commit | Notes |
|---|---|---|---|
| 0a Audit, crates, plan | COMPLETED | `5251588` | `docs/swarm/phase3.5/PLAN.md` |
| 0b Neon plan challenger | COMPLETED | — | 15 findings, 14 taken as proposed, 1 with a stronger fix (save base check). Table in PLAN.md |
| 0c Wave 0 baseline | COMPLETED | `02b9be2` | Contracts, ipc.ts, 4 settings keys, stubs, wiring, conflict-checked raw save, tray images, 3 briefs. 232 Rust tests, 71 Vitest, clippy and tsc clean |
| 1 W1 tray-detection, W2 vault-watcher, W3 export-clipboard | PAUSED (quota) | — | Parallel worktrees from `02b9be2`, delegated 2026-12-24 02:10 PST; all three stopped on the Antigravity quota |
| Gate 1 merge and wiring | PLANNED | — | |
| 2 W4 frontend-perf-layout | PLANNED | — | |
| Gate 2 merge | PLANNED | — | |
| 3 QA-1 backend, QA-2 frontend visual | PLANNED | — | |
| Final fixes, release build, measurements, docs | PLANNED | — | |

## Worktrees

| Worker | Thread | Branch / worktree | Status |
|---|---|---|---|
| Plan challenger (read-only) | t3-09034178 worktree | no commits | COMPLETED |
| W1 tray-detection | delegate-task ae5624c5 | `t3/phase3-5-tray-detection` (t3-c925d1c3) | PAUSED: Antigravity quota at 02:14 PST; uncommitted work in detect/ (mod, correlate, mic, state) |
| W2 vault-watcher | delegate-task d4ac9e0a | `t3/vault-watcher` (t3-5e6a4a28) | PAUSED: Antigravity quota at 02:16 PST (T3 marks it completed, but the turn ended on the quota message); uncommitted work in watcher/ (mod, debounce, registry) and vault_sync.rs |
| W3 export-clipboard | delegate-task 7530bdfb | `t3/phase3-5-export-clipboard` (t3-374c5582) | PAUSED: Antigravity quota at 02:14 PST; uncommitted work in export/ (mod, commands, markdown, pasteboard) |

## Open QA findings

None yet.

## Limit pauses

| When | Who | What | Resume |
|---|---|---|---|
| 2026-12-24 02:14–02:16 PST | W1, W2, W3 (Antigravity, gemini-4-neon medium) | "Individual quota reached … Resets in 3h28m" | Scheduled self-resume of this thread at 05:50 PST (scheduled task 1b701d66). Then: `t3_thread_send` to each paused child thread (same thread, worktree and model; context kept), telling it to finish from its uncommitted files. A quota stop does not count as a retry. No other provider or model is used |

## Next step

1. Briefs written for every later stage: W4 `4-frontend-perf-layout.md` (checklist,
   close-to-tray fix, save base), QA-1 `5-qa-backend.md`, QA-2 `6-qa-frontend-visual.md`. W4
   starts only after Gate 1, from the merged `main`; QA after Gate 2.
2. After the Antigravity quota resets (about 05:43 PST): resume W1, W2 and W3 with
   `t3_thread_send` to each paused child thread: "The quota has reset. Continue from the files
   already in your worktree, finish the brief, run the checks, commit, and report as COMMON.md
   says." Then wait for their completion (no polling).
3. Gate 1: review each diff, merge in order W2, W3, W1, remove the `#[allow(dead_code…)]` marks
   (agenda.rs, commands.rs, vault.rs), wire what is left, full checks, commit, update this file.
