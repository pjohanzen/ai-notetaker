# Phase 4, worker 5: phase4-frontend

**You own:** `src/components/`, `src/stores/`, `src/hooks/`, `src/lib/`. Nothing else.
`src/types/ipc.ts`, `src/styles.css`, `src/main.tsx`, `index.html`, `vite.config.ts`, `package.json`,
`package-lock.json`, everything in `src-tauri/` and `docs/` are read-only. Read
`docs/swarm/COMMON.md`, then `src/types/ipc.ts` (every type, command and event you need is there; the
Phase 4 parts are commented), then `docs/swarm/phase4/PLAN.md`.

The backend is being built by four other workers at the same time, so in your worktree many commands still
return `not_implemented`. Their names, arguments and results in `ipc.ts` are final: build against those. If
something there looks wrong or missing, report it; never fake it in the UI. **No new npm packages.** No mock or sample data in app code; tests
mock `invoke` the way the existing tests do.

## Targets

- The entry script (the `dist/assets/index-*.js` that `index.html` loads) stays **under 115 kB gzip**.
  It was 100.03 kB. Aim for 106 kB or less: only what the first screen needs goes in it. New dialogs,
  the Settings parts and the provenance code are in lazy chunks.
- Nothing eager may import `lib/citations.ts` (it pulls in `marked` and `dompurify`).
- Good at 820 px and at 1280 px, light and dark.

## How this app writes these regions (the checklist; follow it)

Everything in the Phase 2 table (`docs/swarm/phase2/5-phase2-ui.md`), the Phase 3 table
(`docs/swarm/phase3/5-phase3-ui.md`) and the Phase 3.5 checklist
(`docs/swarm/phase3.5/4-frontend-perf-layout.md`) still holds. Read all three first. These lines are for
what Phase 4 adds. Read 2026-12-24 from the 38 components in `src/components`.

- [ ] **A new dialog** is `Dialog` in its own lazy chunk (`lazy.tsx`, fallback `null`), opened by a field in
      `appStore`, as all 3 dialogs are. Its buttons sit in `mt-5 flex justify-end gap-2`: Cancel in
      `rounded-control border border-line bg-paper px-3 py-1.5 text-sm text-ink hover:bg-rail`, then the
      main button (`ConfirmDialog`).
- [ ] **A select** has the field classes with a real `<label htmlFor>`, or an `sr-only` label where the
      place says what it is. In Settings: `w-full rounded-control border border-line bg-paper px-2 py-1
      text-sm text-ink` (3 of 3). In a narrow rail or row: the same with `text-xs` (2 of 2).
- [ ] **An on/off control outside Settings** is a `button role="switch"` with "On" or "Off" written in it,
      as Local-Only in `TopBar` (1 of 1). Inside Settings it is a native checkbox (4 of 4).
- [ ] **A list in Settings that is edited in place** follows People in `SettingsPeopleTab`: `ul
      space-y-2`, each `li` in `rounded-control border border-line bg-paper p-3`, small row buttons, an inline
      form with Save and Cancel, Enter saves and Escape cancels. Such lists save at once and not through
      "Save settings" (People, webhooks). Say so in the help text.
- [ ] **An app-wide notice** is one more line in `InlineStatusBar`: `text-muted` with `role="status"` for
      information, `text-ink` when it asks for a decision, `text-record` with `role="alert"` for an error.
      Its buttons use `SMALL_BUTTON`; Dismiss is the bare text button.
- [ ] **Copying plain text** goes through `lib/clipboard.ts`. The button reads "Copied" for 2 s and
      `announce("Copied")` runs. A failure shows in `role="alert"`, or as `noticeError` where the place has no
      room (the top bar).
- [ ] **A second action on a row that is one big button** is a sibling of that button, never inside it, as
      Delete in `Sidebar`.
- [ ] **`me` and `others` colours** are for the audio tracks only. Provenance uses `ink` and `muted`, never
      those two.
- [ ] **Late answers** are dropped with a sequence number, as `selectMeeting`. Stores reset in
      `resetForTests`.

New words a person reads are new copy: use the strings given here, keep others as short and plain, and
list every new string in your report.

## What to build

### 1. Quit without losing text (startup code, small)

On `flush-before-quit`: save the open meeting's unsaved notes with `flushRawNotes()` until nothing is
unsaved (typing can go on during a save; stop as soon as a save fails), then call
`api.quitFlushed(token)`. **Always** call it, exactly once per token, also when a save fails, throws or
there is nothing to save. Nothing may open a dialog here. Rust stops waiting after 1.5 s.

