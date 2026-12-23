# Phase 3, worker 4: phase3-storage

**You own:** `src-tauri/src/storage/workflow_repo.rs`, `src-tauri/src/storage/workflow_tests.rs`,
and, in `src-tauri/src/storage/memory_repo.rs`, only `delete_commitment`, `update_commitment` and
`replace_extracted_commitments` (for tombstones). Nothing else.

**Read-only for you**, besides the table in `docs/ARCHITECTURE.md`:
`migrations/0004_phase3_workflows.sql` (the schema; never edit a migration), `storage/mod.rs`,
`storage/db.rs` (`storage_err`), `storage/calendar_cache.rs` (an example of the style wanted),
`contracts.rs`, and every other file under `storage/`.

Read "Phase 3 decisions" in `docs/ARCHITECTURE.md` first. Three other workers call your methods
at the same time, from the doc comments in `workflow_repo.rs`. Keep every signature and do what
its comment says. Remove the `#[expect(dead_code)]` on `MAX_DELIVERIES` once it is used.

## Rules for every method

- Inside `with_conn` only, with `prepare_cached` and parameters for every value. Never build SQL
  with `format!` from anything but fixed text.
- A write that touches two tables, or reads then writes, runs in one transaction.
- Unknown ids are `NotFound` with a plain message. A broken foreign key (an unknown meeting) is
  `NotFound`, not a raw SQLite error.
- Times are UTC RFC 3339, `Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true)`, as elsewhere.
  Seconds tie, so "newest first" orders by `created_at DESC, rowid DESC`.
- Enum columns store the serde names (`setting_name`-style: `serde_json::to_value` of the enum);
  `event_types` and `headers_json` are JSON arrays of names. An unreadable stored value is a
  `Storage` error, never silently dropped.
- Ids are new v4 uuids. A custom recipe never gets a `builtin:` id, and `custom_recipe` of a
  built-in id is `NotFound`.

## Specifics

- Recipes and runs: as documented. `delete_recipe` leaves runs alone (they keep their name).
- Webhooks: `insert_webhook` stores the `signing_secret_ref` it is given; nothing secret is passed
  to you and nothing secret is stored. `update_webhook` sets `updated_at`.
- Deliveries: `create_delivery` starts with 0 attempts and, in the same transaction, deletes all
  but the newest `MAX_DELIVERIES`. `update_delivery` writes all four fields and `updated_at`.
  `list_deliveries` caps `limit` at `MAX_DELIVERIES`.
- Agenda: positions are 0-based with no gaps. Adding appends; deleting closes the gap; seeding
  adds only when the owner has no items; claiming moves an event's items after the meeting's own
  ones and clears `event_id`, in one transaction; unchecking clears `checked_at_ms`. Every
  method that returns a list returns the owner's whole agenda in order. `prune_event_agendas`
  deletes only event-owned items.
- Markers: an `action` marker inserts an open commitment (`owner` and `due_hint` null,
  `timestamp_ms` the marker's, `user_owned = 1`) and the marker with its `commitment_id`, in one
  transaction. `update_marker` rewrites the commitment's text too, while it exists, with the same
  tombstone rule as `update_commitment`. `delete_marker` deletes the commitment like
  `delete_commitment` does, then the marker.

## Tombstones

- `delete_commitment`: in one transaction, insert (or ignore) a tombstone of the meeting id and
  `normalize_commitment_text(text)`, then delete. An empty normalized text gets no tombstone.
- `update_commitment`: when the normalized text changes, tombstone the old text in the same
  transaction.
- `replace_extracted_commitments`: skip drafts whose normalized text is tombstoned for that
  meeting. Everything else about it stays as it is.
- Tombstones are per meeting: another meeting can still extract the same text.

## Tests (`workflow_tests.rs`, real temporary databases through `Store`)

- Migration v3 to v4: build a version 3 database by running 0001 to 0003 with rows in meetings,
  segments, commitments, speakers and settings, set `user_version` to 3, open it with
  `Store::open`, and assert version 4, every old row intact, and the new tables empty.
- Foreign keys: deleting a meeting removes its recipe runs, agenda items, markers and tombstones;
  its deliveries stay with `meeting_id` null; deleting a webhook removes its deliveries; deleting
  a commitment clears its marker's `commitment_id`. `CHECK` constraints reject bad values.
- Every method, including `NotFound` cases, ordering, the delivery cap at 500, position upkeep,
  seed-only-when-empty, claim, prune, and marker transactions (an action marker's commitment is
  open, user-owned and listed by `list_commitments`).
- Tombstones across re-enhancement: extract A and B; delete A; extract A, B and C: A stays gone,
  B is not duplicated, C is new. Rewriting B and extracting the old B again does not duplicate it.
  A commitment someone created and deleted is not extracted later. Another meeting still gets A.
- Injection: names, texts and ids holding quotes, `%`, `;` and SQL keywords round-trip unchanged.

**Checks:** `cargo test storage`, `cargo test` (all), `cargo clippy --all-targets`,
`cargo fmt --check`.
