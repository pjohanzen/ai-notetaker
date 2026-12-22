# Architecture

A local-first macOS desktop app built with Tauri v2: no server, no sidecar binaries. Local
models run in a short-lived second copy of the app itself.

```
 mic ─────► HAL input ──┐                                ┌─► stereo AAC .m4a (L = me, R = others)
                        ├─► ringbuf ─► capture worker ───┤
 system ──► process tap ┘   (bounded)   resample, VAD,   ├─► 16 kHz frames ─► Deepgram (one socket per track)
                                        meters           └─► levels at 12.5 Hz ─► UI
                                                                    │
 React UI ◄── events ── session.rs ◄── SttEvent (bounded) ◄─────────┘
    │                      │
    └── commands.rs ───────┴──► storage: vault .md files + SQLite FTS5
```

## Contract files (architect-owned, read-only for workers)

| File | Holds |
|---|---|
| `src-tauri/src/contracts.rs` | Shared types, traits, event names, limits |
| `src-tauri/src/{commands,session,lib,main}.rs` | IPC commands, live session, startup |
| `src-tauri/src/{insights,agenda}.rs` | Phase 2 commands and background work |
| `src-tauri/src/helper.rs`, `audio/reader.rs`, `storage/people.rs` | Shared by several Phase 2 tracks |
| `src-tauri/migrations/` | SQLite schema, one file per version, never edited after release |
| `src-tauri/build.rs`, `.cargo/config.toml`, `scripts/env.sh` | Native build settings |
| `src-tauri/Cargo.toml` | Crates and features (exception: see its macOS bindings block) |
| `src-tauri/tauri.conf.json`, `capabilities/`, `entitlements.plist` | App, CSP, permissions |
| `src/types/ipc.ts` | Typed commands and events for the UI |
| `src/styles.css`, `src/main.tsx` | Design tokens, entry point |
| `package.json`, `vite.config.ts`, `tsconfig.json` | Frontend toolchain |

## Decisions that are easy to get wrong

**Meeting time is the only clock.** Silence gating means Deepgram receives less audio than
was recorded, so its timestamps run slow. Every `AudioFrame` carries the meeting time of
its first sample, and the STT client maps Deepgram's stream time back through that. A
citation that skips this step points at the wrong moment.

**One WebSocket per track.** The tracks are gated independently, and `me` versus `others`
is known from the source, so it is never inferred by diarization. Only `others` is
diarized.

**Notes live in the vault, the rest in SQLite.** The `.md` file is the source of truth for
note text and is re-read on open. Transcript, anchors and settings live in SQLite.

**Raw and enhanced notes are separate sections with separate writers.** Neither write path
can touch the other section.

**Citations** are `[MM:SS]` with uncapped minutes, so 1h15m30s is `[75:30]`.

**Nothing blocks the audio path.** Callbacks only push to a ring buffer. A full channel
drops frames and reports it; it never grows.

**Keys go in, never out.** The UI can save, replace or remove a key and see whether one is
set. No command returns one. The embeddings key has its own Keychain slot, so a language
model key is never sent to a different host.

## Phase 2 decisions

**Local models live in a helper process.** Measured on whisper.cpp: after a model is dropped
in-process, 60 MB or more stays resident and grows with every load. So the app starts its
own executable with `--model-helper whisper|voice`, talks to it over pipes, and ends it after
5 idle minutes. The operating system then takes all of the memory back. It also means a
crash in native model code cannot take a live recording down. Nothing extra is bundled.

**whisper.cpp through `whisper-rs` 0.16 with Metal.** It adds about 2 MB. It needs `cmake` and
the Xcode command line tools at build time, not at run time. `GGML_NATIVE=OFF` with a fixed
CPU baseline matters: the default compiles for the machine doing the build, and that app
would crash on an older Mac.

**Voiceprints use Core ML**, which macOS already has, so no inference runtime is added. The
model is WeSpeaker ResNet34 (CC-BY-4.0, credited in the UI). Clips shorter than its 10 s
window must be repeated to fill it. Padding with silence gave wrong-person matches at 0.93.

**Vectors are `f32` BLOBs compared in plain Rust.** `sqlite-vec` was rejected: it has to be
compiled against and registered with a private SQLite build, and this app uses the one in
macOS. A year of meetings is a few tens of thousands of short vectors, which a linear scan
covers in milliseconds. Vectors from different models are never compared.