Text that still is not saved then, because the "changed in another app" banner is open or because the save
failed, goes to `api.saveNotesCopy(id, rawNotes)` before the acknowledgement: a new file beside the
meeting's, so nothing is lost and nothing is overwritten. Only here, never on closing the window (that asks,
as today). A failure of the copy is ignored: there is no one left to tell.

### 2. Spaces

**Store:** `src/stores/spacesStore.ts`: `spaces`, `filter: string | null` (`null` = all meetings, `""` =
General), `load`, `create`, `rename`, `remove`, `setDefaultRecipe`, `move`. Load after bootstrap without
blocking it, on `spaces-changed`, and after every change made here. On `spaces-changed` and after a rename
also refresh the meetings; the open meeting's `space` must follow (take it from the refreshed list, touch
nothing else of the open meeting). When the filtered Space is gone, the filter goes back to `null`.

**`src/lib/spaces.ts`:** `inSpace(space, filter)`: everything for `null`; only `""` for `""`; for a path that
Space and the ones below it (`Clients` contains `Clients/Acme` and not `Clients2`). `spaceLabel("")` is
"General".

**Sidebar:** in the top block, under the search field, one row: a select ("Space", `sr-only` label) with
"All meetings", "General" and every Space by its path with its number of meetings, and a small button
"Spaces…" that opens the Spaces dialog. The row is hidden while there is no Space at all and only the
button "New Space" shows. The meeting list shows what `inSpace` lets through. Empty: "No meetings in this
Space yet. New recordings go here while it is selected."

- Search always covers every meeting. A hit in a Space shows that Space's path in its muted line (look the
  meeting up in the list).
- A meeting started in the window goes to the selected Space (`startRecording(title, eventId, space)`), and
  so do imports by button and by drop (`importAudio(path, space)`). `null` sends `null`. The Start button's
  `title` says "Records into <path>" when a Space is selected.
- When a meeting opens that the filter hides (started from the menu bar, or by a citation), the filter
  goes back to `null`.

**Moving:** the sidebar row's hover group becomes "Move" and "×" (both reachable by keyboard, both named for
the meeting: `aria-label="Move <title>"`). In the top bar, under the title and before the attendees, a
small text button shows the open meeting's Space ("General" or the path), `title="Move to another Space"`.
Both open `MoveMeetingDialog` (lazy): radios for "General" and every Space, the current one checked, a
last radio "New Space" with a text field for the path, and "Move". Moving saves unsaved notes first
(`flushRawNotes`; stop and say so when that fails). Not while that meeting records: the controls are
disabled with a `title` that says why. After it: update the list and the open meeting from the returned
`Meeting`, `announce("Moved to <label>")`. Errors show in the dialog.

**`SpacesDialog`** (lazy, title "Spaces", description "Each Space is a folder in your vault."): the list as
in People: path, number of meetings, "Rename" (inline), "Delete" (only offered when it holds 0 meetings;
through `ConfirmDialog`: "Deletes the empty folder. A folder that holds other files is kept."), a select
"Recipe to start with" ("None" and every recipe). Below it a form "New Space": a field with the
placeholder "Clients/Acme" and the button "Create". Errors in `role="alert"`.

**Recipes:** when a meeting opens in `RecipesTab`, preselect the default recipe of its Space when that
recipe exists; a choice the person makes stays until another meeting opens.

**Ask Memory:** a small select over the question field, label "Ask in": "All meetings", "General", every
Space. It lives in `memoryStore` (`askSpace`, starts at `null`) and is passed as `askMemory`'s fourth
argument. A question asked in one Space carries only earlier turns asked in the same one as history, and
the message shows "In <label>" under the question when it was not all meetings. "Send once" after
`cloud_blocked` repeats the same Space and the same history.

### 3. Join & Record, and the disclosure notice

- `startRecording` in `appStore` takes an options argument, `{ join?: boolean }`, and keeps it through
  "Leave without saving?". With `join`: the recording starts first, then `api.joinMeeting(eventId)`. If the
  recording does not start, the call is not opened. If opening the call fails, the recording goes on and
  `noticeError` says so.
- Only for events with a `join_service`: **"Join & Record"** as a small button under the event in
  `UpcomingSection`, as the main button of the brief ("Start meeting" becomes the other-button style beside
  it), and in `ReadyBriefLine` in place of "Start meeting". `title`: "Starts recording, then opens Zoom" (or
  "Google Meet", "Microsoft Teams", "Webex"). Disabled while something records or a start is pending.
