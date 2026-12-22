# Phase 2, worker 5: phase2-ui

**You own:** `src/components/`, `src/stores/`, `src/hooks/`, `src/lib/`. Nothing else.
`src/types/ipc.ts`, `src/styles.css`, `src/main.tsx`, `package.json` and all Rust are
read-only. Read `ipc.ts` first: every command, type and event you need is there.

The backend is finished. If something looks wrong or missing there, report it; do not fake it
in the UI.

## How this app writes its screens (follow this)

Counted across the 14 existing components. Match these exactly; add no new visual language.

| Role | How it is written here |
|---|---|
| Colours, radii, type | Only tokens from `styles.css`. No raw hex, no other Tailwind palette, no shadows, no gradients, no icons library, no emoji |
| `me` / `others` colours | Audio tracks (and existing citation buttons) only. Never for status, links or decoration |
| `record` colour | Live recording, destructive actions, and error text |
| Main button (one per view) | `rounded-control bg-ink px-3.5 py-1.5 text-sm font-medium text-paper hover:opacity-90 disabled:opacity-50` |
| Other buttons | `rounded-control border border-line bg-paper px-3 py-1 text-xs text-ink hover:bg-rail disabled:opacity-40` |
| Small row buttons | Same with `px-2 py-0.5` |
| Text fields, selects | `rounded-control border border-line bg-paper px-2.5 py-1 text-sm text-ink placeholder:text-muted` with a real `<label>` |
| Settings section | `<fieldset className="space-y-3 border-t border-line pt-4">` with a `<legend>` |
| Choice of a few | Native radio in a `<label>`, as in Audio retention |
| Side panel | `TranscriptRail`: `border-l border-line bg-rail`, `h-9` header with an `h2` in `text-xs font-medium text-muted` |
| Dialog | `Dialog`; for a decision, `ConfirmDialog` through `setConfirmDialog` |
| Errors | `formatAppError(error, "Could not …")`, shown with `role="alert"` in `text-record`, or `noticeError` in the status bar. Never a toast |
| Status | `role="status"`, and `announce()` for screen readers |
| Empty state | One plain sentence in `text-xs text-muted` (panels) saying what to do next |
| Busy | The button's own words change: "Enhancing…". No spinners |
| Numbers and times | `tabular-nums`, `formatTimestamp`, `formatMeetingDate` |
| Words a person keeps | `font-notes`. Controls and machine text use the UI font |
| Copy | Sentence case, short, plain, no exclamation marks. A button says what happens |
| State | Zustand stores; the component reads single fields with selectors. Late answers are dropped with a sequence number, as in `selectMeeting` |

Use the element whose meaning fits: `button`, `input type="checkbox"`, `ul`, `form`. No
button inside a button. Everything works by keyboard with visible focus.

## What to build

Suggested new stores: `memoryStore`, `agendaStore`, `modelStore`. Keep `appStore` for the open
meeting. Split `SettingsDialog` into one file per tab. Every store resets in `resetForTests`.

**1. Privacy mode**
- Top bar: a `role="switch"` button, "Local-Only", checked when on. It saves settings at once.
  Disabled during a recording with a title that says why. Its state must be clear without
  colour.
- Settings: two radios, "Cloud Fast" (audio goes to Deepgram; fastest, separates speakers live)
  and "Local-Only Private" (nothing leaves this Mac unless you allow one request; words appear
  after each pause).
- `InlineStatusBar`: the Deepgram key hint shows only in Cloud Fast. In Local-Only without
  the chosen model installed, say that recording works but there will be no transcript, with
  "Open Settings".
- When `enhanceNotes` or `askMemory` rejects with `cloud_blocked`: a `ConfirmDialog` that says
  exactly what would be sent (this transcript and notes, or the question and the passages
  found) and to which provider and host, with "Send once". Then repeat the call with
  `allowCloud`. Cancelling sends nothing. The permission is never remembered. `ConfirmDialog`
  needs a non-destructive look for this.

**2. Settings, in four tabs** (same tab pattern as the note views; one form, one Save, and
switching tabs keeps unsaved edits)
- *General*: vault, audio retention, calendar access.
- *Transcription*: privacy mode, Deepgram, local models.
- *AI*: note enhancement (existing), and "Search across meetings": provider (Off,
  OpenAI-compatible, Ollama), model, base URL, and key through `SecretRow` with id
  `embeddings`. Under it the `memoryStatus` line ("1,204 of 1,310 passages ready"), its
  `reason` when keyword-only, and "Update now" (`updateMemory`).
- *People*: the voice model, then everyone known: name, number of meetings, and whether a
  voiceprint is stored. Rename in place, "Merge into…" with a choice of person, "Delete
  voiceprint", "Delete person". Merge and both deletes go through `ConfirmDialog` and say what
  is lost. State that voiceprints stay on this Mac.
