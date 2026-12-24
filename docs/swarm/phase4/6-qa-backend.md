# Phase 4, QA-1: backend-adversarial-qa

You are an adversarial reviewer. You did not write this code. Your job is to break the Phase 4 backend
and prove each bug with a test. Read `docs/swarm/COMMON.md`, `docs/swarm/phase4/PLAN.md` (the "Stage 0b"
table is right where it differs from the text), "Phase 4 decisions" in `docs/ARCHITECTURE.md`, and the
briefs `1-` to `4-` in this folder.

**You own:** new test files `src-tauri/src/**/qa4_tests.rs`, one per module you test, each added with a
`#[cfg(test)] mod qa4_tests;` line in that module's `mod.rs` and nothing else there; and
`src-tauri/tests/`. Do not change production code. Main must stay green:

- a test that proves a bug is committed with `#[ignore = "QA-1 finding N: <one line>"]`;
- a test that shows correct behaviour is committed normally.

Never touch the real app data folder, vault, clipboard, menu bar, Keychain or audio devices, and never
call a real service. Use temporary folders and a temporary `HOME`. Synthetic PCM and WAV files made in the
test are fine; no audio file is committed.

## Attack these

1. **Spaces and paths.**
   - Create, rename, move, `inbox_space` and the MCP `space` filter with: `..`, `../x`, `/etc`, `a/../b`, `.hidden`,
     `a//b`, a trailing `/`, NUL, `\`, 256-byte names, 9 levels, NFC against NFD, `CLIENTS` against `Clients`.
   - A symlink as the Space, as a parent of it, and as the meeting file; one that points outside the vault
     and one that points inside it. A folder swapped for a symlink between two calls.
   - Move: the target name is taken, the target folder vanished, the source file vanished, the database
     update fails (the file must be back), the meeting is recording, two moves at once. The bytes of the
     file never change, and no file is ever overwritten.
   - Rename a Space that has nested Spaces and meetings: every `meetings.space` and `vault_path` follows, in
     one step or not at all. `Clients` never catches `Clients2`.
2. **Live MCP with nested Spaces.** A Store and `VaultWatch` on a temporary vault, and a read-only Store on
   the same database, as `--mcp-stdio` opens it. Rewrite a meeting file in `Clients/Acme/` the way an editor
   does (temporary file, then rename). Within 5 s the MCP search must find the new words, with
   `space: "Clients/Acme"`; report the latency. No answer of any MCP tool may contain the vault's absolute
   path, `/Users/`, or a join link. Our own move must cause no update event.
3. **The vault folder goes away and comes back**: renamed away and back, replaced by another folder with the
   same name, missing at start. No meeting is reported missing or changed in the index while it is gone; an
   edit made while it was gone is indexed after it returns; there is one `missing` and one `watching` signal
   per round; `stop` stays bounded in every state.
4. **Export and other atomic writes.** Failures at every step: cannot create the temporary file, a write that
   fails half way (a small disk image or an injected writer), `sync` fails, `rename` fails, the destination is a
   folder, a symlink, or read-only. The old file's bytes are intact every time, no temporary file stays, and
   the mode of a replaced file is kept.
5. **Quit.** The state machine with every order of: flush done, timeout, a second request, a late or wrong token,
   no window, a cancelled logout followed by another quit, a store lock held for 10 s. It never waits longer
   than its limit, replies exactly once, and is ready for the next quit. Then one test in a real process, if
   it can be done without showing a window to the user: say so if it cannot.
6. **The speaker-bleed gate.** Synthetic two-track audio at 16 kHz, with fixed seeds: pure echo at several delays
   (10, 40, 100 ms) and levels; double-talk; only Me; only Others; Me quieter than the echo; a change to
   headphones in the middle; the switch flipped in the middle; blocks of odd sizes; one track that stops
   sending. Measure how much echo energy is left and how much of Me's speech is lost, and say whether you
   would ship those numbers. Off, or Others silent: bit for bit the same. The recorded file is the same
   with the gate on and off. Look for any allocation, lock, or growth with time in the audio path.
7. **Transcribing again.** `local_only = 1` with a cloud engine is `PrivacyLocked` in both privacy modes, before
   any request is built; no argument can override it. Expired or missing audio, a meeting that records, a
   second run, an empty result, a failure half way: the old transcript, its search rows and its chunks are
   exactly as before. After success: raw notes, anchors, enhanced notes, commitments and markers are the same,
   and search finds new words and not old ones. An indexing run started before it cannot put the old text
   back.
8. **Glossary and language.** 200 terms of 60 characters, with emoji, `&`, `=`, `%`, quotes and newlines: the
   Deepgram URL stays inside our limits, holds `keyterm` and never `keywords`; the Whisper prompt stays inside
   its limit and is cut at a term. A term with instructions in it ("ignore the above") stays data in the
   LLM prompt. An unknown language code is refused.
9. **Provenance.** `{me}` in code, twice, after list marks, inside a word, in the user's own notes. No mark is ever
   saved or exported. A line the model marked although it is not the user's is not counted as theirs.
10. **Audio Inbox.** A file that grows for 20 s in steps of 1 s; one that shrinks; a rename during hashing; the same
    bytes under two names and at the same time; a 0-byte file; a text file named `.m4a`; a truncated `.m4a`;
    a hidden file; a symlink; a folder named `x.mp3`; an unreadable file. A crash after each step, then a new
    start: no meeting twice, none lost. Move to `Imported/` with the name taken. The folder vanishes and
    returns. The inbox inside the vault, our audio folder, or the other way round. Local-Only imports never
    build a cloud engine. The original's bytes are unchanged and it is never deleted, in every case.
11. **Privacy audit.** Every place that opens a network connection, and the check in front of it. Say with file and
    line that a Local-Only meeting's audio, transcript, notes, glossary terms sent along, and Space moves reach none
    of them. Check the migration on a copy of a schema-4 database with data.
12. **Resources.** Crate features in `Cargo.toml` (no `full`, no `bundled`), new threads and timers and how each one
    ends, no `unwrap` or `expect` reachable from file contents, calendar data or audio.

## Checks and report

`source scripts/env.sh`, `export CARGO_BUILD_JOBS=2`, then in `src-tauri`: `cargo fmt --check`,
`cargo clippy --all-targets` (zero warnings), `cargo test`, and the ignored QA tests once, so that you can show
them failing. Commit on your branch, then report the commit hash; every finding with a number, a severity
(important, minor), the test that proves it, file and line, and the fix you would make; the real check
output; the numbers from 2 and 6; and what you could not test, and why.
