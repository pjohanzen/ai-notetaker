# AI Notetaker

AI Notetaker is a local-first, bot-free macOS desktop app for meeting notes and all-day voice capture. It records both sides of a call without a meeting bot or virtual audio driver, transcribes with cloud or on-device speech engines, and keeps notes as plain Markdown files backed by a local SQLite index — built for people who want their meeting history to stay on their own Mac.

![macOS 14.2+](https://img.shields.io/badge/macOS-14.2%2B-lightgrey?style=flat-square)
![Tauri v2](https://img.shields.io/badge/Tauri-v2-blue?style=flat-square)
![Rust 2024](https://img.shields.io/badge/Rust-2024-orange?style=flat-square)
![React 19](https://img.shields.io/badge/React-19-blue?style=flat-square)
![TypeScript](https://img.shields.io/badge/TypeScript-3178C6?style=flat-square)
![Tailwind CSS v4](https://img.shields.io/badge/Tailwind%20CSS-v4-06B6D4?style=flat-square)
![SQLite FTS5](https://img.shields.io/badge/SQLite-FTS5-003B57?style=flat-square)

## Key Features

- **Bot-free dual-track capture.** Records microphone input through Core Audio HAL alongside system audio from a macOS 14.2+ private process tap — no virtual audio driver and no bot joining the call. Includes silence gating, optional speaker-bleed suppression, and stereo AAC `.m4a` output (`L` = you, `R` = others).
- **Cloud or on-device speech-to-text.** Deepgram streaming and batch transcription (`nova-3`) in Cloud Fast mode, on-device `whisper.cpp` with Metal, or the native Apple `SpeechAnalyzer` / `SpeechTranscriber` framework on macOS 26+ (weak-linked so the app still launches on macOS 14.2+). Includes 32 languages plus detection, a personal vocabulary glossary, and non-destructive re-transcription that preserves the stereo layout.
- **Markdown vault + hybrid cross-meeting memory.** Notes live in plain `.md` files with YAML frontmatter, with two-way sync for outside edits through an FSEvents watcher. SQLite FTS5 provides keyword search, with optional embedding-backed vector search on top. Ask Memory answers with grounded `[MM:SS]` citations that replay the audio, Spaces map to vault folders, and the Audio Inbox imports dropped recordings without ever modifying them.
- **All-day voice utility.** Lazy-loaded `Cmd+K` Command Palette; a cross-meeting Commitments Hub with tombstone-safe dismissal and jump-to-audio; one-click, microphone-only Quick Voice Memos from the menu bar; and opt-in Local Voice Typing. Voice Typing is off by default, never prompts for Accessibility unless you explicitly request it, uses local STT engines only, pastes into the frontmost app when Accessibility is granted (restoring the previous clipboard afterward), and otherwise leaves the transcript on the clipboard as an automatic fallback.
- **Local workflows & integrations.** A read-only local MCP server over stdio (`--mcp-stdio`) for Claude Desktop and other MCP clients; four built-in Recipes plus custom ones; HMAC-SHA256 signed webhooks with Keychain-stored secrets; EventKit calendar briefs, agendas, and Join & Record; a quiet live co-pilot backed by local FTS5 recall (no model call); Docs/Slack rich clipboard copy and Markdown export; and a Health panel in Settings with canary-tested redacted diagnostics export.

**Planned / Future (not built yet):** mobile companion app, end-to-end encrypted sync between devices, and team workspaces (see [docs/STATUS.md](docs/STATUS.md)). Flows that depend on real hardware, cloud API keys, or Apple Developer credentials are tracked there as manual verification items rather than automated checks.

## Privacy & Footprint Highlights

- **Local-Only is enforced where data leaves.** `src-tauri/src/privacy.rs` gates every cloud path (live transcription, enhancement, memory answers, embeddings, recipes, webhooks) rather than relying on UI toggles. Local-Only never falls back to the cloud: with no local model downloaded, a meeting still records and the UI explains why there is no transcript. A meeting recorded in Local-Only keeps that status for cloud embedding, enhancement, quoting, re-transcription, and webhooks regardless of the current mode.
- **Write-only secret storage.** Deepgram, Anthropic, OpenAI-compatible, and Embeddings API keys live in the macOS Keychain. Settings can save, replace, or remove a key and show whether one is set, but no command returns a stored key. The Embeddings key has its own Keychain slot, so a language-model key is never sent to another host. Webhook signing secrets and header values are stored the same way.
- **No unsolicited Accessibility prompt.** Accessibility is checked without prompting for status, health, and diagnostics reads; only an explicit Local Voice Typing request can trigger the macOS prompt. Voiceprints are biometric data: they are created only when you name a speaker, never leave the Mac, and are deleted with the speaker.
- **Redacted diagnostics.** The Health panel exports a report covering permission states, default audio device names, vault/inbox status with redacted paths, MCP install/translocation flags, privacy and local STT settings, installed model IDs, secret-configured booleans, SQLite integrity and schema version, and Apple Speech availability. It never includes API keys, Keychain values, transcript or note text, audio, calendar events, webhook payloads, or full filesystem paths. Canary tests assert that private values never appear in the output.
- **No bundled heavy dependencies.** No ML weights, FFmpeg, server, or sidecar binary are packaged. The app uses macOS's system SQLite (`/usr/lib/libsqlite3.dylib`), system speech assets, and system frameworks; optional models are downloaded only on request from Settings.

Measured on the latest release build (2026-12-25; sources: [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) and [docs/STATUS.md](docs/STATUS.md)):

| Measure | Value |
|---|---|
| `.app` bundle | 10.80 MiB (11,060 KiB; 12 MiB ceiling) |
| `.dmg` installer | 5.66 MiB (5,662,344 bytes) |
| Main executable | 10.31 MiB (10,812,512 bytes) |
| JavaScript loaded at startup | 105.80 kB gzip (115 kB budget) |
| JavaScript loaded on demand | 87.3 kB gzip across 30 lazy chunks |
| Idle app process | 31–32 MB memory footprint (25–40 MB target) |
| Crates in `Cargo.lock` | 498 |
| Bundled ML weights / FFmpeg / SQLite | none |

## Tech Stack & Architecture

| Layer | Stack |
|---|---|
| Desktop shell | Tauri 2 (`tauri` 2.13.1, `tauri-plugin-dialog` 2.9.0), Rust 2024 edition, minimum Rust 1.94 |
| Frontend | React 19.3, TypeScript 7.1, Vite 8.4, Tailwind CSS 4.3, Zustand 5.1 |
| Frontend tests | Vitest 5.1, Testing Library React 16.3, jsdom |
| Storage | Markdown vault with YAML frontmatter (`serde_yaml_ng`); system SQLite via `rusqlite` 0.44 (FTS5, no bundled SQLite); vectors stored as `f32` BLOBs and compared in plain Rust |
| Audio capture | Core Audio HAL input and private process taps (`objc2-core-audio`, `objc2-audio-toolbox`, `objc2-av-foundation`), bounded `ringbuf`, stereo AAC `.m4a` |
| Speech-to-text | Deepgram `nova-3` over `reqwest` + `tokio-tungstenite` (rustls with `aws-lc-rs`); `whisper-rs` 0.16 with Metal; weak-linked `Speech.framework` bridge in Swift (`SpeechAnalyzer` / `SpeechTranscriber`, macOS 26+) |
| Speakers | Core ML (`objc2-core-ml`) with the on-demand WeSpeaker ResNet34 voiceprint model; grouping in Rust |
| Calendar & local sync | EventKit (`objc2-event-kit`); FSEvents via `notify` 8; Carbon hotkeys via `global-hotkey` 0.11; Tauri tray icon |
| Integrations | `rmcp` 3.17.0 (`server` + stdio transport only); HMAC-SHA256 webhooks via `aws-lc-rs`; rich copy via `pulldown-cmark` 0.13 |
| Secrets | macOS Keychain via `security-framework` 3.7 |

Simplified data flow:

```
 mic ─────► Core Audio HAL input ──┐
                                   ├─► bounded ringbuf ─► capture worker ─► stereo AAC .m4a (L = me, R = others)
 system ──► private process tap ───┘                           │
                                                               ├─► resample, VAD, meters ─► 16 kHz frames
                                                               │        └─► privacy.rs gate ─► Deepgram / local STT (per track)
                                                               └─► levels ─► React UI

 React UI ◄── events ── session.rs ◄── SttEvent (bounded)
    │
    └── commands.rs ─┬─► Markdown vault (.md + YAML frontmatter) ◄─► FSEvents watcher (outside edits)
                     └─► SQLite (FTS5, vectors, transcripts, commitments)
                                ├─► Ask Memory, Commitments Hub, Recipes, co-pilot recall
                                ├─► EventKit calendar briefs and Join & Record
                                ├─► HMAC-SHA256 signed webhooks
                                └─► read-only MCP server (--mcp-stdio)
```

Design decisions, invariants, and Vault format details are in [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md).

## Getting Started

### Prerequisites

- **macOS 14.2 or later.** Process taps require 14.2. The optional Apple Speech engine requires macOS 26+.
- **Xcode Command Line Tools** (`xcode-select --install`): provides `swiftc` (used by `build.rs` to compile the Speech bridge) and system SDK headers.
- **Node.js** (includes npm).
- **Rust 1.94+** (`rust-version = "1.94"` in `src-tauri/Cargo.toml`). `source scripts/env.sh` prepends the workspace-local `.toolchain.nosync` Rust toolchain to `PATH` when present; otherwise your installed toolchain is used.
- **CMake**: required at build time for `whisper.cpp` (`whisper-rs`); not needed at runtime. The workspace-local toolchain directory also provides CMake when present.

### Clone, Install, Run

```sh
git clone https://github.com/pjohanzen/ai-notetaker.git
cd ai-notetaker
npm install
source scripts/env.sh && npx tauri dev
```

If the checkout lives inside iCloud Drive (for example under `~/Documents`), iCloud can evict `node_modules` or build files to save space, which breaks Vite and Rust builds. Keep the checkout in a non-iCloud folder, or restore files with `brctl download node_modules` / reinstall with `npm install`. Build output goes to `src-tauri/target.nosync` (set in `src-tauri/.cargo/config.toml`) so iCloud does not sync it.

### Configuration & Environment Variables

**Runtime API keys** are not read from `.env` files. Enter them in Settings; they are stored in the macOS Keychain under service `com.ainotetaker.desktop` in separate slots for Deepgram, Anthropic, OpenAI-compatible LLM, and Embeddings. Local-Only operation (on-device transcription and local models) needs no API keys. Settings also manages the optional local models (Whisper models, WeSpeaker ResNet34, Apple Speech assets), which are downloaded on request.

**Build and release scripts** read the following optional environment variables. No real credentials belong in the repository; export them only in your shell for the command that needs them.

| Variable | Used by | Required? | Purpose |
|---|---|---|---|
| `SIGNING_IDENTITY` | `scripts/sign-local.sh` | Optional; defaults to `AI Notetaker Local Dev` | Local code-signing identity from your login Keychain, used for TCC-preserving builds. |
| `CARGO_BUILD_JOBS` | `scripts/release-macos.sh` | Optional; defaults to `2` | Caps parallel Rust build jobs to keep memory use down. |
| `APPLE_SIGNING_IDENTITY` | `scripts/release-macos.sh` | Optional | Developer ID Application identity. When set, Tauri is invoked with `signingIdentity: null` so it uses this variable, and the script verifies the `.app` and signs the `.dmg` if needed. |
| `APPLE_NOTARY_PROFILE` | `scripts/release-macos.sh` | Optional (preferred notarization mode) | `notarytool` Keychain profile name; takes precedence over Apple ID credentials. |
| `APPLE_ID` | `scripts/release-macos.sh` | Optional; must be set together with `APPLE_TEAM_ID` and `APPLE_APP_SPECIFIC_PASSWORD` | Apple ID for `notarytool` when no profile is set. |
| `APPLE_TEAM_ID` | `scripts/release-macos.sh` | Optional; part of the three-variable Apple ID set | Apple Developer team ID. |
| `APPLE_APP_SPECIFIC_PASSWORD` | `scripts/release-macos.sh` | Optional; part of the three-variable Apple ID set | App-specific password for `notarytool`; read from the environment, never stored. |

Without credentials, `release-macos.sh` keeps the local ad-hoc signed build (`signingIdentity: "-"`) and skips notarization. A partial Apple ID set is treated as incomplete and skipped with a message. Both scripts honor `CARGO_TARGET_DIR` if set.

### Local TCC-Preserving Signing, `/Applications` Install & `.dmg` Release

Release builds write `AI Notetaker.app` to `src-tauri/target.nosync/release/bundle/macos/` and the installer to `src-tauri/target.nosync/release/bundle/dmg/`.

```sh
./scripts/release-macos.sh --dry-run   # pre-flight checks + signing/notarization readiness; builds nothing
./scripts/release-macos.sh             # build .app + .dmg, report sizes and SHA-256 checksums
```

`release-macos.sh` checks for `node`, `npm`, `cargo`, `swiftc`, `src-tauri/entitlements.plist`, `src-tauri/icons/icon.icns`, `node_modules` with the local Tauri CLI, and iCloud-dataless files in `node_modules`; then runs `npx tauri build --bundles app,dmg`. On completion it prints `.app` and `.dmg` sizes in MiB plus SHA-256 sums for the `.dmg` and the main executable.

macOS ties Microphone, System Audio, and Calendar permissions (TCC) to the app's code signature and location. Ad-hoc signatures change on every rebuild, so macOS treats each rebuild as a new app. Create a local certificate once: **Keychain Access → Certificate Assistant → Create a Certificate…**, name `AI Notetaker Local Dev` (or your `SIGNING_IDENTITY`), Identity Type **Self Signed Root**, Certificate Type **Code Signing**, keychain `login`. Then double-click the certificate, open **Trust**, and set **Code Signing** to **Always Trust** (admin password required). A self-signed certificate is listed immediately but is not valid for signing until trusted.

```sh
./scripts/sign-local.sh --check                              # verify identity exists and is trusted (read-only)
./scripts/sign-local.sh                                      # codesign + verify the built .app
./scripts/sign-local.sh "path/to/AI Notetaker.app"           # sign a specific bundle
```

`sign-local.sh` never creates, imports, or trusts certificates and never writes to the Keychain. It only reads `security find-identity -p codesigning` and `security find-identity -v -p codesigning`. If the identity is missing or untrusted, it prints the exact Keychain Access steps and exits with status `2` without changing anything. It signs with the hardened runtime (`codesign --force --deep --options runtime --entitlements src-tauri/entitlements.plist`) and verifies with `codesign --verify --deep --strict --verbose=2`. The default bundle is `src-tauri/target.nosync/release/bundle/macos/AI Notetaker.app` (falling back to `src-tauri/target/release/...`).

Install the signed app to `/Applications`:

```sh
rm -rf "/Applications/AI Notetaker.app"
cp -R "src-tauri/target.nosync/release/bundle/macos/AI Notetaker.app" "/Applications/AI Notetaker.app"
open "/Applications/AI Notetaker.app"
```

(If `/Applications` is not writable by your user, prefix `rm` and `cp` with `sudo`.) Keeping the same signing identity **and** installing at `/Applications/AI Notetaker.app` preserves Microphone, System Audio, and Calendar grants across rebuilds, and keeps the MCP executable path stable. After installing, launch the app and start/stop one recording to confirm capture works.

For Developer ID distribution, set `APPLE_SIGNING_IDENTITY` and either `APPLE_NOTARY_PROFILE` or all three of `APPLE_ID`, `APPLE_TEAM_ID`, and `APPLE_APP_SPECIFIC_PASSWORD` before running `release-macos.sh`; the script then signs, submits with `xcrun notarytool submit … --wait`, and staples with `xcrun stapler staple …`.

### Local MCP Server (`--mcp-stdio`)

The MCP server is the app binary itself, dispatched before Tauri starts: no window, WebView, or port, and it exits when the client closes stdin. Settings → Integrations shows the exact configuration for the current executable path (with a Copy button) and includes a live self-test. A typical client configuration:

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

The server opens SQLite read-only (`query_only`), never migrates, and never opens vault files, the Keychain, EventKit, recordings, or the network. Tools: `search_meetings`, `get_meeting`, `list_commitments`, `list_speakers`, and `get_upcoming_brief`. Search is keyword-only (FTS5). Local-Only meetings are hidden from MCP clients by default; Settings → Integrations can opt them in (`mcp_allow_local_only`, read on every tool call). Move the app to `/Applications` before configuring MCP so App Translocation does not change the binary path.

## Project Structure

```
.
├── src/                       # React 19 + TypeScript frontend
│   ├── components/            # AppShell, NotesEditor, CommandPalette, CommitmentsHub, Settings tabs, ...
│   ├── hooks/
│   ├── lib/                   # citations, search, spaces, time, clipboard, errors, ...
│   ├── stores/                # Zustand stores (app, recording, transcript, memory, player, ...)
│   ├── types/                 # Typed IPC commands and events
│   ├── main.tsx
│   └── styles.css
├── src-tauri/                 # Rust backend and Tauri v2 configuration
│   ├── src/
│   │   ├── audio/             # Core Audio HAL capture, process tap, recording
│   │   ├── calendar/          # EventKit access, briefs, Join & Record
│   │   ├── copilot/           # Quiet live co-pilot (local recall)
│   │   ├── detect/            # Meeting detection from Core Audio state
│   │   ├── diagnostics/       # Health report and redaction
│   │   ├── dictation/         # Opt-in Local Voice Typing
│   │   ├── export/            # Rich copy and Markdown export
│   │   ├── inbox/             # Audio Inbox import pipeline
│   │   ├── llm/               # Enhanced notes, prompt grounding, providers
│   │   ├── mcp/               # Read-only stdio MCP server
│   │   ├── memory/            # Chunks, hybrid search, answers, commitments
│   │   ├── recipes/           # Built-in and custom recipes
│   │   ├── speakers/          # Core ML voiceprints and voice grouping
│   │   ├── storage/           # Vault files, SQLite, settings
│   │   ├── stt/               # Deepgram, whisper.cpp, Apple Speech, glossary
│   │   ├── tray/              # Menu bar item and global hotkey
│   │   ├── watcher/           # FSEvents vault watcher
│   │   ├── webhooks/          # HMAC-SHA256 signed deliveries
│   │   ├── commands.rs        # IPC commands
│   │   ├── contracts.rs       # Shared types, events, and limits
│   │   ├── privacy.rs         # Local-Only enforcement for every network path
│   │   ├── secrets.rs         # macOS Keychain storage
│   │   ├── session.rs         # Live recording session
│   │   ├── main.rs            # Binary entry; dispatches --mcp-stdio and model helper flags
│   │   └── lib.rs             # Tauri wiring and helper dispatch
│   ├── migrations/            # SQLite schema v1–v6 (0001 … 0006)
│   ├── swift/                 # SpeechAnalyzerBridge.swift (weak-linked Speech.framework)
│   ├── capabilities/          # Tauri permission capabilities
│   ├── icons/                 # App and menu bar icons
│   ├── entitlements.plist
│   ├── Info.plist
│   ├── Cargo.toml / Cargo.lock
│   ├── build.rs
│   └── tauri.conf.json
├── scripts/
│   ├── env.sh                 # Workspace-local Rust/CMake toolchain on PATH
│   ├── sign-local.sh          # TCC-preserving local codesign
│   └── release-macos.sh       # .app + .dmg build, optional Developer ID/notarization
├── docs/
│   ├── ARCHITECTURE.md        # Data flow, engineering decisions, footprint
│   └── STATUS.md              # Completed scope, verified results, manual checks
├── package.json
├── package-lock.json
├── vite.config.ts
├── tsconfig.json
├── index.html
└── README.md
```

## Scripts & Quality Checks

Run from the repository root (source `scripts/env.sh` first if you use the workspace-local Rust toolchain):

```sh
npm run dev                                                    # Vite dev server
npm run typecheck                                              # tsc --noEmit
npm test                                                       # vitest run
npm run build                                                  # tsc --noEmit && vite build

(cd src-tauri && cargo fmt --check)                            # Rust formatting
(cd src-tauri && cargo clippy --all-targets -- -D warnings)    # Rust lints
(cd src-tauri && cargo test --lib)                             # Rust unit/integration tests

bash -n scripts/sign-local.sh scripts/release-macos.sh         # shell syntax checks
```

| Command | What it checks |
|---|---|
| `npm run typecheck` | TypeScript type checking with `tsc --noEmit` |
| `npm test` | Vitest suite (React Testing Library + jsdom) |
| `npm run build` | Type check plus production frontend build |
| `cargo fmt --check` | Rust formatting |
| `cargo clippy --all-targets -- -D warnings` | Rust lints, warnings treated as errors |
| `cargo test --lib` | Rust test suite |
| `bash -n scripts/sign-local.sh scripts/release-macos.sh` | Shell syntax of the signing and release scripts |
| `./scripts/release-macos.sh --dry-run` | Pre-flight checks and signing/notarization readiness report |

## License & Third-Party Attribution

No open-source license file is currently included in this repository. All rights are reserved unless a license is added later.

Optional models are downloaded on user request from Settings and are never bundled with the app: local Whisper models for `whisper.cpp`, and WeSpeaker ResNet34 (CC-BY-4.0) for Core ML voiceprints, credited in the UI. Apple's `Speech.framework` assets are installed through the system `AssetInventory` on macOS 26+ and add no bundled weights. Core Audio, EventKit, Core ML, and Speech are system frameworks provided by macOS.
