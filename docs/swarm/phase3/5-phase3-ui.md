# Phase 3, worker 5: phase3-ui

**You own:** `src/components/`, `src/stores/`, `src/hooks/`, `src/lib/`. Nothing else.
`src/types/ipc.ts`, `src/styles.css`, `src/main.tsx`, `index.html`, `package.json`,
`package-lock.json`, everything in `src-tauri/` and `docs/` are read-only. Read `ipc.ts` first:
every command, type, constant and event you need is already there. Read `docs/swarm/COMMON.md`.

The backend is finished and merged. If something looks wrong or missing there, report it; never
fake it in the UI. No new npm packages. Keep the JS bundle within about 15 kB gzip of today's.

## How this app writes its screens (follow this)

Everything in the Phase 2 table (`docs/swarm/phase2/5-phase2-ui.md`, "How this app writes its
screens") still holds: tokens only from `styles.css`, the button and field classes, `fieldset`
sections, native radios, `ConfirmDialog` for decisions, `formatAppError` with `role="alert"`,
busy words instead of spinners, `font-notes` for words a person keeps, sentence-case copy,
Zustand stores read with single-field selectors. Read it before you start. Phase 3 adds:

| Role | How it is written here |
|---|---|
| A new right rail | Copy the holder of `MemoryPanel`: `aside` with `aria-label`, `flex h-full w-80 shrink-0 flex-col border-l border-line bg-rail`; the `h-9` header with an `h2` in `text-xs font-medium text-muted` |
| A row in a rail | `li` in `rounded-control border border-line bg-paper px-2.5 py-2`, as Memory's open commitments |
| Rail toggle in the top bar | Same as Transcript and Memory: `aria-pressed`, `bg-rail text-ink` when open. The rail shows one panel at a time |
| A new note tab | Add to `TAB_ORDER` in `AppShell`, same `tab-*`/`panel-*` ids and keyboard handling. Content in `min-h-0 flex-1 overflow-y-auto px-16 py-5` with `max-w-2xl`, as `CommitmentsTab` |
| A new Settings tab | Add to `TABS` and to `SettingsTab` in `appStore`. A setting that lives in `Settings` goes through the dialog's one form and one "Save settings". Lists with their own commands (people, webhooks) act at once, as the People tab does |
| A yes/no setting in Settings | Native `input type="checkbox"` inside its `label`, in the radio row's classes (`flex items-center gap-2 text-sm text-ink`) |
| A read-only path or value | Read-only `input` in the field classes with `text-muted`, as the vault path in General |
| Every delete | `setConfirmDialog` (destructive is its default), saying what is lost, as every delete today does |
| Rendering model output | Only through `lib/citations.ts` (`renderEnhancedMarkdown`, `renderMemoryMarkdown`, or a new function there). Never a second renderer, never raw `innerHTML` of model text |
| A `[MM:SS]` citation | `button.citation` from `renderEnhancedMarkdown`, plays with `playFrom(meetingId, ms, null)` through a delegated click, as `EnhancedNotes` |
| A `[Meeting title @ MM:SS]` citation | The memory citation's label and behaviour. Move the label code (`shortTitle` and the `@ MM:SS` suffix) and `MemoryPanel`'s `handleCitationClick` into shared code in `src/lib` or a store, and use it from both places |
| Copy to clipboard | `navigator.clipboard.writeText`. The button reads "Copied" for 2 s, plus `announce("Copied")`. On failure, say so with `role="alert"` |
| Status after an action | A short sentence in `role="status"`, `text-xs text-muted` (for example "Delivered: 200 in 140 ms") |

Copy for anything new is new copy: keep it as short and plain as the existing strings, and list
every new user-facing string in your report so a person can read them.

## What to build

### 1. Settings → Integrations (new tab, after People)

**Local MCP server** (first fieldset)
- One sentence: other apps on this Mac (Claude Desktop, Gemini for Mac) can read your meetings
  through it; it is read-only and opens no network port.
- The binary path from `mcpConfig()` in a read-only input. "Copy MCP JSON config" copies
  `config_json` exactly as returned.
- Checkbox "Allow local MCP access to Local-Only meetings" bound to `mcp_allow_local_only`,
  saved with the form. Under it: off means MCP apps never see Local-Only meetings.
- "Test MCP server" calls `testMcpServer()` ("Testing…" while it runs). On `ok`, show
  `server_name`, `server_version`, `protocol_version`, the tool count and names, and
  `elapsed_ms`. When `ok` is false or the call rejects, show `message` with `role="alert"`.
  Show only what came back; never a made-up result.

**Webhooks** (second fieldset)
- The list: name, URL, Enabled or Off, the events it receives, and the names of its custom
  headers (never values). Per row: "Send test payload", "Edit", "New signing secret",
  "Delete". Empty: one sentence saying what a webhook does and that the payload is signed.
- Create and edit, inline: name, URL, Enabled, events as checkboxes ("When notes are enhanced"
  = `meeting.enhanced`, "When a recipe finishes" = `recipe.completed`), custom headers as
  name/value rows with Add and Remove. Values are write-only. When editing, keep the saved
  headers (`headers: null`) unless the person chooses to replace them, and say which names are
  saved. The URL rules (HTTPS, or `http://127.0.0.1` / `localhost`) are checked in Rust: show its
  error under the field, and put the rule in the help text.
- After create or "New signing secret": show `signing_secret` once, in a read-only input with
  Copy, and "Copy it now. It is not shown again." with "Done". Keep it only in that component's
  state; clear it on Done, on closing Settings and on leaving the tab. Never log it, never put
  it in a store.
- "Send test payload" sends `sendTestWebhook`. Show the delivery result.
- Delivery log (last 50 from `listWebhookDeliveries`, updated live by `webhook-delivery`,
  matched by id): time, event, manual or automatic, status, attempts, HTTP status, error.
  "Retry" on `failed` rows. A `blocked` row says it was blocked because the meeting is
  Local-Only, with no Retry.

### 2. Settings → People: voice matching

A fieldset "Voice matching" with three radios bound to `voice_strictness`: Strict, Balanced,
Relaxed, each with a few words (Strict: fewer automatic matches; Relaxed: more matches, and
similar voices may be mixed up). Saved with the form. Say it applies to the next recording. Do
not show the numbers.

### 3. Meeting view: Recipes tab (fourth tab, after Commitments)

- A `select` labelled "Recipe": built-ins first, then the person's own, in `optgroup`s. The
  main button "Run recipe" ("Running…") calls `runRecipe(meetingId, recipeId)`. On
  `cloud_blocked`: the same `ConfirmDialog` and "Send once" flow as Enhance, saying what goes
  out (this meeting's transcript and notes), then repeat with `allowCloud`. Never remembered.
- Past runs for this meeting, newest first (`listRecipeRuns`). Each shows recipe name, date,
  provider and model, and the output: `markdown` through `renderEnhancedMarkdown` with working
  `[MM:SS]` buttons, `plain_text` with the same citation buttons (add a function to
  `lib/citations.ts` that escapes the text and makes the buttons), `json` pretty-printed in
  `pre` with no HTML. Running a recipe never changes the raw notes or the enhanced notes.
- Per run: Copy ("Copy Markdown" for Markdown, "Copy text", "Copy JSON"), "Send to webhook",
  Delete (confirmed).
- "Send to webhook": choose one of the webhooks (any, enabled or not, since a manual send is
  explicit), then `sendWebhook(webhookId, meetingId, runId)`. **For a Local-Only meeting
  (`meeting.local_only`) the control is disabled, with visible text "Local-Only meetings never
  leave this Mac."**, not only a tooltip. `privacy_locked` from Rust shows its message and
  offers nothing else. `cloud_blocked` (a meeting recorded in Cloud Fast while the app is in
  Local-Only mode, to a non-local URL) gets a `ConfirmDialog` naming the host and what is sent
  (meeting title, date, attendees, this output, open commitments; never audio), then
  `allowCloud`. With no webhooks: say so with "Open Settings" (`openSettings("integrations")`).
- "Your recipes": list the custom ones with Edit and Delete, and "New recipe". The form has name
  (max `RECIPE_NAME_MAX_CHARS`), instructions (textarea, max `RECIPE_INSTRUCTIONS_MAX_CHARS`,
  with a live count), and format. Built-ins are not editable. Deleting a recipe keeps its past
  runs, so say so.

### 4. Co-Pilot rail

- `RightRail` gains `"copilot"`. A "Co-Pilot" toggle in the top bar after Memory. The rail never
  opens itself, never takes focus, and nothing in it moves focus when events arrive. Check that
  the top bar still fits on one line at the 820 px minimum window width.
- While recording, the rail shows the recording meeting (`recordingStore.meetingId`) even if
  another meeting is open. Otherwise it shows the open meeting's agenda and markers, without
  live recall.
- **Agenda**: native checkboxes. Checking during a recording sends `getLatestElapsedMs()` as
  `checkedAtMs`, otherwise null. Add with a text field (Enter adds, max `AGENDA_ITEM_MAX_CHARS`),
  edit in place, delete (confirmed). Empty: one sentence saying items come from the calendar
  event's notes or can be added here.
- **Suggestions** (`agenda-suggestion`, for the shown meeting only): under the unchecked item, a
  quiet line "Heard at 12:04: budget, launch" with "Check off" (checks it with that
  `timestamp_ms`) and "Dismiss". One per item. Cleared when the recording stops.
- **Markers**: `Cmd+Shift+D` (decision) and `Cmd+Shift+A` (action item) work anywhere in the
  window while recording, and do nothing otherwise. The text is the notes line at the cursor if
  the notes editor has focus and the line has text (without its bullet). Otherwise it is the
  latest final transcript line of the recording meeting. With neither, create nothing and say
  so ("Nothing to mark yet: type it in your notes first."). The time is `getLatestElapsedMs()`.
  `announce("Decision marked at 12:04")`. An action marker also makes an open commitment
  (Rust does this). Refresh commitment lists through the existing `meeting-insights` handling.
  The rail lists markers: kind, a time button (plays only when not recording), text with edit
  in place, and delete (confirmed). Do not break `Cmd+Shift+M` or undo in the editor.
- **Related past meetings** (only when `copilot_enabled`): `copilot-context` events for the
  shown meeting, plus `copilotContext(meetingId)` when the rail opens. At most
  `COPILOT_MAX_CARDS` cards even if more arrive. Each card: the `[Meeting title @ MM:SS]`
  citation, the excerpt in `font-notes`, then "Also there: …" and the matched words in
  `text-xs text-muted`. Clicking the citation opens that meeting. While recording, never play
  audio, because the speakers would be recorded: go to the transcript at that time instead. Do
  not announce new cards to screen readers. Empty: "Related past meetings appear here as the
  conversation goes on."
- **Opt-in**: when `copilot_enabled` is false, the Related section is one sentence (it watches
  the transcript on this Mac for agenda items and related past meetings; nothing is sent
  anywhere) with "Turn on". That button saves `copilot_enabled: true` at once, the way the
  Local-Only switch saves. Agenda and markers work either way. Settings → General gets a
  checkbox "Live co-pilot" for the same field, saved with the form.

### 5. Upcoming brief: agenda before the meeting

In `MeetingBriefView`, an "Agenda" section for the event (`{ kind: "event", event_id }`), which
Rust seeds from the event's notes. Use the same agenda list component as the rail. When the
meeting starts, Rust moves these items to the meeting.

## Tests (Vitest, with `invoke` mocked as the existing tests do; extend, never delete)

- MCP: Copy writes the exact `config_json`. The checkbox saves the full settings object with
  `mcp_allow_local_only`. A passing and a failing `testMcpServer` render what came back.
- Webhooks: create shows the secret once and Done removes it from the DOM. The Local-Only
  meeting's "Send to webhook" is disabled with its visible reason and never calls `send_webhook`.
  `privacy_locked` offers no "Send once". `cloud_blocked` confirms, then repeats with
  `allowCloud: true`. A `webhook-delivery` event updates the row. Retry calls
  `retry_webhook_delivery`.
- Recipes: choosing a different recipe runs that id. Clicking a `[MM:SS]` in an output calls
  `playFrom` with the right ms. Output with `<img src=x onerror=…>` or `<script>` renders as
  text (Markdown, plain and JSON). Copy writes the raw output. Running does not touch raw notes.
- Co-pilot: `Cmd+Shift+D` while recording calls `create_marker` with kind `decision`, the
  elapsed ms and the line's text. `Cmd+Shift+A` with kind `action`. Neither does anything when
  not recording. Three cards in an event render two. An event for another meeting is ignored.
  "Check off" on a suggestion calls `set_agenda_item_checked` with its `timestamp_ms`. An
  arriving event leaves `document.activeElement` unchanged. With `copilot_enabled` false there
  are no cards and "Turn on" saves the setting.
- Voice: choosing Strict and saving sends `voice_strictness: "strict"`.
- Every new store resets in `appStore.resetForTests`.

Run `npm run typecheck`, `npm test` and `npm run build` in your worktree and report the gzip
sizes `npm run build` prints.
