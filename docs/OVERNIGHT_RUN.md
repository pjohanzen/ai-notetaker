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
there means the orchestrator is limited too, and both pause until T3 resumes them.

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
| 02:55 | W3 | Claude Sonnet 5.6, high | — | Completed (3 commits) |
| 03:00 | W4 | — | Claude provider, Sonnet 5.6, high | First run. Tier 2 primary (Helium) and its fallback (Neon) were out until 05:43 |
| about 03:01 | W2 | Claude Opus 5.5, high | — | Completed (2 commits) |
| about 03:01 | W1, W4, and Opus itself | Claude provider | — | Claude limit: "You've hit your 5-hour limit · resets 5:10am". W1 had committed the detection half and had 2 menu bar files uncommitted. W4 had written nothing |
| 05:10 | W1 | Claude Opus 5.5, high | same | Limit reset. T3 resumed it, and Opus added what was left. Completed at 05:13 |
| 05:11 | W4 | Claude Sonnet 5.6, high | held for Helium, high | T3 had resumed it too. Stopped before it changed a file, so the Claude quota lasts for the integrator. Restarts on its primary model after 05:43 |
| 05:45 | W4 | held | Helium, high | Gemini quota reset. Tier 2 primary. Full task sent again in a fresh session; same worktree and branch, at `f778b35` |
| 05:45 | QA-1 | — | Neon, medium | Tier 1 primary. New worktree from `f778b35`. Claude models finished the backend it checks; parts of the first drafts were Neon's own |
| about 05:50 | W4 | Helium, high | — | Completed in about 5 minutes (5 commits to `3d1f74e`). No quota stop |
| 05:58 | QA-2 | — | Neon, medium | Not W4's model (Helium), so the frontend gets a second model's look. Tier 2's fallback model |
| about 06:02 | QA-1 | Neon, medium | — | Completed (6 commits to `5d1bf7c`). No quota stop |
| about 06:08 | QA-2 | Neon, medium | — | Completed (to `f37f54f`), 3 findings. No quota stop |
| 06:11 | QA-3, re-check of the fixes | — | Neon, medium | The fixes are Opus's, so another model looks at them once more. Small: one store and its tests |
| about 06:21 | QA-3 | Neon, medium | — | Completed (`ff7a9e3`), 3 findings and a random event-order test. No quota stop |

## Stages

