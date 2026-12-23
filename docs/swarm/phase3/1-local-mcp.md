# Phase 3, worker 1: local-mcp

**You own:** `src-tauri/src/mcp/` (`mod.rs`, `commands.rs`, and any files you add there).
Nothing else.

**Read-only for you**, besides the table in `docs/ARCHITECTURE.md`: `src-tauri/Cargo.toml`
(rmcp is already added with `server` and `transport-io`; add no crate or feature), `lib.rs`
(the `--mcp-stdio` dispatch is wired), `contracts.rs` (`McpConfig`, `McpTestResult`,
`MCP_STDIO_FLAG`, `MCP_SERVER_NAME`, `CalendarCache`), everything under `storage/` and
`calendar/`, `privacy.rs`, `secrets.rs`.

Read "Phase 3 decisions" in `docs/ARCHITECTURE.md` first. The rmcp 3.17.0 source is in
`$CARGO_HOME/registry/src/index.crates.io-*/rmcp-3.17.0/`. There are no macros: implement
`rmcp::ServerHandler` by hand (`get_info`, `list_tools`, `call_tool`) and serve it with
`rmcp::ServiceExt::serve(handler, rmcp::transport::stdio())`. Remove the `use rmcp as _;`
line once rmcp is really used.

## The process (`run_stdio`)

- A current-thread tokio runtime (`Builder::new_current_thread().enable_all()`). Return 0 when
  the client closes stdin, 1 on a startup failure. stdout carries JSON-RPC only: every log
  line goes to stderr, and nothing you call may print to stdout.
- Data: `Store::open_read_only(&storage::default_db_path()?)`. When that fails (the app was
  never opened, or its database is another version), keep serving: `tools/list` still works,
  and each tool call tries to open it again and otherwise returns an error result with the
  store's message.
- Allowed reads: `Store::settings`, `Store::search_scoped`, `Store::calendar_cache`,
  `calendar::build_index_brief`, and your own SQL inside `Store::with_conn`.
- Forbidden: `Store::meeting` (it reads vault files and writes the index), any file outside
  the database, `secrets`, EventKit, recordings, any network call, any write. The reasons are in
  the architecture doc: macOS would attribute Calendar or Documents access to the client app.
- `get_info`: tools capability only. `server_info` name `ai-notetaker` (`MCP_SERVER_NAME`),
  title "AI Notetaker", version `env!("CARGO_PKG_VERSION")`. Short `instructions`: read-only
  access to the meetings on this Mac; Local-Only meetings are hidden unless the user allows
  them in Settings. Keep rmcp's default supported versions so both lifecycles work: the
  `initialize` handshake (2024-11-05 through 2025-11-25) and 2026-07-28 `server/discover` with
  `_meta`.

## Tools

All read-only. Each has a JSON Schema input (`type: object`, `properties`, `required`,
`additionalProperties: false`) and annotations `readOnlyHint: true`, `destructiveHint: false`,
`idempotentHint: true`, `openWorldHint: false`. Return the result as `structured_content` and
the same JSON as one text block, for clients that read only text. Bad arguments are a tool
error result (`isError: true`) with a message the model can act on, not a JSON-RPC error.

Privacy, on every call: `include_local_only = store.settings().map(|s| s.mcp_allow_local_only)
.unwrap_or(false)`. Read it per call so the toggle applies without restarting the client.
Enforce it in SQL (`m.local_only = 0` unless included), never by filtering after a `LIMIT`.
A hidden meeting does not exist as far as MCP is concerned: `get_meeting` says "not found".

1. `search_meetings { query: string (1 to 200 chars), limit?: integer 1 to 25, default 10 }`:
   `Store::search_scoped`. Each hit: meeting id, title, created_at, source, snippet (replace the
   U+E000/U+E001 match marks with `**`), and for transcript hits `start_ms` plus `"[MM:SS]"`.
2. `get_meeting { meeting_id: string, include_transcript?: boolean, default false }`: id, title,
   created_at, duration_sec, status, local_only, `has_audio` (a boolean, never the path),
   attendees, named speakers (label to name, states `auto` and `confirmed` only), raw notes and
   enhanced notes from `notes_fts` (each cut at 40,000 characters with a `truncated` flag), and
   the meeting's commitments. With the transcript: final segments in order as
   `{ at: "[MM:SS]", start_ms, speaker, text }`, at most 2,000 segments and 120,000 characters,
   with `transcript_truncated` and the total segment count.
