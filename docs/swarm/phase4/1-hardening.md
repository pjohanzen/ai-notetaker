# W1 hardening: quitting, export, menu bar, and the vault watcher

Read `docs/swarm/COMMON.md` first, then `docs/swarm/phase4/PLAN.md` ("Part 1" and the "Stage 0b"
table, rows 1, 2, 3, 5, 6, 11, 14), `docs/ARCHITECTURE.md` ("Phase 3.5 decisions", "Phase 4
decisions"), and the stubs you fill in.

## Scope

You own `src-tauri/src/quit.rs`, `src-tauri/src/export/`, `src-tauri/src/tray/`,
`src-tauri/src/watcher/` and `src-tauri/src/storage/vault_sync.rs`. In `src-tauri/Cargo.toml` you may
add header features to the existing `objc2-app-kit` and `objc2-foundation` lines (`NSApplication`,
`NSResponder`, `NSDateFormatter`, `NSLocale`, …): report each. Everything else is read-only.
Remove the `#[expect(dead_code)]` / `#[allow(dead_code)]` marks named W1 in `watcher/mod.rs` and
`commands.rs` (`JoinAndStart`), and on `space_of_file` in `storage/spaces.rs`; that is the only edit you
make in the last two.

Use, do not change: `storage/spaces.rs` (`space_of_file`, `SpacePath`), `contracts.rs`
(`QUIT_FLUSH_TIMEOUT_MS`, `QuitFlush`, `event::FLUSH_BEFORE_QUIT`, `VAULT_CHECK_MS`, `VaultState`,
`VaultStatus`), and see `lib.rs` for when your functions are called.

## 1. Quitting (`quit.rs`)

- One pure state machine for every way to quit, with time and effects passed in so tests need no
  AppKit: `Idle` → `Flushing { token, deadline }` → reply → `Idle` again. Going back to `Idle` right
  after the reply matters: another app can cancel a logout, and the next Cmd+Q must save again.
- `install` runs in `setup` on the main thread. tao's delegate class (`TaoAppDelegateParent`, see
  `$CARGO_HOME/registry/src/*/tao-0.38.0/src/platform_impl/macos/app_delegate.rs`) has no
  `applicationShouldTerminate:`. Add it to the class of `NSApp.delegate` with
  `objc2::ffi::class_addMethod` (type encoding for an `NSUInteger` return and one object argument),
  only when the delegate does not respond to it yet. AppKit reads what a delegate responds to when it
  is set, so then set the same delegate again. The function is `extern "C-unwind"`, main thread only, never panics.
- `applicationShouldTerminate:` returns `NSTerminateLater` and starts the flush; a second call
  while flushing returns `NSTerminateLater` and starts nothing. When the flush ends, call
  `replyToApplicationShouldTerminate(true)` exactly once, on the main thread
  (`app.run_on_main_thread`). Look up whether the main-thread queue tao uses is served in
  `NSModalPanelRunLoopMode` (its sources are in the common modes) and say what you found.
- The flush emits `flush-before-quit` with a new token to the main window, then waits for
  `quit_flushed(token)` or `QUIT_FLUSH_TIMEOUT_MS`, on a thread or task that is not the main thread.
  Wrong or old tokens do nothing and are not an error. With no window there is nothing to wait for.
  A hidden window (Phase 3.5: closing hides it) still has unsaved text: flush it too.
- The menu bar item's Quit calls `NSApp.terminate(None)` on the main thread instead of
  `app.exit(0)`, so it takes the same path. Put that in `quit.rs` as `request(app)`.
- `exit_requested`: with a code, when no flush has just finished, `api.prevent_exit()` and go
  through `request`. Without a code (the last window closed after its own save) let it pass. Never
  prevent the same exit twice in a way that could keep the app alive.
- Whatever fails, quitting goes on. Log it with `eprintln!`.

## 2. Export (`export/commands.rs`, `write_export`)

- Never open an existing destination for writing, and leave it byte for byte as it was on any failure.
- Write to a new hidden sibling `.<name>.<uuid>.tmp` (`create_new`), `sync_all`, keep the mode of a
  file being replaced, then `rename` over the destination.
