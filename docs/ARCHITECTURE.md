# Architecture

A local-first macOS desktop app: one Tauri v2 process, no server, no sidecar binaries.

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
| `src-tauri/migrations/0001_init.sql` | SQLite schema |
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
set. No command returns one.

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

## Verified against official docs (2026-12-23)

- Deepgram closes an idle `/v1/listen` socket after about 12 s without a frame (`NET-0001`).
  It asks for a KeepAlive **text** frame every 3 to 5 s.
- `keywords` is not available on Nova-3; `keyterm` replaces it.
- `diarize=true` is deprecated. Use `diarize_model=latest`. `v2` is rejected on streaming.
- macOS process taps need 14.2 or later. The system SQLite includes FTS5.

## Footprint (Phase 1 complete, 2026-12-23)

| Measure | Wave 0 baseline | Phase 1 final | Target |
|---|---|---|---|
| Release binary | 4.11 MB | 5.58 MB | under 15 MB |
| `.app` bundle | 3.66 MB | 5.59 MB | under 15 MB |
| Frontend JavaScript, gzipped | 68 kB | 123.16 kB | under 130 kB |
| Frontend CSS, gzipped | — | 5.59 kB | — |
| Idle memory, app process | 29 MB | 26 MB | — |
| Idle memory, WebKit helper processes | 45 MB (27 + 12 + 6) | 59.5 MB (38 + 15 + 6.5) | — |
| Idle memory, total | 74 MB | ~85.5 MB | 40 to 80 MB |

macOS runs the web view in separate processes, so the app process alone understates memory.
The Rust process itself is 26 MB; total with macOS WebKit helpers is ~85.5 MB idle.

TLS uses rustls with aws-lc. `ring` would save 0.5 MB, but rustls deprecated it because it
has no post-quantum key exchange.
