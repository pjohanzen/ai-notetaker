# AI Notetaker — Orchestration Rules in Force

## Lead pool (planning and review only)

- **Lead A:** Gemini Neon High.
- **Lead B:** Opus 5.5 High.
- The active lead **never edits files**. It plans, decomposes and delegates work, reviews diffs, and triages QA results.
- One lead is active; the other is on standby and resumes from the handoff if the active lead hits a usage limit.

## Execution workers

- **Model:** DeepSeek V4.1 Flash 1214 High (`opencode` / `opencode-go/deepseek-v4.1-flash`, variant `high`).
- **Isolation:** `worktree`.
- **Concurrency:** 2–3 parallel workers per cycle with non-overlapping file ownership:
  - **Worker A:** backend / packaging.
  - **Worker B:** frontend.
  - **Worker C:** independent QA (verification only; makes no source edits).
- Workers run their own checks and report exact output, changed files and any contract problems. Workers never start subagents.

## Cycle loop

1. **Plan** the next highest-impact items from `.agents/roadmap.md`.
2. **Delegate** to workers with explicit non-overlapping file ownership.
3. **Review** the workers' diffs against the plan and rules.
4. **QA gate** (independent Worker C):
   - `cargo fmt --check`
   - `cargo clippy --all-targets -- -D warnings`
   - `cargo test --lib`
   - `npm run typecheck`
   - `npx vitest run --maxWorkers=2`
   - `npm run build` with the entry chunk under 115 kB gzip
5. **Checkpoint:** update `.agents/handoff.md`, `.agents/roadmap.md` and `.agents/progress.md`.
6. **Repeat** until the roadmap has no remaining actionable item.

Priorities, highest first: **P0** stability/build health, **P1** core functionality and
production readiness, **P2** UI/UX and compact-viewport polish, **P3** performance, tests and
documentation.

## Failover

- On a lead usage limit: wait for in-flight workers to finish, confirm the repository is
  green (run the QA gate if it has not run since the last change), set `.agents/handoff.md`
  `status: HANDOFF_READY`, and have the standby lead resume from `next_exact_action` by
  pasting the same orchestration prompt.
- Worker rate limits are retried or checkpointed; they are never escalated to a lead model.
- Every lead switch is logged in `.agents/handoff.md` `handoff_log` and in
  `.agents/progress.md`.

## Constraints

- Never push; never merge/rebase/switch branches in a worker worktree; commits stay local
  until the lead merges.
- Never touch files outside the repository, and never edit
  `universal_multi_agent_orchestration_prompt.md`.
- Never mutate the real user database, vault, Keychain or TCC settings; tests use temporary
  directories and injected values.
- No fake data, metrics or commit hashes; report only real command output.
- No secrets committed (no API keys, tokens, private keys or credentials).
- Footprint ceilings:
  - `.app` bundle under **12 MiB**
  - startup JavaScript entry under **115 kB gzip**
  - idle Rust app memory **25–40 MB**
- No `features = ["full"]`; no bundled SQLite (use the system SQLite); no bundled FFmpeg or
  ML model weights; no new macOS Accessibility permission; aim for **0 new npm packages**.
- Local-Only mode (`local_only = 1`) stays blocked from every cloud path: cloud STT, cloud
  embeddings, webhooks and default MCP access.
