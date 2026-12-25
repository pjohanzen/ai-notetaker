# Status

Labels: `COMPLETED`, `PLANNED`, `WAITING ON EXTERNAL PARTY`, `FUTURE / OPTIONAL`.
`COMPLETED` means merged and verified, not just written.

## Phase 1

| Item | Owner | Status |
|---|---|---|
| Wave 0: scaffold, contracts, schema, design tokens | Opus | COMPLETED |
| Wave 1: `storage-vault` | Helium worker (`a768928`) | COMPLETED |
| Wave 1: `macos-audio` | Helium worker (`201d3ca`) | COMPLETED |
| Wave 1: `stt-import` | Helium worker (`19ac0a7`) | COMPLETED |
| Wave 1: `frontend-ui` | Helium worker (`10a2ee0`) | COMPLETED |
| Wave 2: review, merge, wiring | Lead | COMPLETED |
| Wave 2: `llm-enhance` | Helium worker (`b2822b9`) | COMPLETED |
| Wave 2: integration and footprint audit | Lead | COMPLETED |
| Live Deepgram / LLM / TCC / hardware audio smoke tests | Manual | WAITING ON EXTERNAL PARTY |

## Phase 2

| Item | Owner | Status |
|---|---|---|
| Wave 0: contracts, schema v2, helper process, wiring, build settings | Opus | COMPLETED |
| Wave 1: `offline-stt` (whisper.cpp, model manager, privacy guard) | Helium worker | COMPLETED (`12d6925`) |
| Wave 1: `memory-index` (chunks, hybrid search, answers, commitments) | Helium worker | COMPLETED (`31c3079`) |
| Wave 1: `voiceprints` (speaker embedding, matching, naming) | Helium worker | COMPLETED (`6896924`) |
| Wave 1: `calendar-briefs` (EventKit, attendee matching, briefs) | Helium worker | COMPLETED (`a1e33b9`) |
| Wave 2: review, merge, wiring | Lead | COMPLETED |
| Wave 2: `phase2-ui` | Helium worker | COMPLETED (`6e0ce8e`) |
| Wave 2: integration and footprint audit | Lead | COMPLETED |
| Live microphone, calendar permission, model download and cloud key checks | Manual | WAITING ON EXTERNAL PARTY |

## Phase 3

| Item | Owner | Status |
|---|---|---|
| Wave 0: contracts, schema v4, `rmcp` check, stubs, wiring | Opus | COMPLETED (`7336a0f`) |
| Wave 1: `phase3-storage` (workflow storage, commitment tombstones) | Gemini Neon (Medium) worker | COMPLETED (`8f54358`) |
| Wave 1: `recipes-webhooks` (recipes, signed webhooks, delivery log) | Gemini Neon (Medium) worker | COMPLETED (`cdc64b4`) |
| Wave 1: `live-copilot-polish` (agenda, markers, recall, voice strictness) | Gemini Neon (Medium) worker | COMPLETED (`fe72163`) |
| Wave 1: `local-mcp` (`--mcp-stdio`, five read-only tools, self-test) | Gemini Neon (Medium) worker | COMPLETED (`499c1e2`) |
| Wave 2: review, merge, wiring | Lead | COMPLETED |
| Wave 2: `phase3-ui` | Gemini Neon (Medium) worker | COMPLETED (`46679a8`) |
| Wave 2: integration and footprint audit, live `--mcp-stdio` session | Lead | COMPLETED |
| Claude Desktop, Gemini for Mac and n8n against a real install | Manual | WAITING ON EXTERNAL PARTY |
| A live recording with the co-pilot on, and a recipe with a real model | Manual | WAITING ON EXTERNAL PARTY |

## Phase 3.5

The run's own log, with every model choice and failover, is `docs/swarm/phase3.5/OVERNIGHT_RUN.md`.

