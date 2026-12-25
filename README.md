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

**Phase 6 — All-day utility**

- Lazy **`Cmd+K` Command Palette** over navigation, search, meetings and actions, loaded on
  demand so startup stays under budget.
- Cross-meeting **Commitments Hub** with status, Space, owner and text filters, pagination and
  owners list; respects Local-Only meetings.
- **Quick Voice Memos** are microphone-only captures (`kind = voice_memo`) routed to a chosen
  Space and sharing the normal vault/SQLite pipeline.
- **Opt-in Local Voice Typing** is off by default and never prompts for Accessibility on
  startup; the explicit grant enables paste into the frontmost app, with clipboard fallback
  and local STT engines only.

## Quickstart

Requires macOS 14.2+, Xcode command line tools, and `cmake` (for whisper.cpp at build time).

```sh
source scripts/env.sh        # puts the workspace-local Rust toolchain on PATH
npm install
npm run tauri dev            # run the app
npm run typecheck            # TypeScript checks
npm test                     # Vitest suite
(cd src-tauri && cargo test) # Rust test suite
./scripts/release-macos.sh   # build .app + .dmg (see Packaging below)
```

The release builds are written to `src-tauri/target.nosync/release/bundle/`
(`macos/AI Notetaker.app` and `dmg/*.dmg`). No model weights are bundled; download local
models from Settings when needed.

## Release packaging, local TCC-preserving signing and `/Applications` install

Release builds produce `AI Notetaker.app` and a `.dmg` installer under
`src-tauri/target.nosync/release/bundle/` (`macos/` and `dmg/`).

```sh
./scripts/release-macos.sh --dry-run   # pre-flight checks + readiness report, no build
./scripts/release-macos.sh             # build .app + .dmg, report sizes and SHA-256 sums
```

`release-macos.sh` loads the workspace Rust toolchain (`scripts/env.sh`), runs pre-flight
checks (Node, npm, Cargo, `swiftc`, `src-tauri/entitlements.plist`,
`src-tauri/icons/icon.icns`, and iCloud-dataless files in `node_modules`), then runs
`npx tauri build --bundles app,dmg`. Without credentials it leaves the local ad-hoc signed
build (`signingIdentity: "-"`) in place. When the build finishes it prints `.app` and `.dmg`
sizes in MiB plus `shasum -a 256` checksums for the `.dmg` and the main executable inside
the `.app`.

**TCC-preserving local signing.** macOS keys Microphone, System Audio, and Calendar
permissions (TCC) to the app's code signature and location. Ad-hoc signatures change on every
rebuild, so macOS treats each rebuild as a new app and asks again. Create a local
code-signing certificate once in **Keychain Access** (Certificate Assistant → Create a
Certificate…; name `AI Notetaker Local Dev`, Identity Type Self Signed Root, Certificate
Type Code Signing, keychain `login`), then **trust it**: double-click the certificate in
Keychain Access and set **Trust → Code Signing → Always Trust** (enter your admin password
if prompted). A self-signed certificate is listed in the Keychain immediately but is not
valid for signing until it is trusted. Then sign local builds with:

```sh
./scripts/sign-local.sh --check        # verify the identity exists and is trusted (read-only)
./scripts/sign-local.sh                # codesign + verify the built .app
```

`sign-local.sh` never creates, imports, or trusts certificates and never writes to the
Keychain; it only reads the identity lists from `security find-identity -p codesigning` and
`security find-identity -v -p codesigning`. If the identity is missing it prints the exact
Keychain Access creation and trust steps and exits with status `2` without changing
anything; if the certificate is listed but untrusted it prints the Trust step and exits `2`
as well. Set `SIGNING_IDENTITY="My Local Cert"` to use another identity, and pass an
optional `.app` path to sign a specific bundle.

Signing enables the hardened runtime (`codesign --options runtime`); after installing, launch
the signed app and start/stop one recording to confirm it launches and captures audio.

Install the signed app to `/Applications`:

```sh
rm -rf "/Applications/AI Notetaker.app"
cp -R "src-tauri/target.nosync/release/bundle/macos/AI Notetaker.app" "/Applications/AI Notetaker.app"
open "/Applications/AI Notetaker.app"
```

Keeping the same signing identity **and** installing at `/Applications/AI Notetaker.app`
preserves Microphone, System Audio, and Calendar grants across rebuilds, and keeps MCP
`--mcp-stdio` paths stable at
`/Applications/AI Notetaker.app/Contents/MacOS/ai-notetaker`.

**Optional Developer ID signing and notarization.** Export credentials in the environment
before running `scripts/release-macos.sh`; never commit them.

- `APPLE_SIGNING_IDENTITY` — Developer ID Application identity. Tauri is invoked with
  `--config '{"bundle":{"macOS":{"signingIdentity":null}}}'` so it uses this variable instead
  of the hardcoded `"-"`; the script verifies the signed `.app` and signs the `.dmg` if it is
  not already signed.
- `APPLE_NOTARY_PROFILE` — `notarytool` Keychain profile (preferred), **or** all three of
  `APPLE_ID`, `APPLE_TEAM_ID`, and `APPLE_APP_SPECIFIC_PASSWORD`.
- When a notarization mode is configured, the script runs
  `xcrun notarytool submit <dmg> … --wait` and `xcrun stapler staple <dmg>`. Otherwise it
  logs that Developer ID signing/notarization was skipped and points to `sign-local.sh`.
  `--dry-run` reports the active mode without building, signing, or notarizing.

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
  keys permissions to the app's signature, use `scripts/sign-local.sh` with a stable local
  identity and install to `/Applications/AI Notetaker.app` so Microphone, System Audio, and
  Calendar grants survive rebuilds. Distribution to other Macs requires your own Developer
  ID signing and notarization via the environment variables in
  [Release packaging](#release-packaging-local-tcc-preserving-signing-and-applications-install).
  Move the `.app` to Applications before using MCP, since App Translocation changes its
  path.
- **iCloud folders:** `*.nosync/`, `node_modules/`, and build outputs are gitignored so
  iCloud Drive does not upload them. If the repository lives under iCloud Drive (for
  example `~/Documents`), iCloud can evict local copies of `node_modules` or build files to
  save space, which breaks `npm`/Vite or Rust builds; reinstall with `npm install`, run
  `brctl download` on the affected files, or keep the checkout in a non-iCloud folder.
  Keep `src-tauri/target.nosync` and `.toolchain.nosync` local.

## Documentation

- [Architecture](docs/ARCHITECTURE.md) — data flow, decision records, and footprint per phase.
- [Status](docs/STATUS.md) — completed work, manual checks, and later-phase items.
