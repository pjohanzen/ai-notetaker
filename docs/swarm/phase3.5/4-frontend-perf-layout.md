# Phase 3.5, worker 4: frontend-perf-layout

**You own:** `src/components/`, `src/stores/`, `src/hooks/`, `src/lib/`, and `vite.config.ts` (only
if a chunk setting is truly needed; no plugins). Nothing else. `src/types/ipc.ts`, `src/styles.css`,
`src/main.tsx`, `index.html`, `package.json`, `package-lock.json`, everything in `src-tauri/` and
`docs/` are read-only. Read `docs/swarm/COMMON.md`, then `src/types/ipc.ts` (the "Phase 3.5"
section: every type, command and event you need is there), then `docs/swarm/phase3.5/PLAN.md`
("Frontend plan", "Edge cases").

The backend for this phase is merged before you start. If something there looks wrong or missing,
report it; never fake it in the UI. **No new npm packages.** No mock or sample data in app code;
tests mock `invoke` the way the existing tests do.

## Targets

- The entry script (`dist/assets/index-*.js`, the one `index.html` loads) **under 115 kB gzip**.
  It is 519.90 kB raw / 148.28 kB gzip today, all in one chunk. Report every chunk's raw and gzip
  size from `npm run build`.
- At a window 820 px wide: the meeting title readable, all four note tabs visible, Co-Pilot open
  while recording, light and dark. At 1180 px and wider nothing changes from today.

## How this app writes these regions (the checklist; follow it)

Everything in the Phase 2 table (`docs/swarm/phase2/5-phase2-ui.md`) and the Phase 3 table
(`docs/swarm/phase3/5-phase3-ui.md`) still holds. These lines are for what Phase 3.5 adds.

Read 2026-12-24 from the app's 30 components in `src/components` (one app, one flat folder). No
single page is the reference; each line names the region it follows.

- [ ] **An app-wide notice** is one more line in `InlineStatusBar`, under the top bar: a `div` in
      `flex items-center justify-between gap-3 py-0.5`, the words in a `span` (`min-w-0 truncate`),
      the actions in a `shrink-0` group. Never a toast, never a second bar. It follows the shared
      piece: 6 of 6 notices are lines there (search `py-0.5` in `InlineStatusBar.tsx`).
- [ ] **A notice's buttons** use the file's `SMALL_BUTTON` constant, which hovers `bg-raised`
      because the bar is `bg-rail`. Dismiss is the bare text button
      `rounded-control px-1.5 py-0.5 text-muted hover:text-ink`. Counts: 4 of 4 bordered actions
      hover `bg-raised` (2 through the constant, 2 hand-written; use the constant), and 4 of 4
      Dismiss buttons are bare.
- [ ] **A notice's tone**:
  - a line that asks for a decision is `text-ink`, as `ReadyBriefLine` (1 of 1);
  - information is `text-muted` with `role="status"` (4 of 4);
  - an error is `text-record` with `role="alert"` (1 of 1).

  Both new banners ask for a decision, so they are `text-ink` with `role="status"`.
- [ ] **A Settings section** is `fieldset className="space-y-2 border-t border-line pt-4"` with
      `legend className="pr-2 text-sm font-medium text-ink"`. That is the majority in the General
      tab: 3 of 4 fieldsets use `space-y-2`. The code wins over the older table's `space-y-3`.
- [ ] **A yes/no setting** is a native `input type="checkbox"` inside its `label`
      (`flex items-center gap-2 text-sm text-ink`), with help text below in `text-xs text-muted`
      (4 of 4 checkboxes in Settings). A setting that cannot apply is a native `disabled` input,
      with the reason in its help text. That part is new here; nothing in Settings does it yet.
- [ ] **A select in Settings** is
      `w-full rounded-control border border-line bg-paper px-2 py-1 text-sm text-ink`, with
      `label htmlFor` above it in `block text-xs font-medium text-ink`, both inside `space-y-1`
      (2 of 2 Settings selects, `SettingsAiTab`).
- [ ] **Saving a setting** goes through the dialog's one form and its one "Save settings". A
      failure shows in the dialog's existing `role="alert"` line, for example when another app has
      the shortcut.
