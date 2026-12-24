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
| Every subagent (the user's rule since 20:50) | Gemini Helium, high | Claude Opus 5.5 on the Claude provider |
| Until 20:50: plan challenger, Rust workers | Gemini Neon, medium | Antigravity Claude Opus 5.5, then the Claude provider |
| Until 20:50: scoped UI and utility work | Gemini Helium, high | Antigravity Claude Sonnet 5.5, then the Claude provider |

- Neon and Helium share one Gemini quota, so one is no failover for the other.
- On a limit: look at the worktree's diff first, then hand over only what is left, in the same
  worktree and branch.
- Gemini is out until about 01:13. `task_cancel` a replaced task at once: T3 restarts quota-stopped threads by
  itself when the limit resets.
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
| 15:42 | W1 hardening, quit, export, watcher | — | Gemini Neon, medium | Primary for this task. Launched in its own worktree from `42fcd84` |
| 15:42 | W2 glossary, echo gate, re-transcription | — | Gemini Neon, medium | Primary for this task. Launched in its own worktree from `42fcd84` |
| 15:42 | W3 Spaces, join links, scoped memory and MCP | — | Gemini Neon, medium | Primary for this task. Launched in its own worktree from `42fcd84` |
| 15:42 | W4 Audio Inbox | — | Gemini Neon, medium | Primary for this task. Launched in its own worktree from `42fcd84` |
| 15:43 | W1, W2, W3, W4 | Gemini Neon, medium | — | Quota, before any of them wrote a file: "Individual quota reached … Resets in 4h31m34s", so about 20:15. Helium shares it. The four worktrees are empty |
| 15:44 | W1, W2 | Gemini Neon, medium | Antigravity Claude Opus 5.5, high | Next registered provider, for the two hardest tasks. New worktrees from `42fcd84`; each commits after every part |
| 15:44 | W3, W4 | Gemini Neon, medium | Claude provider, Sonnet 5.6, high | Antigravity's Claude quota is small (two to eight minutes for three workers in Phase 3.5), so only two workers go there. Sonnet, because this provider's limit is Opus's own |
| 15:46 | W1, W2 | Antigravity Claude Opus 5.5, high | Claude provider, Sonnet 5.6, high | "Third-party quota reached … Resets in 154h56m53s": a weekly limit, so Antigravity's Claude models are out for the rest of this run. No file written. New worktrees from `42fcd84` |
| about 15:50 | W2, W3 | Claude Sonnet 5.6, high | same | "You've hit your 5-hour limit · resets 8:10pm". No file written. The user reset the limit at once; both went on in the same worktrees at 15:55 |
| 16:01, 16:08 | all | — | same | The Mac restarted twice; macOS had logged low memory at 15:41 and 15:52. All files were intact and T3 resumed all four |
| 16:15 | W5 frontend | — | Claude Sonnet 5.6, high | Helium, its primary model, is out until about 20:15. Started before Gate 1, against the plan's order: it needs only `ipc.ts`, which is final, and no Rust build |
| about 16:21 | W1 to W5 | Claude Sonnet 5.6, high | — | "You've hit your 5-hour limit · resets 8:50pm", half an hour after the user's reset: five workers and the lead share it. Opus was stopped too, so the thread paused until 20:50. All commits and working copies were intact |
| about 20:15 | W1, W2, W3, W4 (the first, replaced threads) | — | Gemini Neon, medium | T3 restarted them by itself when the Gemini quota reset. They repeated finished work in the old worktrees and used the quota up by 20:20 ("Resets in 4h54m", so about 01:13). Nothing of theirs is used. All replaced tasks are now cancelled |
| 20:50 | all | — | — | **The user's rule from here on: subagents run on Gemini Helium only, and on Claude Opus 5.5 when Helium is not available** |
| 20:51 | W1, W3, W4 | Claude Sonnet 5.6, high | the lead, Opus 5.6 | T3 restarted them at the reset. Everything but the last tests was committed and reviewed, so the lead finishes and merges them |
| 20:52 | W2, W5 | Claude Sonnet 5.6, high | Claude Opus 5.5, high | A one-word test task on Helium was refused for quota at 20:51. Same threads, worktrees and context. Antigravity's own Opus 5.5 is on the weekly limit, so the Claude provider's is used |

## Stages

| Stage | Status |
|---|---|
| 0. Plan, challenger, Wave 0 (migration 0005, contracts, stubs, wiring) | COMPLETED: 16 challenger findings taken; 362 Rust (6 ignored) and 121 frontend tests |
| 1. W1 hardening, W2 audio and transcription, W3 Spaces and calendar, W4 Audio Inbox; Gate 1 | COMPLETED: W1 (`cbbf17c`), W2 (`efd9b6d` + `87d44c3`), W3 (`19afcf9`), W4 (`eb7b2dc`) |
| 2. W5 frontend; Gate 2 | COMPLETED: W5 (`d01298e` + `91e3574`); 532 Rust (6 ignored) and 208 frontend tests; entry 104.55 kB gzip |
| 3. QA-1 backend, QA-2 frontend and visual; fixes; final build | COMPLETED (`5e8dd26`, `8686a98`, fixes `2f0b882`); 9.96 MiB `.app`, 104.71 kB gzip entry, 564 Rust (7 ignored) and 255 frontend tests, MCP smoke and dev boot pass |

### Gate 1 reading (done while the workers build; the merge still needs each worker's report)

| Part | Read | Result |
|---|---|---|
| W1 quit, export, menu bar, watcher | All of it, to `db9c2a8` | Sound. Merged |
| W3 Spaces, join links, scoped search and memory, MCP | All production code, to `8722931` | Sound. Merged. The Space filter is in the SQL of every ranking; a Space of hidden meetings answers as one that does not exist |
| W4 inbox storage and engine | All production code, to `c6b5d7c` | Two bugs found by W4's own last tests, fixed by the lead: a file rewritten while its import failed was given up for good, and a note file that vanished during its import was imported again and again |
| W2 glossary, echo gate, language | To `efd9b6d` | Sound. The saved recording is never gated, only what speech recognition hears. Re-transcription is not committed yet |
| W5 quit, Spaces, Join & Record, notice, settings, inbox | To `d54b76c` | Sound. Two gaps handed back to W5: renaming a Space widened Ask Memory to all meetings, and a very fast import failure could go unreported |

## Notes for whoever continues

- The Mac has 6 cores, 8 GB of memory and about 16 GB of free disk, and other projects run on it.
  Workers clone the main checkout's build output copy-on-write (`COMMON.md`, "Setup") and build with
  two jobs. Do not build in the main checkout while they clone. About 130 GB of build output sits in the
  worktrees of earlier phases; pruning those is the user's to do.
- **Rust builds take turns.** `cargo` in `.toolchain.nosync/cargo/bin` is a small script that waits for a
  lock (one build, a second one while 45 % of memory is free), because rustc needs about 1 GB for this crate and the Mac ran out of memory. The
  rustup link that was there is `cargo-shim`; the script says how to put it back. At most four workers at a
  time that build Rust, for the same reason.
- Tools that must survive a restart live in `.toolchain.nosync/qa-tools/` (ignored by git): the WKWebView
  screenshot harness (`look/`, with `mock4.js` and `steps4.json`), the MCP smoke test, the memory and dev-boot
  scripts, `gate.sh <name> [rust|front|all]` for all checks of the main checkout, and `live4/live4.py`: the real
  app and the real MCP server on a throwaway HOME with nested Spaces, a vault that goes away, and Cmd+Q.
- `#[expect(dead_code)]` with a worker's name marks a stub not used yet.

## Next step

W2 (`t3/phase4-audio-glossary-retranscribe`, worktree `t3-be7e4089…`: language selector, re-transcription, last
checks) and W5 (`t3/phase4-frontend-implementation`, worktree `t3-7c934485…`) run on Claude Opus 5.5, high.

1. Merge W2 when it reports. Read the diff line by line, remove leftover stub marks, run `gate.sh <name> all`, commit.
2. Gate 2: the rest of W5's diff, the gap above, the startup chunk under 115 kB gzip, `look` with `mock4.js`.
3. QA-1 and QA-2 (briefs 6 and 7) on Gemini Helium if it is back (about 01:13), else on Claude Opus 5.5.
4. Final build, measurements, `live4.py`, the MCP smoke test, dev boot, `ARCHITECTURE.md` footprint column,
   `STATUS.md`. Then turn off the scheduled check-in.