- **Copy the notice:** `src/components/CopyNoticeButton.tsx` copies `settings.disclosure_notice`. In the top
  bar while recording ("Copy notice", `title="Copy the disclosure notice to paste into the call's chat"`)
  and in the brief ("Copy disclosure notice"). Nothing is sent or pasted by the app.

### 4. While recording: the speaker-bleed switch

In the top bar, only while recording: `role="switch"`, "Speaker bleed" with "On" or "Off", as Local-Only is
written. `title` when off: "Turn on speaker-bleed suppression (for calls without headphones)". It calls
`api.setEchoSuppression`, takes the returned settings, and goes back with `noticeError` when that fails.

With this and "Copy notice" the button group no longer fits on one line at 820 px: let the group itself
wrap (`flex-wrap justify-end`), without squeezing the title below its 160 px. At 1280 px it stays on one
line.

### 5. Who wrote what in Enhanced notes

- `appStore` gets `enhancedOrigins: LineOrigin[]`. Every place that sets `enhancedNotes` sets both from the
  same `MeetingDetail`, or empties both.
- `renderEnhancedMarkdown(markdown, origins?)` in `lib/citations.ts`: with one origin per line
  (`markdown.split("\n").length === origins.length`; otherwise render without provenance), each paragraph,
  list item, table row and quote gets the class `from-user` or `from-ai`. Count source lines through the
  tokens' `raw`; nested lists count on. A block with several lines is `from-user` only when every line that
  is not neutral is. Headings, dividers and code stay unmarked. A list item with a nested list takes its
  class from its own first line only, and the nested items keep theirs: put the class on a `span` or `p`
  around the item's own text, not on the `li`. Recipe outputs and memory answers never have it.
- Look: `from-user` is `text-ink`, `from-ai` is `text-muted`, through `ENHANCED_MARKDOWN_CLASS`. Only for
  notes with provenance; others look as today.
- So that it is not colour alone: over the article a line in `text-xs text-muted`, "Darker text keeps your
  own words. Lighter text was added from the transcript.", shown only when both kinds are there. A
  `from-user` block also gets `title="From your notes"`.
- **Nothing of this leaves the app.** The Copy menu goes through the backend, which never sees it; keep it
  that way. For Cmd+C on selected text, handle `copy` on the article: put `text/html` without `class`,
  `style`, `title` and `button` on the clipboard, and `text/plain`.

### 6. Transcribe again

- In the Transcript rail's header, a small button "Transcribe again" when the meeting is not recording or
  processing, has `audio_path`, and `audio_expires_at` is not in the past. It opens `RetranscribeDialog`
  (lazy).