- [ ] **The copy choices** are a new shared `src/components/CopyMenu.tsx`, used by Enhanced notes
      and by Markdown recipe outputs.
  - It is two adjoining small buttons, **Copy** and **More**. More carries `aria-expanded`,
    `aria-controls` and `aria-label="More copy options"`.
  - The choices open **inline under the row, never floating**. Both choice panels the app has open
    inline (the webhook picker in `RecipesTab` and `SpeakerPicker`): 2 of 2.
  - Each choice row is written like `SpeakerPicker`'s:
    `block w-full rounded-control px-2 py-1 text-left text-xs text-ink hover:bg-rail`.
  - Escape closes the choices and puts focus back on More. Choosing one closes them.
  - Decided under the overnight protocol: the request names the control and both places.
- [ ] **Copy feedback**:
  - on success the button reads "Copied" for 2 s, plus `announce("Copied")`;
  - on failure, `formatAppError(error, "Could not copy")` appears in `role="alert"` `text-record`.

  Counts: 3 of 3 copy buttons (`RecipesTab`, `SettingsIntegrationsTab` ×2). The copy goes through
  `api.copyNote`, not `copyToClipboard`, because only the backend can put HTML on the pasteboard.
- [ ] **Narrow widths** use one breakpoint, Tailwind's default `lg` (64rem). `styles.css` does not
      override it, and no component uses a breakpoint today (0 of 30). That makes it a level-7
      choice: the window's `minWidth` is 820 and its default width 1180. Below `lg`:
  - sidebar `w-52 lg:w-60`;
  - Memory and Co-Pilot `w-64 lg:w-80`;
  - Transcript `w-64 lg:w-72`;
  - the five content holders that write `px-16` → `px-6 lg:px-16`;
  - the note tablist → `gap-3 pl-6 lg:gap-4 lg:pl-17`. `pl-17` is the theme's 68 px: the editor's
    `w-16` timestamp gutter plus its `pl-1`. Leave the editor's own gutter and footer as they are.

  Every width is on the 0.25rem spacing scale; `w-52`, `w-64` and `px-6` are new here.
- [ ] **The top bar** never squeezes the title.
  - The `header` gets `flex-wrap`.
  - The title block gets `min-w-40 flex-1`, so it keeps at least 160 px, and the button group
    moves to its own row when it does not fit.
  - The buttons and their words stay as they are.
  - This is the position the task changes, so no convention applies.
- [ ] **Lazy-load fallbacks** keep the size of what they stand for:
  - a rail: the same `aside` holder with its `h-9` header and `h2`, and an empty body;
  - a tab panel: the same `flex min-h-0 flex-1` holder, empty;
  - a dialog: `null`.

  No spinners and no "Loading…" flash. Spinners: 0 in 30 files. Colours and dark mode come only
  from the tokens (`dark:` variants: 0 in the project).
- [ ] **Not copied:**
  - `InlineStatusBar`'s hand-written "Open Settings" classes: use `SMALL_BUTTON`;
  - `RecipesTab`'s `copiedRunId` state: `CopyMenu` keeps its own;
  - the `pl-[68px]` literal: use `pl-17`;
  - `EnhancedNotes`' `text-[18px]` literal, for any new text.

New words a person reads are new copy. Use the strings given below, keep anything else as short
and plain as today's strings, and list every new string in your report.

## What to build

### 1. Code splitting (entry under 115 kB gzip)

- Load these with `React.lazy` behind `Suspense`:
  - `SettingsDialog`, and inside it each Settings tab;
  - `EnhancedNotes`, `CommitmentsTab`, `RecipesTab`, `MeetingBriefView`;
  - `MemoryPanel`, `CopilotPanel`;
  - `PermissionDialog`, `ConfirmDialog`.

  They are named exports, so wrap them:
  `lazy(() => import("./X").then((m) => ({ default: m.X })))`. Keep every named export: tests
  import them directly. Put the lazy wrappers and their fallbacks in one file of your choice under
  `src/components/`, so `AppShell` stays readable.
- `marked` and `dompurify` (about 21 and 13 kB gzip) must leave the entry.
  - Today `CopilotPanel` imports only `formatMemoryCitationLabel` from `lib/citations.ts`, and that
    import pulls both libraries in.
  - Move every helper that needs neither library into a new `src/lib/citationLabels.ts`: the label
    code, `CITATION_RE` and anything else pure. Re-export them from `citations.ts` so existing
    imports and tests keep working.
  - Make sure nothing eager imports `citations.ts`. Check with `npm run build`: no entry chunk may
    contain `DOMPurify` or `marked`.
- Nothing that runs at startup may wait on a lazy chunk. Opening a lazy part must keep today's
  behaviour, including focus going into a dialog.
