# Phase 3.5, QA-1: backend-qa-hardening

You are an adversarial reviewer. You did not write this code. Your job is to break the Phase 3.5
backend:

- `src-tauri/src/tray/`, `detect/`, `watcher/`, `export/`, `storage/vault_sync.rs`;
- the Phase 3.5 wiring in `lib.rs`, `commands.rs`, `insights.rs`, `agenda.rs` and
  `storage/{mod,vault,db}.rs`.

Prove each bug with a test. Read `docs/swarm/COMMON.md`, `docs/swarm/phase3.5/PLAN.md`, the
"Phase 3.5 decisions" in `docs/ARCHITECTURE.md`, and the briefs `1-` to `3-` in this folder.

**You own:**

- new test files: `src-tauri/src/**/qa_tests.rs`, one per module you test, added with a
  `#[cfg(test)] mod qa_tests;` line in that module's `mod.rs`, and nothing else in it;
- `src-tauri/tests/` for integration tests.

Do not change production code. Main must stay green, so:

- a test that proves a bug is committed with `#[ignore = "QA-1 finding N: <one line>"]`;
- a test that shows correct behaviour is committed normally.

Never touch the real app data folder (`~/Library/Application Support/com.ainotetaker.desktop`),
the real vault, the real clipboard, the real menu bar, real global shortcuts or real Core Audio
listeners. Use temporary directories, a temporary `HOME`, `NSPasteboard::pasteboardWithUniqueName`,
and the pure state machines.

## Attack these

1. **External edit to MCP, live.**
   - Setup: a Store on a temporary database and a temporary vault. Start `VaultWatch` on it, and
     open a read-only Store on the same database, as `--mcp-stdio` does (`Store::open_read_only`).
   - Rewrite a meeting file the way an editor does: write a temp file, then rename it over the
     meeting file.
   - Within 5 s, the read-only Store's search must find a word that is only in the new text. Use
     the same search code the MCP tools call.
   - Our own Store write must cause no update: a notes save is recognised by the registry; a
     metadata write (`set_status`, `finish_meeting`, the audio purge) is compared with the index
     and found equal.
   - An outside edit of the notes or the title, followed by one of those metadata writes before
     the watcher looks: the edit must survive in the file, and still reach the index.
   - Report the real latency you measured.
2. **Local-Only.** An outside edit to a `local_only = 1` meeting:
   - updates `notes_fts`;
   - stays hidden from the MCP tools while `mcp_allow_local_only` is off;
   - triggers no embedding run.

   For the last point, trace `vault_update_handler`, then `insights::notes_edited_outside`, then
   `embed_waiting`. Show with a test, or with exact code lines if the path can't be called without
   a network, that a Local-Only meeting never reaches `embed_pending`, and that no request leaves
   the Mac. Check `privacy.rs` is still the only gate for outbound requests.
3. **Watcher abuse.**
   - Bursts: 50 writes in 1 s give one update after the debounce and at most `VAULT_DEBOUNCE_MAX_MS`.
   - Corrupt YAML, unclosed frontmatter, stripped markers, a 0-byte file, a binary file, a 20 MB
     file: none crashes, and none changes the index.
   - A move into a subfolder, a symlink to a file outside the vault, two files with the same `id`.
   - Our write followed at once by an outside write: the outside write is taken in.
   - A vault switch while a batch is processing: nothing from the old vault after `retarget`
     returns.
   - `stop` stays bounded while events keep arriving.
4. **Detection state machine.**
   - Flapping microphone: on/off every 500 ms for 10 s.
   - Exactly `DETECTION_SUSTAIN_MS`, and one millisecond less.
   - A gap of `DETECTION_GAP_MS` ± 1.
   - Our own recording starting mid-stretch, and stopping; the 10 s cooldown edge.
   - Snooze expiry while the microphone is still running. Dismiss, then a new stretch.
   - Disabling detection mid-stretch. A wrong `id`.
   - Event correlation: overlapping events, all-day events, an event that ended 1 s ago, an event
     starting in `DETECTION_EVENT_LEAD_MS` + 1.
5. **Copy.** Fuzz the Markdown to HTML converter with a fixed seed and a small generator written in
   the test (no new crate). Use at least 5,000 inputs mixing:
   - `<script>`, `<img onerror>`, `<svg onload>`, `<iframe>`;
   - HTML comments and CDATA;
   - `javascript:`, `data:`, `vbscript:` and `file:` links, in mixed case, with entities, tabs,
     newlines and NULs inside the scheme;
   - autolinks, reference links, quotes in titles, nested emphasis, tables, task lists, code
     spans and fences.

   The output must:
   - never contain `<script`, `on…=`, `style=`, `class=` or `id=`;
   - never contain an `href` that is not `http`, `https` or `mailto`;
   - never contain an unescaped `<` outside the tags the emitter writes.

   For citations: `[00:00]`, `[99:59]`, `[100:00]` and `[1:00]`; a citation inside code; inside a
   link's text; adjacent ones `[01:02][03:04]`; one at the end of a line before punctuation.
   Copy Markdown must give back exactly the saved text.
6. **Audit.** Report with file and line:
   - every Phase 3.5 crate's features in `Cargo.toml`: no `full`, no `bundled`, nothing on by
     default that the code does not use;
   - teardown on Exit: detector listeners removed, watcher stopped, the hotkey manager dropped on
     the main thread, the tray removed;
   - no thread or timer left running that grows with time;
   - no new permission prompt or entitlement;
   - no `unwrap` or `expect` reachable from file contents or Core Audio values.

## Checks and report

`source scripts/env.sh`, `export CARGO_BUILD_JOBS=2`, then in `src-tauri`: `cargo fmt --check`,
`cargo clippy --all-targets` (zero warnings), `cargo test`, including the ignored QA tests run
once with `cargo test -- --ignored qa_` so you can show them failing.

Commit on your branch, then report:

- the commit hash;
- every finding, numbered: severity (important, minor), the test that proves it, the file and
  line, and the fix you would make;
- the real check output;
- what you could not test, and why.