| Stage | Status | Commit | Notes |
|---|---|---|---|
| 0a Audit, crates, plan | COMPLETED | `5251588` | `docs/swarm/phase3.5/PLAN.md` |
| 0b Neon plan challenger | COMPLETED | — | 15 findings, 14 taken as proposed, 1 with a stronger fix (save base check). Table in PLAN.md |
| 0c Wave 0 baseline | COMPLETED | `02b9be2` | Contracts, ipc.ts, 4 settings keys, stubs, wiring, conflict-checked raw save, tray images, 3 briefs. 232 Rust tests, 71 Vitest, clippy and tsc clean |
| 1 W1 tray-detection, W2 vault-watcher, W3 export-clipboard | COMPLETED | `c0e6fbf`, `cfce4e3`, `6e567ab` | Started 02:10 PST on Neon, stopped on its quota at 02:14 to 02:16, moved twice more by 02:49 as quotas ran out (see the log) |
| 1b Storage fix (Opus) | COMPLETED | `915bd13` | Found while reviewing W2: metadata writes hid outside edits from the watcher and overwrote outside titles. 234 Rust tests |
| Gate 1, W3 merge | COMPLETED | `d63bee5` | 262 tests on the branch, 264 on `main`, clippy, fmt, tsc clean, 71 Vitest. Opus changed three things in review: emptied parentheses go with their citations, an unused switch removed, one shared file name limit |
| 1c Storage fix (Opus) | COMPLETED | `f19abb4` | Found while reviewing W3: a copy, recipe or webhook read took an outside edit into the index silently, so memory and the open window missed it. Internal reads no longer change the index |
| Gate 1, W2 merge | COMPLETED | `baea48f` | 284 Rust tests. Opus found one bug in review: undoing an outside edit within 10 s of our own write was taken for ours, and the index stayed on the undone text. Fixed, with a test that fails without the fix |
| Gate 1, W1 merge, wiring | COMPLETED | `cae897f` | 325 Rust tests, 71 Vitest, clippy, fmt, tsc clean. Opus fixed four things in review: an older refresh could show an old prompt; any refresh closed an open menu; the calendar line did not follow the clock; a failed start was invisible with the window hidden |
| Gate 1, live check | COMPLETED | — | The real debug binary on a throwaway `HOME`: outside edits reach `--mcp-stdio` in 0.63 to 0.67 s, an edit made while the app was closed in 0.87 s. Local-Only stays hidden and unembedded. 20 of 20 checks |
| Gate 1, early release build | COMPLETED | — | Release `.app` from `cae897f`: 9.58 MiB (Phase 3: 9.02). Idle on a throwaway `HOME`: Rust process 28 MB, 0.0% CPU, 14 threads, steady from 15 s to 90 s. The live outside-edit check passes on the release binary too: 0.63 to 0.68 s to reach MCP, 1.24 s for an edit made while the app was closed. Measured again on the final build |
| 2 W4 frontend-perf-layout | COMPLETED | `3d1f74e` | Started 05:45 on Helium, high. Entry chunk 148.28 to 99.39 kB gzip |
| Gate 2, W4 merge | COMPLETED | `9010caa` | 325 Rust tests, 91 Vitest, clippy, fmt, tsc clean. Entry 99.71 kB gzip. 35 screens rendered in WKWebView at 820, 1024 and 1280 px, light and dark: title readable, four tabs visible, nothing clipped. Opus fixed in review (`f59302c`, 11 tests, all failing without the fixes): a refused save dropped the text on a meeting switch, a recording start or a close; text typed while a recording starts was lost; two close outside changes hid one of them; undo wrote replaced text back |
| Gate 2, older bug found | COMPLETED | `f59302c` | Since Phase 1 the web view had no permission to destroy its window, and Tauri leaves the closing to it, so the red close button could do nothing. Added `core:window:allow-destroy`. Checked in the real app in the final stage |
| Gate 2, real app | COMPLETED | — | The release build on a throwaway `HOME`, with a test probe pressing the red button from inside a copy of the app. Before W4: with keep-running off, the button did nothing. Now: it saves text typed 50 ms earlier and quits; with keep-running on it hides the window, saves, and Quit still quits; notes that cannot be saved keep the window open and ask. An outside edit shows in the open window; with unsaved text the banner opens, and Keep mine keeps it. `.app` 9.60 MiB |
| 3a QA-1 backend | COMPLETED | `1efc394` | 20 new tests (345 Rust tests in all), no bug found. Because a report without findings proves little, Opus broke four things on purpose (link schemes, the detection gap, the Local-Only filter for MCP, the debounce limit): four of its tests failed, one for each |
| 3b QA-2 frontend visual | COMPLETED | `656b696` | 14 new tests, 14 pictures looked at, 3 findings, all fixed in `947c38f` with their tests turned on. 110 Vitest, 345 Rust. Entry 99.74 kB gzip |
| 3c QA-3 re-check of the fixes | COMPLETED | `592e457` | 3 findings, all fixed in `0ffb051`. Opus widened its model test (typing and Keep mine during a Reload, longer sequences, every promise finished) and ran it on up to 100,000 sequences; that found 5 more rare states, fixed too. 11 new tests in all. Each fix was removed in turn: a test failed every time. 121 Vitest, 345 Rust. QA round 2 of 2 |
| Final build, first pass | COMPLETED | — | Release `.app` from `842514a`: 9.60 MiB. Idle on a throwaway `HOME`: app process 27 to 28 MB, 0.0% CPU, WebKit 50.5 MB. MCP server peak 13 MB. MCP smoke test 17 of 17. Outside edits reach `--mcp-stdio` in 0.62 to 0.66 s, in 0.25 s when made while the app was closed; 50 quick saves settle in 0.6 s. The real-app checks pass: close with unsaved text, close with keep-running on, notes that cannot be saved, a meeting switch that fails. `tauri dev` boots, schema 4. The real data folder did not change. Repeated below, because QA-3 led to app changes |
| Final build, last pass | COMPLETED | — | Release `.app` from `592e457`: 9.60 MiB. Entry 100.03 kB gzip, 65.9 kB in 23 chunks on demand. Idle: app process 27 MB, 0.0% CPU, WebKit 47.5 MB. MCP smoke test 17 of 17. Outside edits reach `--mcp-stdio` in 0.62 to 0.70 s, in 0.34 s when made while the app was closed. Seven real-app checks pass, two of them new: Reload in the banner, and text given up before a switch that fails, which the window still asks about when closed. The real data folder did not change |
| All checks on the last commit | COMPLETED | — | `cargo fmt --check`, `cargo clippy --all-targets`, `cargo test`, `npm run typecheck`, `npm test`, a `tauri dev` boot. Clean tree, nothing pushed |

## Worktrees

