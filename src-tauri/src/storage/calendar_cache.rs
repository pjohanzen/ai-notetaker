//! The next day of calendar events, as the app last read them. Owned by the architect.
//!
//! The MCP server reads this instead of asking EventKit, which would attribute calendar
//! access to whichever app started it.

use rusqlite::{OptionalExtension, params};

use crate::contracts::{AppError, AppResult, CalendarCache, CalendarEvent};

use super::{Store, db::storage_err};

impl Store {
    /// Replaces the cache. Event notes are never written: `CalendarEvent::notes` is not
    /// serialized.
    pub fn save_calendar_cache(&self, events: &[CalendarEvent], fetched_at: &str) -> AppResult<()> {
        let json = serde_json::to_string(events).map_err(storage_err)?;
        self.with_conn(|conn| {
            conn.prepare_cached(
                "INSERT INTO calendar_cache (id, events_json, fetched_at) VALUES (1, ?1, ?2)
                 ON CONFLICT(id) DO UPDATE
                 SET events_json = excluded.events_json, fetched_at = excluded.fetched_at",
            )
            .map_err(storage_err)?
            .execute(params![json, fetched_at])
            .map_err(storage_err)?;
            Ok(())
        })
    }

    /// When calendar access is lost, nothing read with it is kept.
    pub fn clear_calendar_cache(&self) -> AppResult<()> {
        self.with_conn(|conn| {
            conn.execute("DELETE FROM calendar_cache", [])
                .map_err(storage_err)?;
            Ok(())
        })
    }

    /// `None` until the app has read the calendar, and after access was lost.
    pub fn calendar_cache(&self) -> AppResult<Option<CalendarCache>> {
        let row: Option<(String, String)> = self.with_conn(|conn| {
            conn.prepare_cached("SELECT events_json, fetched_at FROM calendar_cache WHERE id = 1")
                .map_err(storage_err)?
                .query_row([], |row| Ok((row.get(0)?, row.get(1)?)))
                .optional()
                .map_err(storage_err)
        })?;
        row.map(|(json, fetched_at)| {
            let events = serde_json::from_str(&json).map_err(|_| {
                AppError::Storage(
                    "The saved calendar is unreadable. Open AI Notetaker to refresh it.".into(),
                )
            })?;
            Ok(CalendarCache { events, fetched_at })
        })
        .transpose()
    }
}
