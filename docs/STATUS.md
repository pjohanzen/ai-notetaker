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

## Later phases

| Item | Status |
|---|---|
| Local MCP server | FUTURE / OPTIONAL |
| CRM and webhook integrations | FUTURE / OPTIONAL |
| Live co-pilot | FUTURE / OPTIONAL |
| Mobile sync | FUTURE / OPTIONAL |
