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

## Later phases

| Item | Status |
|---|---|
| Mobile companion app | FUTURE / OPTIONAL |
| End-to-end encrypted sync between devices | FUTURE / OPTIONAL |
| Team workspaces | FUTURE / OPTIONAL |
