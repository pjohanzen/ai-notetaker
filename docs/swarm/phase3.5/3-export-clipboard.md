# W3 export-clipboard: rich copy and Markdown export

Read `docs/swarm/COMMON.md` first, then `docs/swarm/phase3.5/PLAN.md` ("Copy rules" and the
Stage 0b table), `docs/ARCHITECTURE.md` ("Phase 3.5 decisions"), and the stubs you fill in.

## Scope

You own `src-tauri/src/export/`, and nothing else. Add files there freely. Keep the two command
signatures in `export/commands.rs` exactly as they are (you may drop the two placeholder items
that only name the crates once you use them).

Read-only, and what you use from them:
- `src-tauri/src/contracts.rs`: `NoteSource` (`Enhanced`, `Raw`, `RecipeRun { run_id }`),
  `CopyFormat` (`Rich`, `Markdown`), `AppError`, `RecipeRun`.
- `src-tauri/src/commands.rs`: `AppState` (`store`), `blocking(...)` for blocking work.
- `src-tauri/src/storage/`: `Store::meeting(id)` (`raw_notes`, `enhanced_notes`,
  `meeting.title`), `Store::recipe_run(id)`, `storage::safe_file_stem(title)`.
- `src/lib/citations.ts`: what a citation is in the UI. `[MM:SS]`: two or more minute digits,
  seconds 00 to 59; never inside code.
- Crate sources under `$CARGO_HOME/registry/src/*/`: `pulldown-cmark-0.13.6` (no `html` feature:
  write the HTML yourself), `objc2-app-kit-0.3.2` (`NSPasteboard`), `tauri-plugin-dialog-2.9.0`
  (`DialogExt`, `FileDialogBuilder::{set_file_name, add_filter, blocking_save_file}`).

## What to build

- **Markdown to HTML**: walk `pulldown_cmark::Parser` events (options: tables, strikethrough,
  task lists; nothing else) through `TextMergeStream`, and write the HTML yourself:
  - Tags: `h1` to `h6`, `p`, `ul`, `ol` (with `start` when not 1), `li`, `blockquote`, `pre`,
    `code`, `strong`, `em`, `del`, `a`, `hr`, `br`, `table`, `thead`, `tbody`, `tr`, `th`, `td`.
    No `style`, `class`, `id` or `align` attribute, ever: a table's alignment is dropped and a
    code block's language is dropped.
  - `Event::Html` and `Event::InlineHtml` become escaped text. All text and attribute values are
    escaped (`&`, `<`, `>`, `"`, `'`).
  - Links keep `href` only for `http:`, `https:` and `mailto:` (scheme matched without case,
    after trimming; control characters and whitespace inside the scheme reject it). Any other link
    becomes its text. Images become their alt text.
  - Task list items start with `☐ ` or `☑ ` as text, not an `<input>`.
  - Prefix the fragment with `<meta charset="utf-8">`.
- **Plain text**, from the same events: headings and paragraphs as lines with a blank line
  between blocks, list items as `- ` or `1. ` with two spaces per nesting level, emphasis markers
  removed, a link as `text (url)` when the URL differs from the text, code as written, tables as
  tab-separated rows.
- **Citation stripping**, used for `CopyFormat::Rich` only: remove `[MM:SS]` citations from text
  outside inline code and code blocks, with the horizontal whitespace before each (after one at
  the start of a line, the whitespace after it); then no space is left before `.`, `,`, `;`, `:`,
  `!`, `?` or `)`, and no doubled spaces. A list item, paragraph or table cell left with nothing
  but whitespace disappears. `[12:60]`, `[1:23]` and `[[3]]` are not citations.
- **Pasteboard** (`objc2-app-kit`): `NSPasteboard::generalPasteboard()`, one `clearContents()`,
  then `setString:forType:` with `NSPasteboardTypeHTML` and `NSPasteboardTypeString` for Rich, or
  only `NSPasteboardTypeString` for Markdown. If any call returns false, return
  `AppError::Storage("macOS did not accept the copy. Try again.")`; never report a copy that did
  not happen. Do the AppKit work on the main thread: `app.run_on_main_thread`, and wait for the
  result on a channel from the async command (never from the main thread). Write the writer as a
  function over any `&NSPasteboard`, so tests can use a private one.
- **`copy_note`**: read the text from the Store (not the UI), release the lock, convert, write.
  `Enhanced` with no enhanced notes: `NotFound("This meeting has no enhanced notes yet.")`. Blank
  raw notes: `InvalidInput("There are no notes to copy.")`. A recipe run of another meeting:
  `NotFound`.
- **`export_note`**: the same text with citations, as Markdown with a trailing newline. File name
  `<safe_file_stem(title)> - Enhanced Notes.md`, `- My Notes.md`, or `- <recipe name>.md`, the
  whole stem sanitized once more with `safe_file_stem`. Open the Save panel with the
  dialog plugin's `blocking_save_file()` inside `commands::blocking` (it blocks its thread until the
  panel closes, so never on the main thread and never holding the Store lock), with that file name
  and a `Markdown` filter for `md`. Cancelled: `Ok(None)`. Otherwise write straight to that path
  and return its file name. No temporary file beside it: the panel grants that one path, and a
  second file in Documents or Desktop could raise a folder permission prompt. The web view never
  names a path.

## Tests (required)

- XSS and escaping: `<script>`, `<img src=x onerror=...>`, an HTML block, inline HTML,
  `[x](javascript:alert(1))` in mixed case and with leading spaces or control characters,
  `data:` and `vbscript:` links, an autolink `<javascript:...>`, a quote in an `href`, an image
  with a `javascript:` source. The output never contains `<script`, `onerror`, `javascript:`,
  `style=`, `class=` or `id=`.
- A table with alignment and a fenced code block with a language: no attributes in the output.
- Headings, bold, italics, strikethrough, links, nested bullet and numbered lists, task lists,
  blockquote: the expected HTML and plain text.
- Citations: one at the end of a sentence before a period, at the start of a line, several in a
  row, `[99:59]` and `[123:45]` removed, `[12:60]`, `[1:23]` and `[[3]]` kept, inside inline code
  and a fenced block kept, a bullet holding only a citation removed, nested lists intact.
- `CopyFormat::Markdown` text equals the saved Markdown, citations included.
- The pasteboard writer on `NSPasteboard::pasteboardWithUniqueName()`: both types read back
  equal; `clearContents()` it at the end (`releaseGlobally` is not in the 0.3.2 bindings). Tests
  never touch the general pasteboard: it is the user's clipboard.
- Note lookup against a temporary `Store` (see `storage/tests.rs`'s `TestEnv`): enhanced missing,
  blank raw notes, a recipe run of another meeting. File names from awkward titles.

## Checks

In your worktree: `source scripts/env.sh`, `export CARGO_BUILD_JOBS=2`, then in `src-tauri`:
`cargo fmt --check`, `cargo clippy --all-targets` (no warnings), `cargo test`. Then report as
`docs/swarm/COMMON.md` says, including what you could not verify (pasting into a real Google Doc,
Slack or Notion; the Save panel).