- Existing tests that open Settings, a dialog or a lazy tab will need `await screen.findBy…`.
  Update them; never delete or weaken an assertion.

### 2. Layout at 820 px

- Make the class changes in the checklist, then check the result at 820, 1024 and 1280 px, light
  and dark:
  - the title readable;
  - all four tabs visible, or the strip scrolls without clipping a tab in half;
  - the Co-Pilot rail open while recording.
- The Settings dialog is already `max-w-lg`: check its tab row fits at 820 px.

### 3. Settings → General

Two new fieldsets after "Co-Pilot". Their values come from and go to `Settings` through the
dialog's one form. Add the four fields to `SettingsDialog`'s state, defaults and save.

- **Menu bar**
  - Checkbox "Show in the menu bar" (`tray_enabled`).
  - Checkbox "Keep running in the menu bar when the window closes" (`keep_running_in_tray`). It is
    disabled while the first box is off.
  - Help text: "Quit from the menu bar item to stop the app."
- **Meeting detection**
  - Checkbox "Suggest recording when a meeting starts" (`meeting_detection_enabled`).
  - Help text: "Notices when another app starts using the microphone. Never records by itself, and
    nothing is sent anywhere."
  - Select "Start or stop recording from anywhere" (`global_hotkey`): "Off" (`null`), then
    `HOTKEY_PRESET_LABELS` in their order.
  - Help text: "Works without Accessibility access."

### 4. Copy and export

- **Enhanced notes:** a toolbar row above the article, inside the scrolling holder and with its
  padding. It holds `CopyMenu` with `source = { kind: "enhanced" }`. It appears only when enhanced
  notes exist.
- **Recipe outputs:** for a Markdown run, `CopyMenu` with
  `{ kind: "recipe_run", run_id }` replaces today's "Copy Markdown" button. Text and JSON runs keep
  today's copy button.
- **Copy** → `api.copyNote(meetingId, source, "rich")`. It copies HTML plus plain text, without
  `[MM:SS]` citations, for Docs, Slack or Notion. Its `title` is
  "Copy for Google Docs, Slack or Notion".
- **More** → the choices:
  - "Copy Markdown" → `api.copyNote(…, "markdown")`, which keeps the citations;
  - "Export .md file…" → `api.exportNote(meetingId, source)`.
    - On a path: a `role="status"` line in `text-xs text-muted`, "Saved <file name>", the last
      part of the path.
    - On `null` (cancelled): nothing.
- Every action is disabled while one is running. Never write the clipboard from the web view for
  these.

### 5. Meeting detected banner

- **State:** a new `src/stores/detectStore.ts` holds `detection: MeetingDetection | null`.
  - On bootstrap, load `api.meetingDetection()`.
  - `meeting-detected` sets it.
  - `meeting-detection-cleared` clears it when the `id` matches.
- **The line in `InlineStatusBar`:**
  - It reads "Meeting in progress" followed by ": <event title>" when there is an event,
    otherwise " in <app name>" when there is one.
  - Buttons:
    - "Start recording" → `startRecording(null, detection.event?.id ?? null)`;
    - "Snooze 30 min" → `api.snoozeMeetingDetection(id)`;
    - "Dismiss" → `api.dismissMeetingDetection(id)`.
  - Hide the line while a recording runs. Clear the line locally once the command succeeds; on
    failure, show `noticeError`.
- **Never** focus the window, request attention, play a sound or move focus into the banner.

### 6. Outside edits: "File changed on disk"

- **The base for saves.** Keep `savedRawNotes` in `appStore`: the raw notes as last loaded or last
  saved. Every save passes it as `api.saveRawNotes(id, raw, anchors, savedRawNotes)`, and a save
  that succeeds sets it to the text just saved. The backend compares that base with the file and
  rejects the save with kind `"conflict"` when another app changed the raw notes.
- **On `vault-meeting-updated`:**
  - Upsert `meeting` into the meeting list, so the sidebar title follows.
  - For the open meeting:
    - `title_changed` → update `activeMeeting`.
    - `enhanced_changed` → re-read with `getMeeting` and replace `enhancedNotes`.
    - `raw_changed` with no unsaved edits → re-read and replace the raw notes, anchors and
      `savedRawNotes` silently. Keep the tab and the scroll position.
    - `raw_changed` with unsaved edits, or a save rejected with `"conflict"` → open the banner.
    - `change === "missing"` → `noticeError`: "This meeting's file was moved or deleted outside
      the app."
