# Phase 4, QA-2: frontend-visual-qa

You are an adversarial reviewer. You did not write this code. Your job is to break the Phase 4 frontend.
Read `docs/swarm/COMMON.md`, `docs/swarm/phase4/PLAN.md` and `docs/swarm/phase4/5-frontend.md`. Its checklist is
what the screens must follow: walk it line by line, and the tables it refers to.

**You own:** new test files `src/**/*.qa4.test.ts(x)`. Do not change app code. A test that proves a bug is
committed as `it.skip("QA-2 finding N: …")`; one that shows correct behaviour is committed normally. No new
npm packages.

## Attack these

1. **Bundle.** `npm run build`: every chunk's raw and gzip size; the entry under 115 kB gzip; no `DOMPurify` and no
   `marked` lexer in any chunk the first screen loads. Every lazy part opens in a test without an error,
   the new dialogs included.
2. **Screens in a real WKWebView** (the engine the app uses). Use the harness at
   `/Users/pjohanzen/Documents/stuff/AI Notetaker/.toolchain.nosync/qa-tools/look/` (`look.swift`: a `WKWebView`
   loading `dist/` with an injected `window.__TAURI_INTERNALS__` mock; `mock4.js` and `steps4.json`: the mock with
   the Phase 4 commands and the first ten screens at both sizes in light and dark; extend them. Usage:
   `./look <dist> <mock.js> <steps.json> <outdir>`; it prints what overflows and any script error). Copy it to a temporary
   folder of your own and extend the copy; never commit it. The sample meetings in the mock are test data
   and never ship.
   - At 820 × 700 and 1280 × 800, light and dark: the sidebar with Spaces and a selected Space; an Upcoming event with
     "Join & Record"; the brief of that event; a recording with "Copy notice" and the speaker-bleed switch; Enhanced
     notes with both kinds of lines; the "Transcribe again" dialog, once for a Local-Only meeting; the move
     dialog; the Spaces dialog; Settings → Transcription scrolled to the vocabulary; Settings → General scrolled to
     the Audio Inbox; Memory with a Space chosen; the status line for a missing vault folder.
   - For each: the title readable; nothing clipped, overlapping or scrolling sideways; focus visible; the two
     provenance tones distinct from each other and still easy to read (measure the contrast; 4.5:1 or more).
   - Look at every PNG yourself. Give the paths and what you see.
3. **Behaviour (Vitest).**
   - Quit: the acknowledgement comes exactly once, with the right token, for: nothing unsaved, a save that works,
     fails, throws, never returns; typing during the save; the "changed in another app" banner open.
   - Spaces: `Clients` and `Clients2`; a Space renamed or deleted in Finder while selected, while its meeting is open and
     has unsaved notes, and while the move dialog is open; a move that fails; a list of 60 Spaces with long names.
   - A meeting that arrives from the inbox or the menu bar while another has unsaved notes.
   - Join & Record: a quick double click records once and opens the call once.
   - Transcribe again: the raw notes, the cursor, the undo history and unsaved edits survive; the meeting is
     closed or another is opened while it runs; it fails; the audio expires while the dialog is open. For a Local-Only
     meeting no way through the dialog, keyboard included, sends a cloud engine.
   - Provenance: `enhanced_origins` too short, too long, empty; hostile Markdown; Windows line ends; copying a
     selection that starts in the middle of a line. No provenance in copied HTML, nor in recipe outputs.
   - Settings: switching tabs keeps every unsaved field; a refused inbox folder shows the reason and keeps the dialog
     open; Enter in the vocabulary form; a term that is there already in other letters.
   - Keyboard only: every new control can be reached and used, Escape closes the dialogs, and focus returns to what
     opened them.

## Checks and report

`source scripts/env.sh`, then `npm run typecheck`, `npm test`, `npm run build`. Commit on your branch, then
report the commit hash; every finding with a number, a severity (important, minor), the test or screenshot
that proves it, file and line, and the fix you would make; the chunk table; the screenshot paths with what each
shows; the real check output; and what you could not check.
