# W3 Spaces, moving meetings, scoped memory, MCP, and join links

Read `docs/swarm/COMMON.md` first, then `docs/swarm/phase4/PLAN.md` ("Part 3" and the "Stage 0b"
table, rows 14 and 16), `docs/ARCHITECTURE.md` ("Phase 3 decisions", "Phase 4 decisions"), and the stubs.

## Scope

You own `src-tauri/src/storage/spaces.rs`, `src-tauri/src/calendar/`, `src-tauri/src/memory/`,
`src-tauri/src/mcp/`, `src-tauri/src/storage/memory_repo.rs`, `src-tauri/src/storage/search.rs` and
`search_scoped` in `storage/mod.rs`, plus `ask_memory` in `src-tauri/src/insights.rs`. Do not touch
`storage/vault_sync.rs` or `watcher/` (W1 teaches them subfolders at the same time). In
`src-tauri/Cargo.toml` you may add header features to the `objc2-app-kit` line (`NSWorkspace`).

The path rules at the top of `storage/spaces.rs` are the architect's: use `SpacePath` and
`resolve_space` for every path, never join a raw string to the vault. If you find a hole in them, fix
it with a test and say so.

## 1. Spaces (`storage/spaces.rs`)

- `list_spaces`: visible first-level folders of the vault, every folder that holds a meeting (from
  `meetings.space`), and configured ones that exist, plus the parents of any of them; no duplicates in another case
  or Unicode form; sorted by path without case; `meetings` counts that folder only. It reads the
  first level and the known paths, never the whole tree. Works when the vault is missing: what the
  database knows, or empty, never an error that blocks the sidebar. `default_recipe_id` is `None`
  when that recipe no longer exists (built-in ids count as existing).
- `create_space`: `SpacePath::parse_new`, then create part by part with `create_dir`, checking each
  existing part with `resolve_space`. Already there: return it as it is (adding a folder made in Finder is normal).
- `rename_space`: only the last part changes; `parse_new` rules for the name; refuse when the target
  exists, except for a change of case only (APFS: same folder). Rename the folder, then in one
  transaction update `vault_path` and `space` of every meeting in it and below, and `spaces.path`
  likewise; if that fails, rename the folder back. Prefixes are compared by whole parts: `Clients` must not
  match `Clients 2`, and `%` or `_` in a name is not a wildcard.
- `delete_space`: only when the folder holds nothing but `.DS_Store`: anything else is `Busy` with a
  message that says so. Use `remove_dir`, never `remove_dir_all`. Remove its `spaces` row.
- `set_space_default_recipe`: the recipe must exist.
- `move_meeting`: under the Store lock. Same Space: nothing happens. The meeting's current file must be
  a regular file, not a symlink, inside the configured vault. Reserve a free name in the target with
  `create_new` (`name.md`, `name 2.md`, …), `rename` onto it, then update `vault_path` and `space` in
  one statement; if that fails, rename back. The bytes, inode and modification time stay. The watcher
  sees both halves and must find nothing to report: the row already has the new path. Read
  `watcher/registry.rs` and say why that holds, for a move and for a rename of a Space, also when an
  outside edit had not been taken in yet.
- Tests: traversal and symlinks at every level and in both directions, a name taken in the target, a
  file missing, the vault changed since the meeting was made, failure of the database step (inject
  it), a folder with 2,000 meetings renamed in under a second or two.

## 2. Scoped memory and search

- `ask_memory(question, history, allow_cloud, space: Option<String>)`: `None` is every meeting, `""` the
  vault folder itself, `"Clients"` that folder and below. Parse it with `SpacePath`. The filter is in
  the SQL of both rankings (`search_chunk_keywords`, `rank_chunk_vectors`), before the top 50 are taken, and
  whole parts are compared (see above). Give `memory::retrieve` a `scope` parameter. The co-pilot's recall
  stays unscoped.
- `Store::search_scoped` gets the same optional Space, for MCP.
- The privacy rules do not change: a Local-Only meeting in the answer's sources still forces
  Local-Only settings for that request. Keep the test that proves it, and add one with a scope.

## 3. MCP (`mcp/`)

- `space` (relative, `""` for the vault folder itself) on every search hit and meeting returned, and an
  optional `space` argument on the search and listing tools, with a clear description. An invalid
  one is a tool error, not a crash, and says nothing about folders on this Mac.
- Never `vault_path`, a host path or a join link. There are tests that scan output for host paths:
  extend them to a nested Space, and to `join_url` and the event's URL and location.
- Local-Only stays hidden unless allowed. A Space that holds only hidden meetings must not be
  revealed by a count or a name.
- An outside edit in a nested Space must reach MCP: W1 owns the watcher; write that test and mark it
  `#[ignore = "needs hardening"]`.

## 4. Join links (`calendar/join.rs`, `calendar/eventkit.rs` is wired already)

- `find(url, location, notes)`: the first good link in that order. Candidates are found in plain
  text and in HTML: unescape `&amp;` and the like, cut at whitespace, quotes, `<`, `>`, and strip
  trailing `.,;:)]}>'"` that do not belong to it. Bound the work: at most the first 64 KiB of text and 50
  candidates.
- A link passes only when `reqwest::Url` parses it, the scheme is `https`, there is no user name or
  password, no port other than the default, the host is ASCII without a trailing dot, and host **and** path match:
  - Zoom: `zoom.us`, `zoomgov.com` and subdomains; `/j/…`, `/my/…`, `/s/…`, `/w/…`, `/wc/…`.
  - Google Meet: exactly `meet.google.com`; `/abc-defg-hij` or `/lookup/…`.
  - Teams: `teams.microsoft.com` (`/l/meetup-join/…`, `/meet/…`), `teams.live.com` (`/meet/…`),
    `teams.microsoft.us` and `teams.cloud.microsoft` alike.
  - Webex: `webex.com` subdomains; `/meet/…`, `/join/…`, `/*/j.php`, `/wbxmjs/joinservice/…`,
    `/weblink/…`.
  Suffixes match on a label boundary: `evilzoom.us` and `zoom.us.evil.com` fail.
- One level of Outlook Safe Links (`*.safelinks.protection.outlook.com` and `.us`, `.de`, `.cn`
  forms): take `url`, decode it once, and check that against the same rules. Never open the wrapper.
- `open(url)` runs the whole check again, then `NSWorkspace.openURL`; false is an error.
  No shell, no `open` command, no custom schemes (`zoommtg:`), no network request of your own.
- Links and passcodes never appear in logs, errors or `Debug` output that is logged.
- Tests: every service, plain and HTML notes, Safe Links, order of the three fields, and refusals:
  `javascript:`, `file:`, `http:`, `data:`, look-alike and punycode hosts, user info, ports, `%2e`
  tricks, fragments, empty and huge input. No test opens anything.

## Checks

`cargo fmt --check`, `cargo clippy --all-targets` (no warnings), `cargo test`, all in `src-tauri`
with `CARGO_BUILD_JOBS=2`. Then report as `COMMON.md` says.