**Search always works.** Without an embedding model, or when it fails, memory uses keyword
ranking (FTS5 BM25) and says so. No vector is ever made up.

**Privacy is checked where data leaves, not in the UI.** `privacy.rs` decides, and every
network path asks it. Local-Only never falls back to the cloud: with no local model
downloaded, a meeting records without a transcript and the UI says why. A provider name is
not proof of locality, since Ollama can use a remote address or a cloud-hosted model.

**A meeting recorded in Local-Only stays that way.** The mode is one switch for the whole app,
so each meeting also remembers it. Later, in Cloud Fast, such a meeting is never embedded by a
cloud provider, and enhancing it or quoting it in an answer asks first, as it would have in
Local-Only. `Store::settings_for` is the one place that decides.

**Voices are compared as groups, never clip against clip.** With 8 synthetic voices, 55% of
1 s clips from the *same* person scored under 0.55 against each other, while different people
reached 0.65. `speakers/grouping.rs` therefore starts from clips of 2 s or more, joins groups by
the average of their clips, and only then places the shorter ones. Someone with under 4 s of
speech in a transcript without speakers stays "Others". Every threshold here comes from
synthetic voices, so real calls may need them adjusted.

**Voiceprints are biometric data.** One is stored only when a person names a speaker. It
never leaves the Mac, and deleting the speaker deletes it.

**Calendar access is read-only in practice and local.** EventKit reads what Calendar.app
already has, so there is no OAuth. Briefs quote stored notes; no model writes them.

## Vault file format

```markdown
---
id: 0b9c…
title: Weekly sync
created_at: 2026-01-05T09:00:00Z
duration_sec: 1830
audio_path: /Users/…/Library/Caches/com.ainotetaker.desktop/audio/0b9c….m4a
audio_expires_at: 2026-01-19T09:30:30Z
status: ready
---

## My Notes

<!-- notetaker:raw:start -->
- ask about budget
<!-- notetaker:raw:end -->

## Enhanced Notes

<!-- notetaker:enhanced:start -->
- Budget is approved through Q2 [12:34]
<!-- notetaker:enhanced:end -->
```

The comment markers delimit the sections, so notes may contain any heading. The Enhanced
section is absent until notes are enhanced. Text a person adds outside the markers, and
unknown frontmatter keys, survive every save.

## Verified against official docs and installed sources (2026-12-23)

- Deepgram closes an idle `/v1/listen` socket after about 12 s without a frame (`NET-0001`).
  It asks for a KeepAlive **text** frame every 3 to 5 s.
- `keywords` is not available on Nova-3; `keyterm` replaces it.
- `diarize=true` is deprecated. Use `diarize_model=latest`. `v2` is rejected on streaming.
- macOS process taps need 14.2 or later. The system SQLite includes FTS5.
- Reading events needs `NSCalendarsFullAccessUsageDescription` and, under the hardened
  runtime, the `com.apple.security.personal-information.calendars` entitlement.
- Every occurrence of a repeating event has the same `eventIdentifier`.

## Footprint (Phase 2 complete, 2026-12-23)

| Measure | Wave 0 | Phase 1 | Phase 2 | Limit |
|---|---|---|---|---|
| `.app` bundle, as Tauri reports it | 3.66 MB | 5.58 MiB | 7.79 MiB | 20 MB |
| Frontend JavaScript, gzipped | 68 kB | 123.16 kB | 136.55 kB | 150 kB |
| Frontend CSS, gzipped | — | 5.59 kB | 5.94 kB | — |
| Idle memory, app process | 29 MB | 26 MB | 28 MB | 25 to 40 MB |
| Idle memory, WebKit processes | 45 MB | 59.5 MB | 51.5 MB (35 + 11 + 5.5) | — |
| Whisper Base helper, while in use | — | — | 102 to 149 MB | — |
| Voice helper, while in use | — | — | 25 MB | — |
| Memory left by either helper after it stops | — | — | 0 MB | 0 MB |
| Crates in `Cargo.lock` | — | 449 | 464 | — |

Memory is the footprint Activity Monitor shows (`footprint -p <pid>`). `ps` reports about 100 MB
for the same idle app, because it counts system libraries that every app shares. macOS runs the
web view in separate processes, so the app process alone understates the total.

Most of the growth is whisper.cpp with its Metal shaders. No model weights are bundled, and no npm
package was added.

TLS uses rustls with aws-lc. `ring` would save 0.5 MB, but rustls deprecated it because it
has no post-quantum key exchange.
