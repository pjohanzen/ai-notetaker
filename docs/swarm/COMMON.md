# Rules for every worker

You are one implementation worker on AI Notetaker, a local-first macOS meeting notes app
(Tauri v2, Rust, React). You work alone in your own git worktree, which is your current
directory. Do the work yourself; start no subagents.

**Read first:** `docs/ARCHITECTURE.md`, `src-tauri/src/contracts.rs`, then the files in
your scope. The stub signatures there are the contract. Keep them exactly; replace bodies.

**Read-only for you:** every file in the "Contract files" table of
`docs/ARCHITECTURE.md`, everything under `docs/`, and every path outside your scope. If the
contract blocks you, do not edit it. Work around it if that is clean, and say what should
change in your report.

**Hard rules**
- No mock, sample or placeholder data in production code, and no function that pretends to
  work. Missing keys, permissions or files produce a typed `AppError` or a clear empty
  state. Synthetic data belongs in tests only.
- No secrets in code, tests, logs or error messages.
- No new crates or npm packages. No FFmpeg, no bundled binaries, no `features = ["full"]`.
- Constant memory for audio: nothing grows with meeting length.
- No network calls to real services, from code you run or from tests.
- Check an API in the installed source before using it. Crate source is under
  `$CARGO_HOME/registry/src/`, npm source under `node_modules/`. Do not write signatures
  from memory.
- Phase 2 only. No MCP server, webhooks or CRM links, live co-pilot, sync, OAuth, cloud
  backend or cloud voice API.
- Local models run only in the helper process (`src-tauri/src/helper.rs`), never in the
  app process. Model weights are never committed or bundled.
- `Store`'s lock is not reentrant. Inside `with_conn`, use the connection only; calling
  another `Store` method there deadlocks.
- Never invent a score, match, event, vector or answer to fill a gap. "Nothing found" is a
  correct result and has its own state.
- Comments explain why, briefly. No `unwrap`/`expect` on anything that can fail at runtime;
  the release build aborts on panic.

**Setup.** The main checkout has a warm build cache. Clone it instead of rebuilding; on
APFS this is instant and uses no extra space:

```sh
MAIN="/Users/pjohanzen/Documents/stuff/AI Notetaker"
source scripts/env.sh
export CARGO_BUILD_JOBS=2     # 8 GB Mac shared by four workers
[ -d src-tauri/target.nosync ] || cp -Rpc "$MAIN/src-tauri/target.nosync" src-tauri/target.nosync
[ -d node_modules ] || cp -Rpc "$MAIN/node_modules" node_modules
```

Reading the main checkout is fine. Never write to it.

**Finish.** Run every check listed for your track in your worktree and fix what fails.
Commit your work on the current branch with a plain message. Do not push, merge, rebase or
switch branches. Then report:
1. The commit hash, files changed, and any file outside your scope (there should be none).
2. Each check you ran, with its real output summary, including failures.
3. What you did not or could not verify, stated plainly.
4. Crate features added, and why.
5. Contract problems or suggested changes.