3. `list_commitments { status?: "open" | "done" | "all", default "open"; owner?: string;
   limit?: integer 1 to 100, default 25 }`: newest first, with meeting id and title. `owner`
   matches case-insensitively anywhere in the owner (escape `%`, `_` and the escape character in
   `LIKE`).
4. `list_speakers {}`: id, name, the number of visible meetings where they were named
   (`auto` or `confirmed`), and the date of the latest. A speaker named only in hidden meetings
   is left out. Never voiceprints, embeddings or scores.
5. `get_upcoming_brief { window_hours?: integer 1 to 24, default 4 }`: from
   `Store::calendar_cache`, the events that have not ended and start within the window, each with
   `calendar::build_index_brief(store, event, include_local_only)`. Report `fetched_at` and
   `stale` (older than 30 minutes). No cache yet is a normal result with no events and a note:
   "No calendar data yet: open AI Notetaker and allow calendar access."

Keep every response under about 200 KB. Minutes in `[MM:SS]` are uncapped (`[75:30]`).

## Commands (`commands.rs`)

- `mcp_config`: `std::env::current_exe()`, canonicalized. `config_json` is pretty JSON
  `{"mcpServers": {"ai-notetaker": {"command": "<path>", "args": ["--mcp-stdio"]}}}`, built with
  `serde_json` so the path is escaped. If the path contains `/AppTranslocation/`, return
  `InvalidInput`: "Move AI Notetaker to Applications first. This copy runs from a temporary
  location, so its path will change."
- `test_mcp_server`: really start `current_exe --mcp-stdio` with `std::process::Command`
  (stdin and stdout piped, stderr captured; no new tokio features), inside `spawn_blocking`.
  Send `initialize` (protocol version `2025-11-25`, client name `ai-notetaker-self-test`), then
  `notifications/initialized`, then `tools/list`. Read line-delimited responses on a reader
  thread with an overall 10 s deadline. Always kill and reap the child (a drop guard), on every
  path. `ok` only when the response lists all five tool names; otherwise say what is missing.
  Fill protocol version, server name and version, tool names and elapsed time from the real
  replies. A failure is a result with `ok: false` and a message (include at most the last 500
  characters of stderr), not an error. Never assume or invent a field.

## Tests (in `mcp/`)

Build fixtures with a writable `Store::open` in a temporary folder (choose a vault folder in
Settings first), then serve the code under test from a second `Store::open_read_only` on the
same file.

- Drive the real handler over `tokio::io::duplex` with raw JSON-RPC lines: `initialize` at
  2024-11-05 and at 2025-11-25, then `notifications/initialized`, `tools/list` and a
  `tools/call` of each tool; and 2026-07-28 `server/discover`, `tools/list` and `tools/call` with
  the `_meta` keys `io.modelcontextprotocol/protocolVersion`, `.../clientInfo` and
  `.../clientCapabilities`. Assert the five schemas and annotations.
- Local-Only exclusion by default in all five tools: search, `get_meeting` (not found),
  commitments, speakers (named only in a hidden meeting: absent; counts leave hidden meetings
  out), brief (past meetings and commitments). Then turn `mcp_allow_local_only` on through the
  writable store and assert they appear without restarting the server.
- Bounds: limit clamping and validation, transcript and note truncation flags.
- No serialized response contains the recording folder, the vault folder or a `.m4a` or `.md`
  path.
- No database: `tools/list` works and `tools/call` returns an error result.
- `mcp_config` JSON shape and escaping (make it a pure function of a path), and translocation.
- The self-test client against the real server in-process, not a canned reply (structure it
  over a reader and a writer so a test can connect it to the handler), and its failure paths
  with real system programs: a process that exits at once (`/usr/bin/false`) and one that never
  answers (`/bin/sleep 30`, with a short deadline). Both give `ok: false` within the deadline.

**Checks:** `cargo test mcp`, `cargo test` (all), `cargo clippy --all-targets`,
`cargo fmt --check`. Then build the debug binary (`cargo build`) and, by hand, pipe an
`initialize`, `notifications/initialized` and `tools/list` into `target.nosync/debug/ai-notetaker
--mcp-stdio` with `HOME` set to a temporary folder holding a fixture database at
`Library/Application Support/com.ainotetaker.desktop/notetaker.sqlite3`. Report the real output.