- `PermissionDenied` for the sibling (a protected folder): write in
  `NSFileManager.URLForDirectory(NSItemReplacementDirectory, appropriateForURL: destination, create:
  true)`, which is on the same volume, then `rename`; remove that folder afterwards.
- `PermissionDenied` again, and the destination does not exist yet: write it directly with
  `create_new`, and remove it on failure. If it exists: an error that says macOS did not allow
  replacing it and to choose another folder.
- Every failure removes its temporary file. A destination that is a symlink: replace what the
  Save panel named, never a file elsewhere (say what you chose and why).
- Tests: replaced content and mode, a read-only folder, a full-disk style write failure (inject the
  writer), the old file intact after each failure, and no leftovers.

## 3. Menu bar (`tray/`)

- The event line's time follows the Mac's 12/24-hour setting: `NSDateFormatter` with no date and
  a short time, created once per refresh. No crate. `menu_model` takes the finished formatter as an
  argument (`&dyn Fn(DateTime<Utc>) -> String`), so its tests do not depend on the Mac's setting.
- "Join & Record": when the event line is enabled and `event.join_service` is set, add an entry
  under it, `Join & Record on Zoom` / `Google Meet` / `Teams` / `Webex`, which sends
  `OutsideRequest::JoinAndStart { event_id }`. Not while recording. Ids stay unique and round-trip.

## 4. Watcher (`watcher/`) and `storage/vault_sync.rs`

- **Subfolders.** Watch recursively. A path counts when `space_of_file` gives a Space, its name does
  not start with `.`, it ends in `.md`, and it is a regular file or gone. `sync_vault_file`
  accepts files in subfolders, stores the path as `vault_dir` + Space + name, and updates
  `meetings.space` together with `vault_path` in one statement. It also corrects `space` when only
  the spelling of the folder changed. A meeting moved between folders by Finder is reported as `Moved`.
- **Folder events.** Finder reports a renamed or moved folder, not the files in it. For an event whose
  path is, or was, a visible folder below the vault: send `VaultSignal::FoldersChanged` (once per
  batch), check the known meetings whose file was below that path, and, if the folder exists,
  look below it (only there) for the ones that are missing. Moving `Clients/` to `Customers/`
  gives two events; both halves in one batch must end as `Moved` for every meeting in it.
- **The whole vault is walked only** at start, when the folder comes back, and on `need_rescan`,
  and only while a known meeting file is missing. At most `SPACE_MAX_DEPTH` levels, no hidden
  folders, no symlinks, and never opening a file with `SF_DATALESS` in `st_flags` (it is only in
  iCloud; opening it downloads it). A vault with 30,000 notes must stay cheap: the existing 4 KiB
  head check stays, and an ordinary note that changes costs no walk.
- **A vault that goes away.** Check the folder every `VAULT_CHECK_MS` and when an event names it:
  gone, not a folder, or another device or inode. Then drop the stream, send
  `VaultSignal::Status(Missing)` once, and check again every `VAULT_CHECK_MS`. Back: start the
  new stream first, reconcile fully, then send `Status(Watching)`. A folder missing when the app
  starts takes the same path: `retarget` no longer returns an error for it. While it is missing,
  no meeting is reported `Missing` and nothing is written.
- `VaultWatch::status()` reports `Unset`, `Watching` or `Missing`.
- `retarget`, `stop` and dropping stay prompt (under 2 s) in every state, the wait included. Read
  the comments about `FsEventWatcher::stop` and locks in `watcher/mod.rs` first.
- The watcher still never embeds and never deletes a row.
- Tests with real FSEvents in temporary folders: an edit in `Clients/Acme/` arrives, a file moved
  between folders is `Moved` with the new `space`, a renamed folder keeps all its meetings, a symlinked
  folder and a hidden folder are ignored, the vault renamed away and back (status, no `Missing`, edits
  made meanwhile arrive), missing at start, stop while missing. Put the check interval in a
  field so tests can use a short one. Keep every existing test passing; change one only if it
  asserted that subfolders are ignored, and say so.

## Checks

`cargo fmt --check`, `cargo clippy --all-targets` (no warnings), `cargo test`, all in `src-tauri`
with `CARGO_BUILD_JOBS=2`. Then report as `COMMON.md` says, including what only a real Mac session
can show (Cmd+Q, the Dock, logging out, a protected folder).
