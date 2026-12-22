# Phase 2, worker 4: calendar-briefs

**You own:** `src-tauri/src/calendar/`. Nothing else. Split it into files as you like.

## EventKit

- `permission()` maps the status without prompting: full access is `Granted`; not determined is
  `NotDetermined`; denied, restricted and write-only are `Denied`.
- `request_permission()` uses `requestFullAccessToEventsWithCompletion`. Return the status read
  after the answer. Do not call it from tests, and do not run code that shows the prompt.
- Create one `EKEventStore` and keep it. Creating one per call is slow and loses change
  notifications. Objects from it must not leave the thread or closure they were read in: copy
  what is needed into `CalendarEvent`.
- `events_between`: `CalendarDenied` unless access is full, checked before touching the store.
  Leave out all-day, cancelled and declined events (the current user's participant status).
- `CalendarEvent.id` is one occurrence: `eventIdentifier` plus the start time, because every
  occurrence of a repeating event shares the identifier. `series_id` is
  `calendarItemExternalIdentifier`, only for repeating events. If an identifier is missing,
  skip the event instead of making one up.
- Attendees: leave out the current user and rooms or resources. Email from a `mailto:` URL,
  percent-decoded and lowercased. A URL of another kind has no email. Include the organiser if
  they are not in the list and not the current user.
- `CalendarWatcher` observes `EKEventStoreChangedNotification` with a block, and removes the
  observer on drop. Notifications arrive in bursts: call back at most about once a second,
  and never miss the last one. No polling. The type must be `Send + Sync`; justify any unsafe
  impl in a comment.

## `BriefSchedule`

Pure, as documented in the stub. Announced means id plus start time, so a moved event is
announced again. Forget announced entries once they are old, so the set stays small.
`next_due` is the earliest future moment `take_due` would return something.

## `build_brief`

- Past meetings, best reason first: same series (`meeting_events.series_id`), shared attendees
  (`meeting_attendees.identity`, by email, or by name when either side has no email), similar
  title. Then newest first. At most 3, each meeting once, `Ready` only, and only meetings that
  started before the event.
- Also match attendee names against people named in past meetings (`meeting_speakers` with
  state `auto` or `confirmed`). A single first name is not enough to match.
- Someone who is in most meetings says little. Prefer meetings sharing more of the attendees,
  and for an event with several attendees do not match on one who appears nearly everywhere.
- Title similarity: lowercase, drop dates, numbers and punctuation, compare word sets. Generic
  titles such as "Meeting", "Call", "Sync", "1:1" or "Catch up" never match on title alone.
- `excerpt`: quoted from that meeting's enhanced notes, else raw notes, with Markdown and
  citations removed, cut at a word at about 240 characters. `None` when there are no notes or
  the file is missing. No model is involved and nothing is written for the user.
- `open_commitments`: open ones from the matched past meetings, plus any whose `owner` is an
  attendee. Read the `commitments` table directly inside `with_conn` (`list_commitments` is
  being written by another worker). At most 10, newest first.
- No history gives a brief with empty lists. That is a valid result.
- Do not load every transcript: query for candidates first, then read at most 3 notes.

## `link_event`

One transaction: `meeting_events` and `meeting_attendees` (identity is the lowercased email,
else the lowercased trimmed name). Linking again replaces both. Then `sync_people`, outside
`with_conn`.

## Tests

Keep EventKit types at the edge and put mapping and filtering in plain functions that take
plain values. Test: status mapping; all-day, cancelled and declined; `mailto:` parsing with
encoding and other schemes; occurrence ids; attendees without email; schedule timing, moved
events, restart after sleep, no repeats; each match reason and their order; the "in nearly
every meeting" rule; generic titles; excerpts with and without notes; commitments; linking
twice; attendees in the note's frontmatter; the watcher's throttle keeping the last call. Use a
real temporary database through `Store`.

**Checks:** `cargo test calendar`, `cargo clippy --all-targets`, `cargo fmt --check`.