| Item | Owner | Status |
|---|---|---|
| Wave 0: plan, challenger review, contracts, conflict-checked saves | Opus, Gemini Neon challenger | COMPLETED (`02b9be2`) |
| Wave 1: `tray-detection` (menu bar item, global shortcut, detection) | Neon, then Claude Opus 5.5 worker | COMPLETED (`cae897f`) |
| Wave 1: `vault-watcher` (outside edits, self-write registry) | Neon, then Claude Opus 5.5 worker | COMPLETED (`baea48f`) |
| Wave 1: `export-clipboard` (rich copy, Markdown copy, `.md` export) | Neon, then Claude Sonnet 5.5 and 5.6 workers | COMPLETED (`d63bee5`) |
| Wave 2: `frontend-perf-layout` (on-demand loading, 820 px layout, settings, copy menu, banners) | Gemini Helium (High) worker | COMPLETED (`9010caa`) |
| Wave 3: backend QA, frontend and visual QA, re-check of unsaved notes | Gemini Neon (Medium) workers | COMPLETED (`1efc394`, `656b696`, `592e457`) |
| Final build, footprint audit, live checks | Lead | COMPLETED |
| Detection with real calls, paste into Docs and Slack, menu bar feel | Manual | WAITING ON EXTERNAL PARTY |

## Phase 4

The run's own log, with every model choice and failover, is `docs/OVERNIGHT_RUN.md`.