| Worker | Thread | Branch / worktree | Status |
|---|---|---|---|
| Plan challenger (read-only) | t3-09034178 worktree | no commits | COMPLETED |
| W1 tray-detection | delegate-task ae5624c5 | `t3/phase3-5-tray-detection` (t3-c925d1c3), fast-forwarded to `915bd13` | COMPLETED on Claude Opus 5.5 (Claude provider), `e9b9289` and `c0e6fbf`, merged |
| W2 vault-watcher | delegate-task d4ac9e0a | `t3/vault-watcher` (t3-5e6a4a28), fast-forwarded to `915bd13` | COMPLETED on Claude Opus 5.5 (Claude provider), `8a5f542` and `cfce4e3`, merged |
| W3 export-clipboard | delegate-task 7530bdfb | `t3/phase3-5-export-clipboard` (t3-374c5582), from `02b9be2` | COMPLETED on Claude Sonnet 5.6 (Claude provider), 3 commits to `6e567ab`, merged |
| W4 frontend-perf-layout | delegate-task 25eb26d0 | `t3/phase3-5-frontend-perf-layout` (t3-336531f7), from `adf989b` | COMPLETED on Helium, `3d1f74e`, plus Opus's `f59302c`, merged |
| QA-1 backend-qa-hardening | delegate-task 6c16b3be | `t3/phase3-5-backend-qa-hardening` (t3-1190d9f2), from `f778b35` | COMPLETED on Neon, `5d1bf7c`, merged |
| QA-2 frontend-visual-qa | see the routing log | `t3/phase-3-5-frontend-visual-qa` (t3-23d6dbbc), from `ec60192` | COMPLETED on Neon, `f37f54f`, plus Opus's `947c38f`, merged |

## QA findings

QA-1 (backend): none.

QA-2 (frontend), all fixed in `947c38f`:

| # | Severity | Finding | Fix |
|---|---|---|---|
| 1 | Important | While the next meeting was being read, or after reading it failed, an edit was saved to it with the old meeting's text. Older than Phase 3.5. The save check refused most of these, but not between two meetings with the same notes, such as two empty ones | The open meeting changes only when the next one has been read; what was typed meanwhile is saved to it first |
| 2 | Minor | A detection whose "cleared" event overtook its "detected" event was shown | The last cleared id is remembered |
| 3 | Minor | "Saved" beside the banner that says the file was changed outside | No save status while the banner is open |

QA-3 (unsaved notes, second look) and the longer runs of its model, all fixed in `0ffb051`:

| # | Severity | Finding | Fix |
|---|---|---|---|
| 1 | Medium | Text typed after a click on Reload was replaced when the read came back | That text stays, and the banner stays open |
| 2 | Medium | Clicking a new recording in the list just as it opened by itself read it a second time, over text typed since | The store looks again whether it is open once the save is done |
| 3 | Low to medium | Reload, then Keep mine, during a save: both ran, and screen and file ended up different | Only the last choice is carried out |
| 4 | Medium (longer runs) | "Leave without saving", then the switch fails: the text on screen counted as saved, and was dropped without a question later | It stays marked unsaved until something else has taken its place |
| 5 | Low (longer runs) | Keep mine finishing after a later Reload opened saving again too early | The banner stays until Reload is done |
| 6 | Low (longer runs) | A new recording opened empty although its file already had notes from another app | Its file is read, and shown if nothing was typed yet |
| 7 | Low (longer runs) | A meeting opened again while its own old save was landing showed the text before it | Opening waits for the save |
| 8 | Low (longer runs) | A save dropped with its deleted meeting made the app ask about the notes opened since | It only counts for its own meeting |
| 9 | Low (Opus's review) | One more outside edit while Reload was reading could be missed until the next save | The banner stays open for it |

## Limit pauses

| When | Who | What | Resume |
|---|---|---|---|
| 2026-12-24 02:14 to 02:42 PST | W1, W2, W3 (Antigravity Gemini quota) | Workers stopped; the Opus thread kept working (W4 and QA briefs, reviews) | Continued on other models under the new policy. Gemini resets at about 05:43 PST. A scheduled task (1b701d66) wakes this thread at 05:45 |
| 2026-12-24 about 02:48 to 02:49 PST | W1, W2, W3 (Antigravity Claude quota) | Workers stopped after about 2 minutes; nothing lost | Continued on the Claude provider. Antigravity's Claude models reset at about 07:43 PST |
| 2026-12-24 about 03:01 to 05:10 PST | W1, W4 and the Opus thread (Claude 5-hour limit) | Full pause. `main` was clean and committed at `adf989b` | T3 Auto-Resume restarted the thread and both workers at 05:10. Nothing skipped |

## Next step

None: Phase 3.5 is complete. Left for a person: the checks that need real calls and other apps (see
the morning briefing), the old worktrees, and a private remote backup.
