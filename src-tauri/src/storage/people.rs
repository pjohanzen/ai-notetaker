//! Reads who took part in a meeting. The `speakers` and `calendar` modules write it.

use rusqlite::{Connection, params};

use crate::contracts::{AppResult, Attendee, MeetingSpeaker, SpeakerMatchState};

use super::{Store, db::storage_err};

impl Store {
    /// Meetings where this person has a voice, whatever its state.
    pub fn meetings_with_speaker(&self, speaker_id: &str) -> AppResult<Vec<String>> {
        let conn = self.lock_conn();
        let mut stmt = conn
            .prepare_cached(
                "SELECT DISTINCT meeting_id FROM meeting_speakers WHERE speaker_id = ?1",
            )
            .map_err(storage_err)?;
        let rows = stmt
            .query_map(params![speaker_id], |row| row.get(0))
            .map_err(storage_err)?;
        rows.collect::<Result<_, _>>().map_err(storage_err)
    }
}

pub(crate) fn list_meeting_speakers(
    conn: &Connection,
    meeting_id: &str,
) -> AppResult<Vec<MeetingSpeaker>> {
    let mut stmt = conn
        .prepare_cached(
            "SELECT ms.label, ms.speaker_id, s.name, ms.match_state, ms.score
             FROM meeting_speakers ms LEFT JOIN speakers s ON s.id = ms.speaker_id
             WHERE ms.meeting_id = ?1 ORDER BY ms.label",
        )
        .map_err(storage_err)?;
    let rows = stmt
        .query_map(params![meeting_id], |row| {
            let state: String = row.get(3)?;
            let score: Option<f64> = row.get(4)?;
            Ok(MeetingSpeaker {
                label: row.get(0)?,
                speaker_id: row.get(1)?,
                speaker_name: row.get(2)?,
                state: match state.as_str() {
                    "suggested" => SpeakerMatchState::Suggested,
                    "auto" => SpeakerMatchState::Auto,
                    "confirmed" => SpeakerMatchState::Confirmed,
                    "dismissed" => SpeakerMatchState::Dismissed,
                    _ => SpeakerMatchState::Unknown,
                },
                score: score.map(|score| score as f32),
            })
        })
        .map_err(storage_err)?;
    rows.collect::<Result<_, _>>().map_err(storage_err)
}

pub(crate) fn list_attendees(conn: &Connection, meeting_id: &str) -> AppResult<Vec<Attendee>> {
    let mut stmt = conn
        .prepare_cached(
            "SELECT name, email FROM meeting_attendees WHERE meeting_id = ?1 ORDER BY identity",
        )
        .map_err(storage_err)?;
    let rows = stmt
        .query_map(params![meeting_id], |row| {
            Ok(Attendee {
                name: row.get(0)?,
                email: row.get(1)?,
            })
        })
        .map_err(storage_err)?;
    rows.collect::<Result<_, _>>().map_err(storage_err)
}