| Item | Owner | Status |
|---|---|---|
| Wave 0: plan, challenger review, contracts, migration 0005 | Opus, Gemini Neon challenger | COMPLETED (`42fcd84`) |
| Wave 1: `hardening` (quit flush, atomic export, the Mac's clock, watcher recovery) | Claude Sonnet 5.6 worker | COMPLETED (`cbbf17c`) |
| Wave 1: `spaces-join-calendar` (Spaces, moving meetings, scoped memory and MCP, join links) | Claude Sonnet 5.6 worker | COMPLETED (`19afcf9`) |
| Wave 1: `audio-inbox` | Claude Sonnet 5.6 worker, Opus | COMPLETED (`eb7b2dc`) |
| Wave 1: `audio-glossary-retranscribe` (glossary, speaker bleed, language, transcribing again) | Claude Sonnet 5.6, Opus 5.5, then Gemini Helium (High) | COMPLETED (`efd9b6d` + `87d44c3`) |
| Wave 2: `phase4-frontend` | Claude Sonnet 5.6, Opus 5.5, then Gemini Helium (High) | COMPLETED (`d01298e` + `91e3574`) |
| Wave 3: backend QA, frontend and visual QA | Gemini Helium (High) workers | COMPLETED (`5e8dd26`, `8686a98`, fixes `2f0b882`) |
| Final build, footprint audit, live checks | Lead | COMPLETED |
| Speaker bleed on a real call, a Voice Memo through the inbox, Join & Record on a real invitation, Cmd+Q right after typing | Manual | WAITING ON EXTERNAL PARTY |

## Phase 5

Final audit and release build verified at `01bf13d` (merge of P5-C3A-D3) and recorded in the
final audit commit.

| Item | Owner | Status |
|---|---|---|
| Cycle 0: SDK Path A contracts, weak-linked Swift bridge, Apple Speech/Diagnostics stubs, IPC types | DeepSeek V4.1 Flash worker | COMPLETED (`d88fd04`) |
| Cycle 1: Apple Speech `SpeechTranscriber` live streaming and batch transcription with `AssetInventory` install; `get_health_report` and `export_redacted_diagnostics` with redaction policy; icons, `sign-local.sh`, `release-macos.sh`, DMG target | DeepSeek V4.1 Flash workers | COMPLETED (`9e61be7`) |
| Cycle 2: Settings → Transcription local engine (Whisper default, Apple Speech opt-in) with honest availability states and asset download; lazy Settings Health tab with redacted diagnostics export | DeepSeek V4.1 Flash worker | COMPLETED (`5a0e13b`) |
| Cycle 3 part 1: diagnostics redaction hardening and adversarial tests (P5-C3A-D1, D2 fixed); scroll Saved line into view (P5-C2-D1) | DeepSeek V4.1 Flash workers | COMPLETED (`07910e7`) |
| Cycle 3: bounded Apple Speech batch windows and Swift input backpressure/backpressure-aware session registry (P5-C3A-D3 fixed; P5-C3A-D4 closed by Swift session registry) | DeepSeek V4.1 Flash worker | COMPLETED (`01bf13d`) |
| Final release build, footprint, idle RAM, live `--mcp-stdio`, model helper exit and `tauri dev --no-watch` audit | DeepSeek V4.1 Flash (QA worker) | COMPLETED (`01bf13d` build; final audit commit) |
| Launch on macOS 14.2–25.x (`requires_macos26` fallback) | Manual | WAITING ON EXTERNAL PARTY — needs an older Mac |
| Real Developer ID signing and notarization run | Manual | WAITING ON EXTERNAL PARTY — requires Apple credentials |
| Live Apple Speech on macOS < 26 (asset download and transcription) | Manual | WAITING ON EXTERNAL PARTY — needs an older Mac |
| Live microphone / System Audio / Calendar permissions, real calls, cloud keys | Manual | WAITING ON EXTERNAL PARTY |

**Phase 5 measured results (at `01bf13d`, 2026-12-25):**

- Gate: `cargo fmt --check` pass; `cargo clippy --all-targets -- -D warnings` pass (0 warnings);
  `cargo test --lib` **606 passed, 0 failed, 9 ignored**; `npm run typecheck` pass;
  `npx vitest run --maxWorkers=2` **33 files, 287 tests passed, 0 failed**, 0 duplicate-key/act/focus
  warnings; `npm run build` entry `index-CNHNHnJc.js` **362.74 kB raw / 104.90 kB gzip**
  (`gzip -9` 103,659 bytes), under the 115 kB gate; 27 lazy JS chunks totaling 241.45 kB raw /
  80.16 kB gzip; `bash -n` both scripts pass; `./scripts/release-macos.sh --dry-run` exit 0;
  no manifest changes since `e28af73` (`package.json`, `package-lock.json`,
  `src-tauri/Cargo.toml`, `src-tauri/Cargo.lock`); no active `features = ["full"]` or bundled SQLite.
- Release bundle (`npx tauri build --bundles app,dmg`, ad-hoc `-`, no `APPLE_*` env vars):
  `.app` **10,932 KiB (10.67 MiB)** under the 12 MiB ceiling; `.dmg`
  **5,880,822 bytes (5.61 MiB)**; executable **10,680,032 bytes (10.19 MiB)**.
  SHA-256: `.dmg` `caa7f0baa34f884600b2872855cc7b7c204e5b35676cd174004bbb536eaf7f0e`,
  executable `e0dad3b649011781c0de481237ed2b5b8a1abd9421fc787bead0bdd8f6e52f65`.
  `Speech.framework` is `LC_LOAD_WEAK_DYLIB`; no non-system dylibs; no bundled weights
  (`.bin`, `.gguf`, `.onnx`, `.mlmodel*`); codesign adhoc/runtime, `--verify --deep --strict` valid.
  Crates: `498` in `Cargo.lock` (unchanged from Phase 4); `cargo tree -e normal --prefix none | sort -u | wc -l` = `398`.
- Runtime (throwaway HOME each run): idle Rust app **25.0 MB RSS / 30 MB footprint** at 20 s
  (target 25–40 MB); WebKit WebContent 7.2 MB RSS / 51 MB footprint, two Networking processes
  2.5 MB RSS each (6.7 MB and 6.4 MB footprint), GPU 6.5 MB RSS / 16 MB footprint; clean quit,
  no leftover app or WebKit process. `--model-helper whisper` ready, idle 10.6 MiB RSS / 2,064 KB
  footprint, exits 0 on stdin close, 0 MB retained (loaded-model footprint NOT MEASURED — no model
  download in throwaway HOME). Live `--mcp-stdio`: all smoke checks pass, Local-Only meeting hidden
  by default and refused, clean exit 0 on stdin close, both protocol lifecycles. `tauri dev --no-watch`:
  boots, schema 5 in throwaway HOME, no Rust panics or log errors, exits with no leftovers.
- Still unverified (external): launch on macOS 14.2–25.x needs an older Mac; real Developer ID
  signing and notarization run needs Apple credentials; live Apple Speech on macOS < 26.

## Phase 6

Final audit and release build verified at `bb1aeb0` (merge of Cycle 3A) and recorded in the
final audit commit.

| Item | Owner | Status |
|---|---|---|
| Cycle 0: Phase 6 contracts (`MeetingKind`, `CaptureMode`, Commitments Hub, Voice Typing, Settings/HealthReport), migration `0006_phase6_voice_memos.sql`, stubs, IPC types, architecture/roadmap docs | DeepSeek V4.1 Flash worker | COMPLETED (`49c3510`) |
| Cycle 1: Commitments Hub query, Quick Voice Memo mic-only capture and opt-in Local Voice Typing with diagnostics, wired into tray/hotkey/settings lifecycle | DeepSeek V4.1 Flash workers | COMPLETED (`c536cc8`) |
| Cycle 2: lazy `Cmd+K` Command Palette, Commitments Hub UI, Quick Voice Memo and Voice Typing settings/health UI | DeepSeek V4.1 Flash workers | COMPLETED (`0e3a7e8`) |
| Cycle 3A: adversarial Rust QA, Space filter fix, Voice Typing/Quick Voice Memo/hub/diagnostics hardening tests | DeepSeek V4.1 Flash worker | COMPLETED (`bb1aeb0`, worker commit `6fed2f2`) |
| Final release build, footprint, idle RAM, live `--mcp-stdio` and `tauri dev --no-watch` audit | DeepSeek V4.1 Flash (QA worker) | COMPLETED (`bb1aeb0` build; final audit commit) |
| Manual dogfooding: real `Cmd+K` navigation/search, Quick Voice Memo capture, Voice Typing paste into external macOS apps and Accessibility grant | Manual | WAITING ON EXTERNAL PARTY |

**Phase 6 measured results (at `bb1aeb0`, 2026-12-25):**

- Gate: `cargo fmt --check` pass; `cargo clippy --all-targets -- -D warnings` pass (0 warnings);
  `cargo test --lib` **653 passed, 0 failed, 9 ignored**; `npm run typecheck` pass;
  `npx vitest run --maxWorkers=2` **36 files, 319 tests passed, 0 failed** with 0 React
  warnings; `npm run build` exit 0 with entry `index-DOKMVfpn.js` **366.73 kB raw / 105.80 kB
  Vite gzip (`gzip -9` 104,573 bytes)**, under the 115 kB gate; lazy chunks
  `CommandPalette-X4FLD50-.js` 7.83 kB / 3.19 kB gzip, `CommitmentsHub-uDmt_oV6.js` 9.40 kB /
  2.93 kB gzip and `citations-CUE8THbu.js` 103.07 kB / 35.05 kB gzip; zero `DOMPurify`/`marked`
  library code in the entry chunk; `bash -n scripts/sign-local.sh scripts/release-macos.sh`
  pass; `git diff 809ff41..bb1aeb0 -- src-tauri/Cargo.toml src-tauri/Cargo.lock package.json
  package-lock.json` empty; `Cargo.lock` remains **498** crates; zero active
  `features = ["full"]`, zero bundled SQLite.
- Release bundle (`npx tauri build --bundles app,dmg`, ad-hoc `-`, no `APPLE_*` env vars):
  `.app` **11,060 KiB (10.80 MiB)** under 12 MiB; `.dmg` **5,662,344 bytes (5.66 MiB)**;
  executable **10,812,512 bytes (10.31 MiB)**. SHA-256: `.dmg`
  `c52942b8160f1c5b2160e84718e6073ca522647636c70d8891fe12dfa3403157`, executable
  `ad5cb540099f500d56b7557ce7ddbea35ebf14f394c5106f268b513236663f25`. `Speech.framework` is
  `LC_LOAD_WEAK_DYLIB`; zero non-system dylibs; system `/usr/lib/libsqlite3.dylib`; zero
  bundled ML weights; `codesign --verify --deep --strict` valid (adhoc/runtime).
- Runtime (throwaway HOME each run): idle Rust app **32 MB footprint** (31–32 MB across runs;
  96.8 MiB RSS final, target 25–40 MB footprint met); WebKit WebContent 39 MB footprint /
  40,064 KB RSS, GPU 16 MB / 18,992 KB RSS, Networking 6,480 KB / 7,520 KB RSS; clean quit,
  no leftover app or WebKit process. Live `--mcp-stdio`: **all 17 checks passed**, both 2025-11-25
  and 2026-07-28 lifecycles, Local-Only hidden by default and after opt-in visible without
  restart, session 1 took 21 ms with empty stderr, exit 0 on stdin close. `tauri dev --no-watch`:
  booted after 45 s (debug compile 43.18 s), throwaway schema 6, no Rust panics or log errors,
  clean exit with no leftover processes, port 1420 free, real data folder unchanged.
- Still unverified (external): live `Cmd+K`, Quick Voice Memo and Voice Typing paste into
  external macOS apps with a real Accessibility grant; launch on macOS 14.2–25.x; real
  Developer ID signing and notarization; live Apple Speech below macOS 26, hardware
  microphone/System Audio/Calendar permissions and cloud keys.

## Later phases

| Item | Status |
|---|---|
| Mobile companion app | FUTURE / OPTIONAL |
| End-to-end encrypted sync between devices | FUTURE / OPTIONAL |
| Team workspaces | FUTURE / OPTIONAL |
