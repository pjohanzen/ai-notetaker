# Phase 3.5, QA-2: frontend-visual-qa

You are an adversarial reviewer. You did not write this code. Your job is to break the Phase 3.5
frontend: code splitting, the 820 px layout, Settings → General, `CopyMenu`, the Meeting detected
and File changed banners, outside recordings, and closing the window.

Read `docs/swarm/COMMON.md`, `docs/swarm/phase3.5/PLAN.md` and
`docs/swarm/phase3.5/4-frontend-perf-layout.md`. Its checklist is what the screens must follow,
so walk it line by line.

**You own:** new test files `src/**/*.qa.test.ts(x)`. Do not change app code. Main must stay
green, so:

- a test that proves a bug is committed as `it.skip("QA-2 finding N: …")`;
- a test that shows correct behaviour is committed normally.

No new npm packages.

## Attack these

1. **Bundle.**
   - Run `npm run build`. List every chunk's raw and gzip size; the entry must be under 115 kB
     gzip.
   - Show from the built files that no entry chunk contains `DOMPurify` or the `marked` lexer.
   - Show that each lazy part (Settings and each of its tabs, Enhanced notes, Commitments,
     Recipes, Brief, Memory, Co-Pilot, the two dialogs) loads and renders in a test.
   - Show that a lazy part's fallback keeps its holder's size classes.
2. **Screens in a real WKWebView** (the engine the app uses).
   - Build a small screenshot harness in a temporary folder outside the repository; never commit
     it. One is at
     `/private/tmp/claude-501/-Users-pjohanzen-Documents-stuff-AI-Notetaker/bb9127f2-894d-47ca-b1e9-0341760c9a26/scratchpad/look/look.swift`
     (a `WKWebView` loading `dist/` with an injected `window.__TAURI_INTERNALS__` mock). Read it
     if you can reach it; otherwise write your own the same way.
   - The mock must only answer the commands the screens call, with plainly invented sample
     meetings. It is test data and never ships.
   - Screens:
     - 820 × 700 light and dark: a recording with Co-Pilot open; Enhanced notes with the copy
       choices open; Settings → General; the Meeting detected banner; the File changed banner;
     - 1280 × 800 light and dark: the same recording and Enhanced notes.
   - For each screenshot, say what you see:
     - the title readable, or by how much it is cut;
     - all four tabs visible;
     - no clipped button text, no overlap, no horizontal scrollbar on the window;
     - contrast that matches the rest of the app;
     - the banners' button order.
   - Give the PNG paths.
3. **Behaviour (Vitest).**
   - Outside edits:
     - a `vault-meeting-updated` for another meeting changes nothing open;
     - two quick updates while dirty open one banner, not two;
     - Keep mine followed by another outside edit opens the banner again;
     - Reload while a save is in flight does not bring the old text back;
     - a `"conflict"` rejection never shows "Saved".
   - Autosave never fires while the banner is open. A meeting switch, Start, Enhance or an
     outside recording never drops unsaved text.
   - Detection:
     - a cleared event that arrives before the detected one;
     - a detected event while recording;
     - Snooze failing on the backend shows a notice, and the line stays.
   - Close: with keep-running on, `preventDefault` is called on every close, the window is never
     destroyed, and dirty notes are saved first. With it off, every dirty close saves.
   - `CopyMenu`:
     - keyboard only: Tab to Copy, Enter, Tab to More, Enter, arrows or Tab through the choices,
       Escape;
     - focus returns to More;
     - two quick clicks start one copy;
     - an export cancelled shows nothing.
   - Settings: the keep-running box is disabled while the menu bar box is off. The hotkey error
     from the backend appears in the alert line, and the dialog stays open.

## Checks and report

`source scripts/env.sh`, then `npm run typecheck`, `npm test`, `npm run build`.

Commit on your branch, then report:

- the commit hash;
- every finding, numbered: severity (important, minor), the test or screenshot that proves it,
  the file and line, and the fix you would make;
- the chunk table;
- the screenshot paths with what each shows;
- the real check output;
- what you could not check.