- The dialog, title "Transcribe again", description "Replaces the transcript and the names given to
  speakers. Your notes, enhanced notes and commitments stay."
  - Two radios. "On this Mac": a select with the installed Whisper models; with none installed the radio is
    disabled and the help says "Download a local model in Settings first." with "Open Settings".
    "Deepgram": a text field for the model, filled from `settings.stt_model`.
  - Deepgram is disabled, with the reason in the help text, when the meeting is Local-Only ("This meeting is
    Local-Only, so its audio never leaves this Mac."), else when Local-Only mode is on ("Turn off Local-Only
    mode to use Deepgram."), else without a key ("Add a Deepgram key in Settings first."). There is no
    override of any kind.
  - "Language": "Detect automatically" and `STT_LANGUAGE_LABELS`, starting with `settings.stt_language`.
  - The main button "Transcribe again" closes the dialog and starts it.
- `appStore.retranscribe(id, options)`: remembers the id while it runs (the button reads "Transcribing…"
  and is disabled; a second one cannot start). On success, and only if that meeting is still open: take the
  segments, speakers and `meeting` from the result. **Never touch raw notes, anchors, the cursor or the
  save state.** On failure: `noticeError`, once. Its `import-progress` events also reach
  `handleImportProgress`: they must not say "Audio import…" for this meeting nor report the same failure a
  second time.

### 7. Settings

All through the dialog's one form (state, defaults, save), except the glossary.

**Transcription** (new fieldsets after "Deepgram")
- "Language": select "Spoken language": "Detect automatically" (`null`), then `STT_LANGUAGE_LABELS`. Help:
  "Used by Deepgram and by the local models. Choose one if detection picks the wrong language."
- "Calls without headphones": checkbox "Speaker-bleed suppression (no headphones)". Help: "Leaves out other
  people's voices that your microphone picks up from the speakers, so they are not transcribed as yours. The
  recording itself does not change."
- "Personal vocabulary": the glossary (`src/components/GlossaryEditor.tsx`, inside the tab's chunk). Rows
  with the term and its hint, "Edit", "Delete" (no confirmation: say what was deleted through `announce`); a
  form with "Name or term" (`GLOSSARY_TERM_MAX_CHARS`) and "What it means or how it sounds (optional)"
  (`GLOSSARY_HINT_MAX_CHARS`), button "Add". Enter adds and must not submit the settings form. Help: "Names,
  products and jargon that transcription should get right. Sent with the audio or notes to the services you
  already use, never anywhere else. Saved at once." At `GLOSSARY_MAX_TERMS` the form is disabled and says so.

**General** (new fieldsets after "Meeting detection")
- "Disclosure notice": a `textarea` (3 rows, `DISCLOSURE_NOTICE_MAX_CHARS`), label "Text to copy into a call's
  chat". Help: "Leave it empty to go back to the standard text."
- "Audio Inbox": the folder row as "Notes vault" is written (read-only field, "Choose folder"); checkbox
  "Import new audio files from this folder", disabled until a folder is chosen; select "Put them in" (General
  and every Space); checkbox "Make these meetings Local-Only" with the help "Transcribed on this Mac only.
  Needs a local model."; two radios "After importing": "Leave the file where it is" and "Move it to an
  Imported folder beside it". Help: "For Voice Memos and other recordings. Files are never deleted."
- Under it, only while the saved setting is on, the live state from `api.inboxStatus()` and `inbox-status`:
  one sentence ("Watching for new files.", "Importing…", "N files are waiting: <message>", "The folder is not
  there right now. The app keeps looking for it."), "Import N existing files" when `existing > 0`
  (`importExistingInboxFiles`), and the recent files with their state and error.

**Inbox outside Settings:** `meeting-added` puts the meeting in the list and never opens it. The status bar
gets one muted line when a file failed since the app started ("Could not import <file>: <error>", Dismiss)
or when files wait for a key or a model (message, "Open Settings"). Nothing for normal imports.

### 8. The vault folder is gone

`api.vaultStatus()` after bootstrap and `vault-status`: while `missing`, one muted status line: "Your vault
folder is not available. The app keeps looking for it; nothing is lost." No button, no dialog. It goes away
by itself on `watching`.

## Tests (Vitest, `invoke` and the Tauri event APIs mocked as today)

Extend the existing tests; never delete one or weaken an assertion. Cover:

- Quit: unsaved text is saved, then acknowledged with the same token; acknowledged when the save fails and
  when nothing is unsaved; with the banner open, or after a failed save, a copy is written first; text typed during the save is saved too; exactly one acknowledgement.
- Spaces: `inSpace` (prefix trap, General, nested); the filter; a new recording and an import go to the
  selected Space; a meeting opened from outside resets the filter; a vanished Space resets it; create,
  rename, delete, default recipe; move with unsaved notes saves first; move refused while recording; an
  error keeps the dialog open.
- Ask Memory passes the Space, history stays within a Space, and "Send once" repeats both.
- Join & Record: order of the two calls; no join when the recording fails; join failure keeps the
  recording; the button is absent without `join_service`; the choice survives "Leave without saving?".
- Copy notice: copies the saved text; failure shows.
- Speaker bleed: only while recording; failure goes back.
- Provenance: paragraphs, tight and loose lists, nested lists, tables, quotes, a list after a code block;
  length mismatch renders plain; hostile Markdown is still sanitised; the copied HTML has no `class`, no
  `title`, no `button`; recipe runs stay unmarked.
- Transcribe again: Deepgram disabled for each of the three reasons; the exact options sent; raw notes and
  unsaved state untouched; a result for a meeting no longer open changes nothing on screen; one error, once.
- Settings: every new field is in the saved object; the inbox checkbox is disabled without a folder; Enter in
  the glossary form does not submit Settings; limits.
- Vault missing and back; `meeting-added` never opens the meeting.

## Checks and report

`source scripts/env.sh`, then `npm run typecheck`, `npm test`, `npm run build`. Clone `node_modules` as
`COMMON.md` says (you need no Rust build, so do not clone `target.nosync`). Commit after each numbered part
that passes its tests. The Mac is short of memory: while you work, run only the test files you touch, with
`npx vitest run --maxWorkers=2 <file>`, and the whole suite once at the end, also with `--maxWorkers=2`. Never
leave a watcher or dev server running.

Report as `COMMON.md` says, plus: the full chunk list with raw and gzip sizes, the entry chunk's gzip size,
every new user-facing string, and what you could not check by eye. A screenshot pass at 820 and 1280 px runs
after you, by another worker.
