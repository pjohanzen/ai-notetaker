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
Antigravity's Claude models share a second quota, out until about 07:43 PST.

**How the two-retry limit is counted.** A quota stop is not a failed attempt: the work was cut off,
not wrong. A retry is counted when a worker finishes and its result fails review or the checks. So
far that count is 0 for W1, W2 and W3. The Claude provider is the last one registered, so a stop
there means the orchestrator is limited too, and the thread pauses until it resumes.

### Routing and failover log

| Time (PST) | Task | From | To | Why, and what happened |
|---|---|---|---|---|
| before 02:10 | Stage 0b plan challenger | — | Neon, medium | Tier 1 primary. Completed |
| 02:10 | W1, W2, W3 | — | Neon, medium | Only model allowed then. All three stopped on the quota, 02:14 to 02:16, with uncommitted work |
| 02:41 | W3 | Neon, medium | Helium, high | Tier 2 primary under the new policy. Refused at once: "Individual quota reached … Resets in 3h1m51s". No file changed |
| 02:42 | W3 | Helium, high | Antigravity Claude Sonnet 5.5, high | Quota (Gemini, shared). Handed over: the missing tests and 5 fixes from Opus's review |
| 02:46 | W2 | Neon, medium | Antigravity Claude Opus 5.5, high | Quota. Tier 1 fallback: high-reasoning model. Handed over: a stale-read race, the reconcile cost, live tests, format |
| 02:46 | W1 | Neon, medium | Antigravity Claude Opus 5.5, high | Quota. Tier 1 fallback. Handed over: 7 detection fixes and all of the menu bar item and shortcut |
| 02:49 | W2 | Antigravity Claude Opus 5.5, high | Claude provider, Opus 5.5, high | Antigravity's Claude quota: "5-hour third-party usage limit reached … Resets in 4h55m20s" after about 2 minutes. It had only started on formatting. Same list handed over |
| 02:49 | W3 | Antigravity Claude Sonnet 5.5, high | Claude provider, Sonnet 5.6, high | Same quota. It had rewritten `markdown.rs` for 4 of the 5 fixes; Opus read it and kept it. Left: direct write, tests, format |
| 02:49 | W1 | Antigravity Claude Opus 5.5, high | Claude provider, Opus 5.5, high | Same quota. No file changed. Same list handed over, now with a commit after the detection half |

## Stages

| Stage | Status | Commit | Notes |
|---|---|---|---|
| 0a Audit, crates, plan | COMPLETED | `5251588` | `docs/swarm/phase3.5/PLAN.md` |
| 0b Neon plan challenger | COMPLETED | — | 15 findings, 14 taken as proposed, 1 with a stronger fix (save base check). Table in PLAN.md |
| 0c Wave 0 baseline | COMPLETED | `02b9be2` | Contracts, ipc.ts, 4 settings keys, stubs, wiring, conflict-checked raw save, tray images, 3 briefs. 232 Rust tests, 71 Vitest, clippy and tsc clean |
| 1 W1 tray-detection, W2 vault-watcher, W3 export-clipboard | IN PROGRESS | — | Started 02:10 PST on Neon, stopped on its quota at 02:14 to 02:16, moved twice more by 02:49 as quotas ran out (see the log) |
| 1b Storage fix (Opus) | COMPLETED | `915bd13` | Found while reviewing W2: metadata writes hid outside edits from the watcher and overwrote outside titles. 234 Rust tests |
| Gate 1, W3 merge | COMPLETED | `d63bee5` | 262 tests on the branch, 264 on `main`, clippy, fmt, tsc clean, 71 Vitest. Opus changed three things in review: emptied parentheses go with their citations, an unused switch removed, one shared file name limit |
| 1c Storage fix (Opus) | COMPLETED | `f19abb4` | Found while reviewing W3: a copy, recipe or webhook read took an outside edit into the index silently, so memory and the open window missed it. Internal reads no longer change the index |
| Gate 1, W2 and W1 merges, wiring | PLANNED | — | |
| 2 W4 frontend-perf-layout | PLANNED | — | |
| Gate 2 merge | PLANNED | — | |
| 3 QA-1 backend, QA-2 frontend visual | PLANNED | — | |
| Final fixes, release build, measurements, docs | PLANNED | — | |

## Worktrees

| Worker | Thread | Branch / worktree | Status |
|---|---|---|---|
| Plan challenger (read-only) | t3-09034178 worktree | no commits | COMPLETED |
| W1 tray-detection | delegate-task ae5624c5 | `t3/phase3-5-tray-detection` (t3-c925d1c3), fast-forwarded to `915bd13` | RUNNING on Claude Opus 5.5 (Claude provider) |
| W2 vault-watcher | delegate-task d4ac9e0a | `t3/vault-watcher` (t3-5e6a4a28), fast-forwarded to `915bd13` | RUNNING on Claude Opus 5.5 (Claude provider) |
| W3 export-clipboard | delegate-task 7530bdfb | `t3/phase3-5-export-clipboard` (t3-374c5582), from `02b9be2` | COMPLETED on Claude Sonnet 5.6 (Claude provider), 3 commits to `6e567ab`, merged |

## Open QA findings

None yet.

## Limit pauses

| When | Who | What | Resume |
|---|---|---|---|
| 2026-12-24 02:14 to 02:42 PST | W1, W2, W3 (Antigravity Gemini quota) | Workers stopped; the Opus thread kept working (W4 and QA briefs, reviews) | Continued on other models under the new policy. Gemini resets at about 05:43 PST. A scheduled task (1b701d66) wakes this thread at 05:50 as a safety net |
| 2026-12-24 about 02:48 to 02:49 PST | W1, W2, W3 (Antigravity Claude quota) | Workers stopped after about 2 minutes; nothing lost | Continued on the Claude provider. Antigravity's Claude models reset at about 07:43 PST |

## Next step

1. W1, W2 and W4 are running; W3 is merged. Do not poll. When one stops on a quota, look at its diff and move it
   on under "Model routing".
2. Gate 1: review each diff, merge in order W2, W1, remove the `#[allow(dead_code…)]` marks
   (agenda.rs, commands.rs, vault.rs), wire what is left, full checks, commit, update this file.
3. Gate 2: review and merge W4, then QA-1 and QA-2, each on a model that did not write what it
   checks.