- *Local models* (a shared row component; Transcription shows the three Whisper models, People
  the voice model): name, description, size, attribution, and Download, or progress with
  Cancel, or Installed with Delete. Progress is a native `<progress>` with text such as "31 of
  60 MB". A radio picks which installed Whisper model to use. A `message` in `model-progress` is
  an error.

**3. Memory panel** (right rail, `w-80`)
- Top bar gets a "Memory" toggle beside "Transcript". The rail shows one or the other. Memory
  works with no meeting open. Closing or switching keeps the conversation until the app quits.
- Ask box at the bottom: Enter sends, Shift+Enter adds a line. One question at a time; "Looking
  through your meetings…" while waiting. Send at most the last 4 turns as history.
- Answers render through the same sanitised Markdown as enhanced notes (extend
  `lib/citations.ts`, do not add a second renderer). `[[n]]` becomes a button reading
  `[Meeting title @ MM:SS]` from `citations[n]`, or `[Meeting title]` without a time. A marker
  with no citation behind it disappears. Titles are untrusted text: escape them. Plain
  `[MM:SS]` in an answer is not a link, since it names no meeting.
- Clicking a citation opens that meeting. With `has_audio` and a time, it plays from there
  (`playFrom` already starts 2 s early) and the Memory panel stays. Without audio, show the
  Transcript rail scrolled to that time and say the recording is no longer kept.
- `mode: "keyword_only"`: a quiet line, "Keyword search only", with the reason from
  `memoryStatus` and a link to Settings. `grounded: false` shows the text plainly with no
  sources. Never style it as an answer from the meetings.
- Before the first question the panel lists open commitments from all meetings.

**4. Commitments**
- A third tab beside My notes and Enhanced notes, "Commitments", with the open count. Rows:
  native checkbox, text, owner, due hint, and a time button that plays the recording. Done rows
  are struck through and stay. Add, edit in place and delete. A row can be checked from the
  Memory panel as well; both views stay in step.
- Checking is immediate, and is put back with an error if saving fails.
- Empty: "No commitments yet. Enhance the notes to find them, or add one."

**5. Speakers in the transcript**
- Show the person's name when the state is `auto` or `confirmed`, otherwise the label. "Me" is
  fixed. Every name on the `others` track is a button that opens a small inline form under that
  line: a text field that narrows the list of known people, plus "Add … as a new person". Two
  people can share a name, so choose by id and show the meeting count to tell them apart. Escape
  closes it.
- `suggested`: at the first line of that voice, "Suggested: Ana" with "Confirm" and "Dismiss".
- `auto`: at the first line, "Auto-matched" with "Undo" (`clearSpeaker`) and "Change".
- Naming one line names every line of that voice. Update from the returned list.
- Naming is off while the meeting is recording.
- The segment itself is one large button today. Separate the name from the text so no button is
  nested. Keep `content-visibility` and scrolling smooth with thousands of lines.

**6. Upcoming and briefs**
- Sidebar section above the meetings, hidden while searching: "Upcoming", the next events (at
  most 5) with start time and title. Access `not_determined`: "Show upcoming meetings from your
  calendar" with "Allow access". Denied: say so, with a button to System Settings
  (`openPrivacySettings("calendars")`). None: "Nothing in the next 24 hours."
- Choosing one opens its brief in the main area: title, time, attendees; "Last time" with each
  past meeting's date, why it matched in plain words, and the quoted excerpt (a click opens the
  meeting); then open commitments as working checkboxes. First-ever meeting: say there is no
  history with these people. "Start meeting" is the main button and calls
  `startRecording(null, event.id)`. "Close" goes back.
- `brief-ready` shows a line in the status bar: "Weekly sync starts in 5 minutes" with "Open
  brief", "Start meeting" and "Dismiss". It never takes over the screen or interrupts typing.
  During a recording, leave out "Start meeting".
- After starting, attendees show under the meeting title.

**7. Events**
- `meeting-insights`: when it is the open meeting, reload it and update the transcript, speakers
  and commitments. **Never touch raw notes, anchors or the cursor.** Show `warning` in the
  status bar.
- `calendar-changed`: reload upcoming events. `model-progress`: update that model only.

## Tests (Vitest, with `invoke` mocked as the existing tests do)

Privacy switch saves the full settings object and is off-limits while recording. `cloud_blocked`
asks first, cancel sends nothing, "Send once" repeats exactly one call with `allowCloud: true`.
Citations: markers to buttons, unknown marker dropped, hostile title escaped, click switches
meeting and seeks to 2 s before (and to 0 near the start), no-audio path. Keyword-only and
ungrounded states. Speaker confirm, dismiss, undo, name as new, name as existing with two of the
same name. Commitment toggle, and rollback on failure. Brief with and without history, start from
a brief passes the event id. Calendar not determined, denied and empty. `meeting-insights` leaves
unsaved raw notes alone. Model row: every state, cancel, error. Settings tabs keep edits.

**Limits.** Total JavaScript at most 150 kB gzipped (124 kB today). No new packages.

**Checks:** `npm run typecheck`, `npm test`, `npm run build` (report the gzip sizes).
