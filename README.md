# AI Notetaker

Bot-free, local-first meeting notes for macOS 14.2 and later. Built with Tauri v2, Rust,
and React. No bot joins the call and no server or sidecar binary is bundled: AI Notetaker
captures both sides of a meeting on your Mac, keeps notes in a Markdown vault, and runs
local models in short-lived second copies of the app itself.

## What it does

**Phase 1 — Capture, vault and enhanced notes**

- Dual-track capture on macOS 14.2+: microphone plus a system audio process tap, recorded
  as a stereo AAC `.m4a` (`L` = me, `R` = others).
- Markdown vault as the source of truth for notes, with SQLite for transcripts, anchors,
  and settings.
- Live transcription (Deepgram in Cloud Fast), clickable `[MM:SS]` citations, and enhanced
  notes written to a separate section from raw notes.

**Phase 2 — Local memory, speakers and calendar briefs**

- Full-text memory search via SQLite FTS5, with optional embeddings and vector search in
  plain Rust. Keyword search always works even without an embedding model.
- **Local-Only privacy mode:** offline Whisper.cpp transcription and Core ML voiceprints
  run in helper processes that exit after 5 idle minutes, returning all model memory to
  macOS. Voiceprints are biometric data, stay on the Mac, and are stored only when you name
  a speaker.
- Native EventKit calendar briefs show what you discussed last time and what is still open.

**Phase 3 — Recipes, webhooks, co-pilot and MCP**

- **Quiet Live Co-Pilot:** local FTS5 recall over earlier meetings, ranked up for shared
  attendees, at most two quoted cards, and no model call.
- **Recipes** (prompts over a single meeting, grounded and citation-checked) and
  **HMAC-SHA256 webhooks** with Keychain-held secrets and signed deliveries.
- **Built-in read-only MCP server:** `ai-notetaker --mcp-stdio` exposes five read-only tools
  over stdin/stdout with no window, port, or separate binary.

**Phase 3.5 & 4 — Daily-driver polish and reliability**

- Menu bar item, global shortcut, meeting detection, vault watcher for outside edits, rich
  clipboard copy and Markdown export.
- **Spaces** (vault folders as the truth), **Join & Record** from calendar invitations,
  the never-modifying **Audio Inbox**, custom **glossary**, **speaker-bleed gate**, and
  **re-transcription** with preserved stereo layout.
- Durable quit handling that saves unsaved notes before macOS terminates the app.

## Quickstart

Requires macOS 14.2+, Xcode command line tools, and `cmake` (for whisper.cpp at build time).

```sh
source scripts/env.sh        # puts the workspace-local Rust toolchain on PATH
npm install
npm run tauri dev            # run the app
npm run typecheck            # TypeScript checks
npm test                     # Vitest suite
(cd src-tauri && cargo test) # Rust test suite
npx tauri build --bundles app
```

The release build is written to `src-tauri/target/release/bundle/macos/AI Notetaker.app`.
No model weights are bundled; download local models from Settings when needed.

## Connect an MCP client

The MCP server is the app binary itself, started with `--mcp-stdio`. Settings → Integrations
shows the exact config for the current executable path (with a Copy button) and can run a
live self-test. A typical client configuration looks like this:

```json
{
  "mcpServers": {
    "ai-notetaker": {
      "command": "/Applications/AI Notetaker.app/Contents/MacOS/ai-notetaker",
      "args": ["--mcp-stdio"]
    }
  }
}
```

The server opens SQLite read-only, never writes, and never opens vault files, the Keychain,
EventKit, recordings, or the network. Its tools are `search_meetings`, `get_meeting`,
`list_commitments`, `list_speakers`, and `get_upcoming_brief`. Search is keyword-only.
Local-Only meetings are hidden from MCP clients by default; enable them explicitly in
Settings → Integrations if you want them visible.

## macOS requirements and caveats

- **macOS 14.2 or later** is required for system audio process taps.
- **Permissions:** Microphone, Screen & System Audio Recording (Audio Capture), and Full
  Calendar Access. Calendar access is read-only in practice: EventKit reads what
  Calendar.app already has, and event notes are never stored.
- **Signing:** local builds are ad-hoc signed (`signingIdentity: "-"`) with the audio-input
  and calendar entitlements; they are not Developer ID signed or notarized. Because TCC
  keys permissions to the app's signature, macOS may ask for permissions again after a
  rebuild. Distribution to other Macs requires your own Developer ID signing and
  notarization. Move the `.app` to Applications before using MCP, since App Translocation
  changes its path.
- **iCloud folders:** `*.nosync/`, `node_modules/`, and build outputs are gitignored so
  iCloud Drive does not upload them. If the repository lives under iCloud Drive (for
  example `~/Documents`), iCloud can evict local copies of `node_modules` or build files to
  save space, which breaks `npm`/Vite or Rust builds; reinstall with `npm install`, run
  `brctl download` on the affected files, or keep the checkout in a non-iCloud folder.
  Keep `src-tauri/target.nosync` and `.toolchain.nosync` local.

## Documentation

- [Architecture](docs/ARCHITECTURE.md) — data flow, decision records, and footprint per phase.
- [Status](docs/STATUS.md) — completed work, manual checks, and later-phase items.