- **The banner** is a line in `InlineStatusBar` that reads "This meeting's notes were changed in
  another app." (the string `errors.ts` already uses). Its buttons:
  - "Reload" → re-read the meeting; take its raw notes, anchors and `savedRawNotes`; drop the
    unsaved edits.
  - "Keep mine" → save the current text with base `null`, then close the banner.
- **While the banner is open:**
  - autosave waits;
  - `flushRawNotes` saves nothing and returns `false`;
  - opening another meeting, starting a recording or enhancing stops with `noticeError`: "Choose
    Reload or Keep mine first."

  Unsaved text is never dropped without the person choosing Reload.

### 7. Recording started or stopped from the menu bar or the shortcut

On `recording-changed-outside`:

- With `error`:
  - `microphone_denied` or `system_audio_denied` → the same `PermissionDialog` that
    `startRecording` opens;
  - anything else → `noticeError` through `formatAppError(error, "Could not start recording")`.
- With a started `meeting`, the same as a start from the top bar:
  1. save the open meeting's unsaved notes first, to that meeting;
  2. then open the new meeting, as `startRecording` does after its `api.startRecording` call. Put
     the shared part in one function; don't copy it.
- With a stop: refresh the meeting list and the open meeting, as the top bar's Stop does.
- `recording-state` events keep driving `recordingStore` as today.

### 8. Closing the window (must fix)

`useBackendEvents` registers `onCloseRequested`. Its `allowClose` flag is set once and never reset.

There is a worse problem. Tauri 2.13's JS wrapper **destroys the window** whenever the handler does
not call `event.preventDefault()`. See `node_modules/@tauri-apps/api/window.js`, `onCloseRequested`:
`if (!evt.isPreventDefault()) await this.destroy()`.

The Rust side hides the window when "keep running in the menu bar" is on. If JS then destroys it,
the app quits instead of staying in the menu bar. So:

- **When `settings.tray_enabled && settings.keep_running_in_tray`:**
  - always call `event.preventDefault()` first;
  - then flush unsaved notes (`await flushRawNotes()`);
  - never call `close()` or `destroy()`. Rust hides the window.
- **Otherwise:** keep today's behaviour. Flush when there are unsaved notes, then close. Reset
  `allowClose` to `false` after the close call returns, so a later close flushes again.
- Test both paths with the window API mocked.

## Tests

Vitest, with `invoke` and the Tauri event and window APIs mocked as the existing tests do. Extend
the existing tests; never delete one. Cover:

- Lazy parts render and keep their behaviour:
  - Settings opens, switches tabs and saves the four new fields;
  - a delete still confirms through `ConfirmDialog`;
  - a citation click in Enhanced notes still plays.
- Settings General:
  - the keep-running box is disabled while the menu bar box is off;
  - the hotkey select sends `null` for Off and the preset otherwise;
  - a save error shows in the alert line.
- `CopyMenu`:
  - Copy sends `rich`, Copy Markdown sends `markdown`, export shows "Saved <name>", and a cancelled
    export shows nothing;
  - a failure shows the alert;
  - Escape closes and returns focus;
  - recipe text and JSON runs keep their old button.
- Detection: load on bootstrap; a detected event shows the line with the event title or the app
  name; Start passes the event id; Snooze and Dismiss call their commands and hide the line; a
  cleared event with another id changes nothing; the line is hidden while recording.
- Outside edits:
  - not dirty → silent reload;
  - dirty → the banner, autosave waits and flush returns false;
  - Reload replaces the text; Keep mine saves with base `null`;
  - a `"conflict"` rejection opens the banner;
  - `savedRawNotes` moves forward after each save;
  - switching meetings while the banner is open is refused;
  - `missing` shows its notice;
  - a title change updates the top bar.
- Outside recording: unsaved notes of the open meeting are saved to that meeting before the new
  one opens; `microphone_denied` opens the permission dialog.
- Closing the window:
  - with keep-running, `preventDefault` is called and the window is never closed or destroyed;
  - without it, a dirty close flushes and closes, and a second dirty close flushes again.

## Checks and report

`source scripts/env.sh`, then `npm run typecheck`, `npm test`, `npm run build`.

Report:

- the commit hash;
- the files changed;
- the real check output and the full chunk list with raw and gzip sizes;
- the entry chunk's gzip size;
- every new user-facing string;
- what you could not check by eye.

A screenshot pass at 820 and 1280 px runs after you, by another worker.
