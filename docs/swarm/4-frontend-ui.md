# Worker 4: frontend-ui

**You own:** `src/components/`, `src/hooks/`, `src/stores/`, `src/lib/`.
Tests sit beside the code as `*.test.ts(x)`.

Build the whole interface against `src/types/ipc.ts`. Only `api`, `on` and `audioUrl` talk
to the backend. Other workers are building it now, so calls may reject with
`not_implemented`; show that like any other error and never fill in data.

```
┌ sidebar ─────┬ top bar: title      mic ▮▮▯ system ▮▯▯  12:04  [Stop]  [Enhance notes] ─┐
│ Search       ├──────────────────────────────────────────────────┬ transcript ───────────┤
│              │  My notes │ Enhanced notes                       │ Me              12:01 │
│ Weekly sync  │                                                  │ Can we ship Friday?   │
│ Design crit  │ 02:10  - ask about budget                        │ Speaker 2       12:03 │
│ …            │        - who owns rollout                        │ If QA signs off.      │
│              │ 11:58  - ship Friday if QA signs off             │                       │
│ Import audio │                                                  │                       │
│ Settings     ├──────────────────────────────────────────────────┴───────────────────────┤
│              │ ▶ 11:56 ──────●────────────── 30:30     Audio deleted in 13 days  [Delete]│
└──────────────┴──────────────────────────────────────────────────────────────────────────┘
```

**Look.** Native, quiet and dense, in light and dark. Use only the tokens in
`src/styles.css`, whose comment says what each colour and font means. The one distinctive
element is the **time gutter**: anchored lines show their time in the left margin of the
notes, tabular figures, clickable. Spend the care there. Elsewhere: no cards, shadows,
gradients, all-caps labels, decorative icons or entrance animation. Sentence case, plain
verbs, and the same name for an action everywhere. Errors say what happened and what to do.

**Behaviour**
- *Sidebar:* meetings newest first with date and length; search as you type (debounced, stale
  responses discarded) with matches highlighted from `MATCH_START`/`MATCH_END` as text nodes,
  never HTML; choosing a transcript hit opens the meeting at that moment. Dropping files
  anywhere on the window imports them, using Tauri's webview drag-drop event, which gives
  file paths. Also an Import audio button using the dialog plugin. Show import progress on
  the meeting's row.
- *My notes:* a plain `<textarea>` with the gutter beside it, aligned to each logical line
  when lines wrap. Autosave after a short pause, and flush on switching meetings, on
  enhancing, on stopping and on window close. Never drop or reorder a save.
- *Anchors:* while recording, starting a new bullet binds that line to the current time, and
  Cmd+Shift+M binds or rebinds the line at the cursor. Anchors follow their line when lines
  above are added, removed or pasted, and vanish with their line.
- *Enhanced notes:* `marked` output sanitised with DOMPurify. `[MM:SS]` becomes a button,
  except inside code. Minutes may exceed 59. Read-only. Links do not navigate the app
  window. Enhancing never changes My notes.
- *Transcript rail:* collapsible. Interim text is muted and replaced in place. It follows the
  live end until the reader scrolls up, then offers a way back. Long meetings stay smooth:
  use `content-visibility` or windowing without a library.
- *Player:* one `<audio>` element. Clicking a segment, citation or gutter time seeks to
  `max(0, start_ms - REPLAY_LEAD_IN_MS)` and plays, stopping at the end of that segment when
  one is known. When audio is purged or still recording, say so instead of failing silently.
- *Recording:* Start, Stop, elapsed time. Meters are updated by writing
  `transform: scaleX()` through a ref from the `audio-level` event. **No React state changes
  per level event.** Restore the recording state on load with `api.recordingState()`.
- *Permission denied:* a dialog naming the missing permission, with a button that opens the
  right System Settings page and one that tries again. Show capture warnings and
  transcription status inline, without covering the notes.
- *Settings:* vault folder picker; Deepgram key and model; LLM provider, base URL, model and
  key; how long audio is kept (7, 14 or 30 days, or delete right after enhancing). Keys are
  write-only: show "Saved" with Replace and Remove. Ollama needs no key. Mention that the
  retention choice applies to new recordings.
- *First run:* without a vault folder, the main pane asks for one. Without a Deepgram key,
  say recording works but transcription is off.
- *Destructive actions* (delete meeting, delete audio) ask first and say what is lost.

Everything works by keyboard, with visible focus, labelled controls, focus kept inside open
dialogs and returned on close, and status changes announced politely. Subscribe narrowly to
stores so live segments do not re-render the notes. Clean up every listener, including when
`on()` resolves after unmount.

Keep parsing in pure functions in `src/lib/`: anchor remapping, citations, time formatting.

**Tests:** anchor binding on Enter and on Cmd+Shift+M; remapping on insert, delete, paste and
undo; citation parsing (`[75:30]`, adjacent citations, `[99:99]` rejected, code skipped) and
click to seek with the two-second lead-in clamped at zero; HTML in LLM output and in search
snippets is neutralised; raw notes unchanged by enhancing; autosave flush on switch; interim
replacement; meters do not re-render React; missing vault, key and permission states.
Mock only the Tauri IPC boundary, in tests only.

**Checks:** `npm run typecheck`, `npm test`, `npm run build` (report the gzipped size; stay
under 130 kB of JavaScript).
