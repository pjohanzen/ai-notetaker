//! Builds pre-meeting briefs strictly from stored notes, meetings, and open commitments,
//! and links recorded meetings back to calendar events.

use std::{
    collections::{HashMap, HashSet},
    fs,
    path::Path,
};

use chrono::{DateTime, SecondsFormat, Utc};
use rusqlite::{Connection, OptionalExtension, params, params_from_iter, types::Value};

use crate::{
    contracts::{
        AppError, AppResult, Attendee, CalendarEvent, Commitment, CommitmentStatus, MatchReason,
        MeetingBrief, PastMeeting,
    },
    storage::Store,
};

const MAX_PAST_MEETINGS: usize = 3;
const MAX_OPEN_COMMITMENTS: usize = 10;
const EXCERPT_MAX_CHARS: usize = 240;
const MAX_TITLE_QUERY_WORDS: usize = 12;

const RAW_START: &str = "<!-- notetaker:raw:start -->";
const RAW_END: &str = "<!-- notetaker:raw:end -->";
const ENHANCED_START: &str = "<!-- notetaker:enhanced:start -->";
const ENHANCED_END: &str = "<!-- notetaker:enhanced:end -->";

#[derive(Debug, Clone)]
struct CandidateMeeting {
    id: String,
    title: String,
    created_at: String,
    vault_path: String,
    reason: MatchReason,
}

#[derive(Debug, Clone)]
struct NormalizedAttendee {
    name: Option<String>,
    email: Option<String>,
}

fn storage_err(err: impl std::fmt::Display) -> AppError {
    AppError::Storage(err.to_string())
}

fn parse_event_start(starts_at: &str) -> AppResult<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(starts_at)
        .map(|dt| dt.with_timezone(&Utc))
        .map_err(|_| AppError::InvalidInput(format!("Invalid event start time: {starts_at}")))
}

fn is_before_event(created_at: &str, event_start: DateTime<Utc>) -> bool {
    DateTime::parse_from_rfc3339(created_at)
        .map(|dt| dt.with_timezone(&Utc) < event_start)
        .unwrap_or(false)
}

fn normalize_attendees(attendees: &[Attendee]) -> Vec<NormalizedAttendee> {
    let mut out = Vec::new();
    for a in attendees {
        let email = a
            .email
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_lowercase);
        let name = a
            .name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_lowercase);
        if email.is_some() || name.is_some() {
            out.push(NormalizedAttendee { name, email });
        }
    }
    out
}

fn is_full_name(name: &str) -> bool {
    name.split_whitespace().count() >= 2
}

pub(crate) fn link_event(store: &Store, meeting_id: &str, event: &CalendarEvent) -> AppResult<()> {
    store.with_conn(|conn| {
        let tx = conn.transaction().map_err(storage_err)?;
        let exists: Option<i64> = tx
            .query_row(
                "SELECT 1 FROM meetings WHERE id = ?1",
                params![meeting_id],
                |row| row.get(0),
            )
            .optional()
            .map_err(storage_err)?;
        if exists.is_none() {
            return Err(AppError::NotFound(format!(
                "Meeting not found: {meeting_id}"
            )));
        }

        let series_id = event
            .series_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());

        tx.execute(
            "INSERT INTO meeting_events (meeting_id, event_id, series_id, starts_at)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(meeting_id) DO UPDATE SET
                 event_id = excluded.event_id,
                 series_id = excluded.series_id,
                 starts_at = excluded.starts_at",
            params![meeting_id, event.id, series_id, event.starts_at],
        )
        .map_err(storage_err)?;

        tx.execute(
            "DELETE FROM meeting_attendees WHERE meeting_id = ?1",
            params![meeting_id],
        )
        .map_err(storage_err)?;

        for attendee in &event.attendees {
            let email = attendee
                .email
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_lowercase);
            let name = attendee
                .name
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToString::to_string);
            let Some(identity) = email
                .clone()
                .or_else(|| name.as_deref().map(str::to_lowercase))
            else {
                continue;
            };
            tx.execute(
                "INSERT INTO meeting_attendees (meeting_id, identity, name, email)
                 VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT(meeting_id, identity) DO UPDATE SET
                     name = COALESCE(excluded.name, meeting_attendees.name),
                     email = COALESCE(excluded.email, meeting_attendees.email)",
                params![meeting_id, identity, name, email],
            )
            .map_err(storage_err)?;
        }

        tx.commit().map_err(storage_err)?;
        Ok(())
    })?;

    // Must run outside `with_conn`: `Store`'s mutex is not reentrant.
    store.sync_people(meeting_id)
}

/// Where a brief quotes a past meeting's notes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ExcerptSource {
    /// The meeting's `.md` file, as the app shows it.
    Vault,
    /// The copy of the notes in the search index. For the MCP server, which must not read
    /// the vault: macOS would ask on behalf of whichever app started it.
    Index,
}

pub(crate) fn build_brief(store: &Store, event: &CalendarEvent) -> AppResult<MeetingBrief> {
    build_brief_from(store, event, ExcerptSource::Vault, true)
}

/// `include_local_only: false` leaves out meetings recorded in Local-Only mode, and the
/// commitments from them, before choosing.
pub(crate) fn build_brief_from(
    store: &Store,
    event: &CalendarEvent,
    excerpts: ExcerptSource,
    include_local_only: bool,
) -> AppResult<MeetingBrief> {
    let event_start = parse_event_start(&event.starts_at)?;
    let cutoff = event_start.to_rfc3339_opts(SecondsFormat::Secs, true);
    let event_attendees = normalize_attendees(&event.attendees);

    let (selected, open_commitments, excerpt_text) = store.with_conn(|conn| {
        let mut chosen: Vec<CandidateMeeting> = Vec::with_capacity(MAX_PAST_MEETINGS);
        let mut seen: HashSet<String> = HashSet::new();
        let visible =
            |id: &str| -> AppResult<bool> { Ok(include_local_only || !is_local_only(conn, id)?) };

        // 1. Same series, newest first.
        if let Some(series_id) = event
            .series_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            for candidate in query_same_series(conn, series_id, &cutoff, event_start)? {
                if visible(&candidate.id)? && seen.insert(candidate.id.clone()) {
                    chosen.push(candidate);
                    if chosen.len() == MAX_PAST_MEETINGS {
                        break;
                    }
                }
            }
        }

        // 2. Shared attendees (meeting_attendees + full-name meeting_speakers).
        if chosen.len() < MAX_PAST_MEETINGS && !event_attendees.is_empty() {
            for candidate in query_shared_attendees(conn, &event_attendees, &cutoff, event_start)? {
                if visible(&candidate.id)? && seen.insert(candidate.id.clone()) {
                    chosen.push(candidate);
                    if chosen.len() == MAX_PAST_MEETINGS {
                        break;
                    }
                }
            }
        }

        // 3. Similar title (non-generic titles only).
        if chosen.len() < MAX_PAST_MEETINGS {
            for candidate in query_similar_title(conn, &event.title, &cutoff, event_start)? {
                if visible(&candidate.id)? && seen.insert(candidate.id.clone()) {
                    chosen.push(candidate);
                    if chosen.len() == MAX_PAST_MEETINGS {
                        break;
                    }
                }
            }
        }

        let matched_ids: Vec<String> = chosen.iter().map(|m| m.id.clone()).collect();
        let mut commitments = query_open_commitments(conn, &matched_ids, &event_attendees)?;
        if !include_local_only {
            let mut kept = Vec::with_capacity(commitments.len());
            for commitment in commitments {
                if !is_local_only(conn, &commitment.meeting_id)? {
                    kept.push(commitment);
                }
            }
            commitments = kept;
        }
        let excerpt_text = match excerpts {
            ExcerptSource::Vault => Vec::new(),
            ExcerptSource::Index => chosen
                .iter()
                .map(|m| indexed_excerpt(conn, &m.id))
                .collect::<AppResult<Vec<_>>>()?,
        };
        Ok((chosen, commitments, excerpt_text))
    })?;

    let mut indexed = excerpt_text.into_iter();
    let past_meetings = selected
        .into_iter()
        .map(|m| PastMeeting {
            excerpt: match excerpts {
                ExcerptSource::Vault => read_excerpt(Path::new(&m.vault_path)),
                ExcerptSource::Index => indexed.next().flatten(),
            },
            meeting_id: m.id,
            title: m.title,
            created_at: m.created_at,
            reason: m.reason,
        })
        .collect();

    Ok(MeetingBrief {
        event: event.clone(),
        past_meetings,
        open_commitments,
    })
}

fn query_same_series(
    conn: &Connection,
    series_id: &str,
    cutoff: &str,
    event_start: DateTime<Utc>,
) -> AppResult<Vec<CandidateMeeting>> {
    let mut stmt = conn
        .prepare_cached(
            "SELECT m.id, m.title, m.created_at, m.vault_path
             FROM meeting_events me
             JOIN meetings m ON m.id = me.meeting_id
             WHERE me.series_id = ?1
               AND m.status = 'ready'
               AND m.created_at < ?2
             ORDER BY m.created_at DESC
             LIMIT ?3",
        )
        .map_err(storage_err)?;
    let rows = stmt
        .query_map(
            params![series_id, cutoff, MAX_PAST_MEETINGS as i64],
            |row| {
                Ok(CandidateMeeting {
                    id: row.get(0)?,
                    title: row.get(1)?,
                    created_at: row.get(2)?,
                    vault_path: row.get(3)?,
                    reason: MatchReason::SameSeries,
                })
            },
        )
        .map_err(storage_err)?;
    let mut out = Vec::new();
    for row in rows {
        let m = row.map_err(storage_err)?;
        if is_before_event(&m.created_at, event_start) {
            out.push(m);
        }
    }
    Ok(out)
}

struct AttendeeCandidate {
    meeting: CandidateMeeting,
    matched_indices: HashSet<usize>,
}

fn query_shared_attendees(
    conn: &Connection,
    event_attendees: &[NormalizedAttendee],
    cutoff: &str,
    event_start: DateTime<Utc>,
) -> AppResult<Vec<CandidateMeeting>> {
    let mut emails: Vec<String> = Vec::new();
    let mut names: Vec<String> = Vec::new();
    let mut full_names: Vec<String> = Vec::new();

    let mut seen_emails = HashSet::new();
    let mut seen_names = HashSet::new();
    let mut seen_full_names = HashSet::new();

    for a in event_attendees {
        if let Some(ref email) = a.email
            && seen_emails.insert(email.clone())
        {
            emails.push(email.clone());
        }
        if let Some(ref name) = a.name {
            if seen_names.insert(name.clone()) {
                names.push(name.clone());
            }
            if is_full_name(name) && seen_full_names.insert(name.clone()) {
                full_names.push(name.clone());
            }
        }
    }

    let total_ready: usize = conn
        .query_row(
            "SELECT COUNT(*) FROM meetings WHERE status = 'ready' AND created_at < ?1",
            params![cutoff],
            |row| row.get::<_, i64>(0),
        )
        .map_err(storage_err)?
        .max(0) as usize;

    if total_ready == 0 {
        return Ok(Vec::new());
    }

    let mut by_meeting: HashMap<String, AttendeeCandidate> = HashMap::new();

    // 2a. Match `meeting_attendees`: by email when both have email, or by name when either
    // side has no email.
    if !emails.is_empty() || !names.is_empty() {
        let mut sql = String::from(
            "SELECT m.id, m.title, m.created_at, m.vault_path, ma.email, ma.name
             FROM meeting_attendees ma
             JOIN meetings m ON m.id = ma.meeting_id
             WHERE m.status = 'ready'
               AND m.created_at < ?",
        );
        let mut bind: Vec<Value> = vec![Value::Text(cutoff.to_string())];
        let mut clauses: Vec<String> = Vec::new();
        if !emails.is_empty() {
            clauses.push(format!(
                "LOWER(TRIM(ma.email)) IN ({})",
                placeholders(emails.len())
            ));
            for email in &emails {
                bind.push(Value::Text(email.clone()));
            }
        }
        if !names.is_empty() {
            clauses.push(format!(
                "LOWER(TRIM(ma.name)) IN ({})",
                placeholders(names.len())
            ));
            for name in &names {
                bind.push(Value::Text(name.clone()));
            }
        }
        sql.push_str(" AND (");
        sql.push_str(&clauses.join(" OR "));
        sql.push(')');

        let mut stmt = conn.prepare(&sql).map_err(storage_err)?;
        let rows = stmt
            .query_map(params_from_iter(bind), |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, Option<String>>(4)?,
                    row.get::<_, Option<String>>(5)?,
                ))
            })
            .map_err(storage_err)?;

        for row in rows {
            let (id, title, created_at, vault_path, ma_email, ma_name) =
                row.map_err(storage_err)?;
            if !is_before_event(&created_at, event_start) {
                continue;
            }
            let past_email = ma_email
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_lowercase);
            let past_name = ma_name
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_lowercase);

            let matched: Vec<usize> = event_attendees
                .iter()
                .enumerate()
                .filter_map(|(idx, ev)| {
                    if attendees_match(ev, past_email.as_deref(), past_name.as_deref()) {
                        Some(idx)
                    } else {
                        None
                    }
                })
                .collect();

            if matched.is_empty() {
                continue;
            }
            let entry = by_meeting
                .entry(id.clone())
                .or_insert_with(|| AttendeeCandidate {
                    meeting: CandidateMeeting {
                        id,
                        title,
                        created_at,
                        vault_path,
                        reason: MatchReason::SharedAttendees,
                    },
                    matched_indices: HashSet::new(),
                });
            entry.matched_indices.extend(matched);
        }
    }

    // 2b. Match named speakers (`auto` or `confirmed`) using full names only.
    if !full_names.is_empty() {
        let sql = format!(
            "SELECT DISTINCT m.id, m.title, m.created_at, m.vault_path, LOWER(TRIM(s.name))
             FROM meeting_speakers ms
             JOIN speakers s ON s.id = ms.speaker_id
             JOIN meetings m ON m.id = ms.meeting_id
             WHERE ms.match_state IN ('auto', 'confirmed')
               AND m.status = 'ready'
               AND m.created_at < ?
               AND LOWER(TRIM(s.name)) IN ({})",
            placeholders(full_names.len())
        );
        let mut bind: Vec<Value> = vec![Value::Text(cutoff.to_string())];
        for name in &full_names {
            bind.push(Value::Text(name.clone()));
        }

        let mut stmt = conn.prepare(&sql).map_err(storage_err)?;
        let rows = stmt
            .query_map(params_from_iter(bind), |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, String>(4)?,
                ))
            })
            .map_err(storage_err)?;

        for row in rows {
            let (id, title, created_at, vault_path, speaker_name) = row.map_err(storage_err)?;
            if !is_before_event(&created_at, event_start) {
                continue;
            }
            let matched: Vec<usize> = event_attendees
                .iter()
                .enumerate()
                .filter_map(|(idx, ev)| {
                    if ev.name.as_deref() == Some(speaker_name.as_str())
                        && is_full_name(&speaker_name)
                    {
                        Some(idx)
                    } else {
                        None
                    }
                })
                .collect();
            if matched.is_empty() {
                continue;
            }
            let entry = by_meeting
                .entry(id.clone())
                .or_insert_with(|| AttendeeCandidate {
                    meeting: CandidateMeeting {
                        id,
                        title,
                        created_at,
                        vault_path,
                        reason: MatchReason::SharedAttendees,
                    },
                    matched_indices: HashSet::new(),
                });
            entry.matched_indices.extend(matched);
        }
    }

    if by_meeting.is_empty() {
        return Ok(Vec::new());
    }

    // Count how many distinct past meetings each event attendee appears in.
    let mut freq = vec![0usize; event_attendees.len()];
    for candidate in by_meeting.values() {
        for &idx in &candidate.matched_indices {
            freq[idx] += 1;
        }
    }

    let is_ubiquitous =
        |idx: usize| -> bool { total_ready >= 4 && freq[idx] * 5 >= total_ready * 4 };
    let multi_attendee_event = event_attendees.len() >= 2;

    let mut ranked: Vec<(usize, usize, CandidateMeeting)> = by_meeting
        .into_values()
        .filter_map(|candidate| {
            let shared_count = candidate.matched_indices.len();
            let non_ubiquitous_count = candidate
                .matched_indices
                .iter()
                .filter(|&&idx| !is_ubiquitous(idx))
                .count();
            // For an event with several attendees, never match solely on one person who
            // appears in nearly every meeting.
            if multi_attendee_event && shared_count == 1 && non_ubiquitous_count == 0 {
                return None;
            }
            Some((shared_count, non_ubiquitous_count, candidate.meeting))
        })
        .collect();

    ranked.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then_with(|| b.1.cmp(&a.1))
            .then_with(|| b.2.created_at.cmp(&a.2.created_at))
    });

    Ok(ranked.into_iter().map(|(_, _, m)| m).collect())
}

fn attendees_match(
    event_attendee: &NormalizedAttendee,
    past_email: Option<&str>,
    past_name: Option<&str>,
) -> bool {
    match (event_attendee.email.as_deref(), past_email) {
        (Some(ea), Some(eb)) => ea == eb,
        _ => match (event_attendee.name.as_deref(), past_name) {
            (Some(na), Some(nb)) => na == nb,
            _ => false,
        },
    }
}

fn query_similar_title(
    conn: &Connection,
    title: &str,
    cutoff: &str,
    event_start: DateTime<Utc>,
) -> AppResult<Vec<CandidateMeeting>> {
    let event_words = title_words(title);
    if event_words.is_empty() {
        return Ok(Vec::new());
    }

    let mut query_words: Vec<&str> = event_words.iter().map(String::as_str).collect();
    query_words.sort_unstable();
    query_words.truncate(MAX_TITLE_QUERY_WORDS);

    let mut sql = String::from(
        "SELECT id, title, created_at, vault_path
         FROM meetings
         WHERE status = 'ready'
           AND created_at < ?
           AND (",
    );
    let mut bind: Vec<Value> = vec![Value::Text(cutoff.to_string())];
    for (i, word) in query_words.iter().enumerate() {
        if i > 0 {
            sql.push_str(" OR ");
        }
        sql.push_str("LOWER(title) LIKE ? ESCAPE '\\'");
        bind.push(Value::Text(format!("%{}%", escape_like(word))));
    }
    sql.push_str(") ORDER BY created_at DESC");

    let mut stmt = conn.prepare(&sql).map_err(storage_err)?;
    let rows = stmt
        .query_map(params_from_iter(bind), |row| {
            Ok(CandidateMeeting {
                id: row.get(0)?,
                title: row.get(1)?,
                created_at: row.get(2)?,
                vault_path: row.get(3)?,
                reason: MatchReason::SimilarTitle,
            })
        })
        .map_err(storage_err)?;

    let mut out = Vec::new();
    for row in rows {
        let m = row.map_err(storage_err)?;
        if !is_before_event(&m.created_at, event_start) {
            continue;
        }
        let past_words = title_words(&m.title);
        if titles_similar(&event_words, &past_words) {
            out.push(m);
        }
    }
    Ok(out)
}

fn escape_like(word: &str) -> String {
    let mut out = String::with_capacity(word.len());
    for ch in word.chars() {
        match ch {
            '\\' | '%' | '_' => {
                out.push('\\');
                out.push(ch);
            }
            other => out.push(other),
        }
    }
    out
}

fn is_generic_or_date_word(word: &str) -> bool {
    matches!(
        word,
        // Generic meeting titles
        "meeting"
            | "meetings"
            | "call"
            | "calls"
            | "sync"
            | "syncs"
            | "catch"
            | "up"
            | "catchup"
            | "chat"
            | "checkin"
            | "check"
            | "in"
            | "huddle"
            | "standup"
            | "touchbase"
            | "touch"
            | "base"
            | "weekly"
            | "daily"
            | "biweekly"
            | "monthly"
            | "quarterly"
            | "quick"
            | "intro"
            | "session"
            | "discussion"
            | "update"
            | "updates"
            | "status"
            | "team"
            | "all"
            | "hands"
            | "coffee"
            | "lunch"
            | "followup"
            | "follow"
            | "prep"
            | "recap"
            | "notes"
            | "review"
            | "one"
            // Stopwords
            | "the"
            | "and"
            | "for"
            | "with"
            | "of"
            | "to"
            | "on"
            | "at"
            | "by"
            | "from"
            | "re"
            | "fw"
            | "fwd"
            // Months & weekdays (dates)
            | "jan"
            | "january"
            | "feb"
            | "february"
            | "mar"
            | "march"
            | "apr"
            | "april"
            | "may"
            | "jun"
            | "june"
            | "jul"
            | "july"
            | "aug"
            | "august"
            | "sep"
            | "sept"
            | "september"
            | "oct"
            | "october"
            | "nov"
            | "november"
            | "dec"
            | "december"
            | "mon"
            | "monday"
            | "tue"
            | "tues"
            | "tuesday"
            | "wed"
            | "wednesday"
            | "thu"
            | "thur"
            | "thurs"
            | "thursday"
            | "fri"
            | "friday"
            | "sat"
            | "saturday"
            | "sun"
            | "sunday"
    )
}

pub(crate) fn title_words(title: &str) -> HashSet<String> {
    title
        .to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|tok| {
            tok.chars().count() >= 2
                && !tok.chars().all(|c| c.is_ascii_digit())
                && !is_generic_or_date_word(tok)
        })
        .map(ToString::to_string)
        .collect()
}

pub(crate) fn titles_similar(a: &HashSet<String>, b: &HashSet<String>) -> bool {
    if a.is_empty() || b.is_empty() {
        return false;
    }
    let shared = a.intersection(b).count();
    if shared == 0 {
        return false;
    }
    let union = a.union(b).count();
    shared * 2 >= union || (shared >= 2 && shared * 2 >= a.len().min(b.len()))
}

fn query_open_commitments(
    conn: &Connection,
    matched_meeting_ids: &[String],
    event_attendees: &[NormalizedAttendee],
) -> AppResult<Vec<Commitment>> {
    let mut owners: Vec<String> = Vec::new();
    let mut seen_owners = HashSet::new();
    for a in event_attendees {
        if let Some(ref email) = a.email
            && seen_owners.insert(email.clone())
        {
            owners.push(email.clone());
        }
        if let Some(ref name) = a.name
            && seen_owners.insert(name.clone())
        {
            owners.push(name.clone());
        }
    }

    if matched_meeting_ids.is_empty() && owners.is_empty() {
        return Ok(Vec::new());
    }

    let mut sql = String::from(
        "SELECT c.id, c.meeting_id, m.title, c.owner, c.text, c.due_hint, c.timestamp_ms, c.created_at
         FROM commitments c
         JOIN meetings m ON m.id = c.meeting_id
         WHERE c.status = 'open'
           AND (",
    );
    let mut clauses = Vec::new();
    let mut bind: Vec<Value> = Vec::new();

    if !matched_meeting_ids.is_empty() {
        clauses.push(format!(
            "c.meeting_id IN ({})",
            placeholders(matched_meeting_ids.len())
        ));
        for id in matched_meeting_ids {
            bind.push(Value::Text(id.clone()));
        }
    }
    if !owners.is_empty() {
        clauses.push(format!(
            "LOWER(TRIM(c.owner)) IN ({})",
            placeholders(owners.len())
        ));
        for owner in &owners {
            bind.push(Value::Text(owner.clone()));
        }
    }
    sql.push_str(&clauses.join(" OR "));
    sql.push_str(") ORDER BY c.created_at DESC, c.id DESC LIMIT ?");
    bind.push(Value::Integer(MAX_OPEN_COMMITMENTS as i64));

    let mut stmt = conn.prepare(&sql).map_err(storage_err)?;
    let rows = stmt
        .query_map(params_from_iter(bind), |row| {
            Ok(Commitment {
                id: row.get(0)?,
                meeting_id: row.get(1)?,
                meeting_title: row.get(2)?,
                owner: row.get(3)?,
                text: row.get(4)?,
                status: CommitmentStatus::Open,
                due_hint: row.get(5)?,
                timestamp_ms: row.get(6)?,
                created_at: row.get(7)?,
            })
        })
        .map_err(storage_err)?;
    rows.collect::<Result<_, _>>().map_err(storage_err)
}

fn placeholders(count: usize) -> String {
    let mut out = String::with_capacity(count.saturating_mul(3));
    for i in 0..count {
        if i > 0 {
            out.push_str(", ");
        }
        out.push('?');
    }
    out
}

/// An unknown meeting counts as Local-Only, so it is never shown.
fn is_local_only(conn: &Connection, meeting_id: &str) -> AppResult<bool> {
    conn.prepare_cached("SELECT local_only FROM meetings WHERE id = ?1")
        .map_err(storage_err)?
        .query_row(params![meeting_id], |row| row.get(0))
        .optional()
        .map_err(storage_err)
        .map(|flag| flag.unwrap_or(true))
}

/// The enhanced notes when there are any, otherwise the raw notes, from the search index.
fn indexed_excerpt(conn: &Connection, meeting_id: &str) -> AppResult<Option<String>> {
    let notes: Option<(String, String)> = conn
        .prepare_cached(
            "SELECT raw_notes, enhanced_notes FROM notes_fts WHERE meeting_id = ?1 LIMIT 1",
        )
        .map_err(storage_err)?
        .query_row(params![meeting_id], |row| Ok((row.get(0)?, row.get(1)?)))
        .optional()
        .map_err(storage_err)?;
    Ok(notes.and_then(|(raw, enhanced)| {
        clean_and_truncate(&enhanced).or_else(|| clean_and_truncate(&raw))
    }))
}

fn read_excerpt(vault_path: &Path) -> Option<String> {
    let content = fs::read_to_string(vault_path).ok()?;
    excerpt_from_markdown(&content)
}

pub(crate) fn excerpt_from_markdown(markdown: &str) -> Option<String> {
    let normalized = markdown.replace("\r\n", "\n");
    let body = strip_frontmatter(&normalized);
    let enhanced = find_marker_section(body, ENHANCED_START, ENHANCED_END);
    let raw = find_marker_section(body, RAW_START, RAW_END);

    enhanced
        .and_then(clean_and_truncate)
        .or_else(|| raw.and_then(clean_and_truncate))
}

fn strip_frontmatter(text: &str) -> &str {
    let Some(after_open) = text.strip_prefix("---\n") else {
        return text;
    };
    let mut offset = 0;
    for line in after_open.split_inclusive('\n') {
        let stripped = line.strip_suffix('\n').unwrap_or(line);
        if stripped == "---" {
            return &after_open[offset + line.len()..];
        }
        offset += line.len();
    }
    text
}

fn find_marker_section<'a>(text: &'a str, start: &str, end: &str) -> Option<&'a str> {
    let start_pos = text.find(start)?;
    let rest = &text[start_pos + start.len()..];
    let rest = rest.strip_prefix('\n').unwrap_or(rest);
    let end_pos = rest.find(end)?;
    Some(&rest[..end_pos])
}

fn clean_and_truncate(section: &str) -> Option<String> {
    let mut parts: Vec<String> = Vec::new();
    for line in section.lines() {
        let stripped = strip_line_markdown(line);
        if stripped.is_empty() {
            continue;
        }
        let no_citations = strip_citations(&stripped);
        let inline_cleaned = strip_inline_markdown(&no_citations);
        for word in inline_cleaned.split_whitespace() {
            parts.push(word.to_string());
        }
    }
    let joined = parts.join(" ");
    let joined = tighten_punctuation_spacing(&joined);
    if joined.is_empty() {
        return None;
    }
    Some(truncate_at_word(&joined, EXCERPT_MAX_CHARS))
}

fn tighten_punctuation_spacing(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        if matches!(ch, '.' | ',' | ';' | ':' | '!' | '?') && out.ends_with(' ') {
            out.pop();
        }
        out.push(ch);
    }
    out
}

fn strip_line_markdown(line: &str) -> String {
    let mut s = line.trim();
    if s.is_empty() {
        return String::new();
    }
    // Horizontal rules.
    if s.len() >= 3
        && (s.chars().all(|c| c == '-' || c.is_whitespace())
            || s.chars().all(|c| c == '*' || c.is_whitespace())
            || s.chars().all(|c| c == '_' || c.is_whitespace()))
    {
        return String::new();
    }

    loop {
        if let Some(rest) = s.strip_prefix('>') {
            s = rest.trim_start();
            continue;
        }
        let hashes = s.bytes().take_while(|&b| b == b'#').count();
        if (1..=6).contains(&hashes) && s.as_bytes().get(hashes) == Some(&b' ') {
            s = s[hashes + 1..].trim_start();
            continue;
        }
        if let Some(rest) = s
            .strip_prefix("- ")
            .or_else(|| s.strip_prefix("* "))
            .or_else(|| s.strip_prefix("+ "))
        {
            s = rest.trim_start();
            continue;
        }
        if let Some(rest) = strip_ordered_list_prefix(s) {
            s = rest;
            continue;
        }
        if let Some(rest) = s
            .strip_prefix("[ ] ")
            .or_else(|| s.strip_prefix("[x] "))
            .or_else(|| s.strip_prefix("[X] "))
        {
            s = rest.trim_start();
            continue;
        }
        break;
    }
    s.to_string()
}

fn strip_ordered_list_prefix(s: &str) -> Option<&str> {
    let digits = s.bytes().take_while(|b| b.is_ascii_digit()).count();
    if digits == 0 {
        return None;
    }
    let next = s.as_bytes().get(digits)?;
    if (*next == b'.' || *next == b')') && s.as_bytes().get(digits + 1) == Some(&b' ') {
        Some(s[digits + 2..].trim_start())
    } else {
        None
    }
}

/// Removes `[MM:SS]` citations (with uncapped minutes).
fn strip_citations(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'[' {
            let mut j = i + 1;
            let mins_start = j;
            while j < bytes.len() && bytes[j].is_ascii_digit() {
                j += 1;
            }
            let mins_len = j - mins_start;
            if mins_len >= 1
                && j + 3 < bytes.len()
                && bytes[j] == b':'
                && bytes[j + 1].is_ascii_digit()
                && bytes[j + 2].is_ascii_digit()
                && bytes[j + 3] == b']'
            {
                i = j + 4;
                continue;
            }
        }
        let Some(ch) = text[i..].chars().next() else {
            break;
        };
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn strip_inline_markdown(text: &str) -> String {
    // Unwrap markdown links `[label](url)` -> `label`.
    let mut unlinked = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(open) = rest.find('[') {
        unlinked.push_str(&rest[..open]);
        let after_open = &rest[open + 1..];
        if let Some(mid) = after_open.find("](") {
            let after_mid = &after_open[mid + 2..];
            if let Some(close) = after_mid.find(')') {
                unlinked.push_str(&after_open[..mid]);
                rest = &after_mid[close + 1..];
                continue;
            }
        }
        unlinked.push('[');
        rest = after_open;
    }
    unlinked.push_str(rest);

    // Strip formatting characters while keeping word-internal underscores like `foo_bar`.
    let chars: Vec<char> = unlinked.chars().collect();
    let mut out = String::with_capacity(unlinked.len());
    for (idx, &ch) in chars.iter().enumerate() {
        match ch {
            '*' | '`' | '~' => {}
            '_' => {
                let prev_alnum = idx > 0 && chars[idx - 1].is_alphanumeric();
                let next_alnum = idx + 1 < chars.len() && chars[idx + 1].is_alphanumeric();
                if prev_alnum && next_alnum {
                    out.push(ch);
                }
            }
            other => out.push(other),
        }
    }
    out
}

fn truncate_at_word(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_string();
    }
    let byte_limit = text
        .char_indices()
        .nth(max_chars)
        .map(|(idx, _)| idx)
        .unwrap_or(text.len());
    let slice = &text[..byte_limit];
    let cut = slice
        .rfind(char::is_whitespace)
        .map(|idx| &slice[..idx])
        .unwrap_or(slice);
    let trimmed =
        cut.trim_end_matches(|c: char| c.is_whitespace() || matches!(c, ',' | ';' | ':' | '-'));
    format!("{trimmed}…")
}

#[cfg(test)]
mod tests {
    use tempfile::TempDir;

    use crate::contracts::{Meeting, MeetingStatus, Settings};

    use super::*;

    struct TestEnv {
        _dir: TempDir,
        store: Store,
    }

    impl TestEnv {
        fn new() -> Self {
            let dir = TempDir::new().unwrap();
            let vault = dir.path().join("vault");
            let audio = dir.path().join("audio");
            fs::create_dir_all(&vault).unwrap();
            fs::create_dir_all(&audio).unwrap();
            let store = Store::open(&dir.path().join("test.sqlite"), &audio).unwrap();
            store
                .save_settings(&Settings {
                    vault_path: Some(vault.to_string_lossy().into_owned()),
                    ..Settings::default()
                })
                .unwrap();
            Self { _dir: dir, store }
        }

        fn add_meeting(&self, title: &str, created_at: &str, status: MeetingStatus) -> Meeting {
            let m = self.store.create_meeting(Some(title), status).unwrap();
            self.store
                .with_conn(|conn| {
                    conn.execute(
                        "UPDATE meetings SET created_at = ?1 WHERE id = ?2",
                        params![created_at, m.id],
                    )
                    .map_err(storage_err)?;
                    Ok(())
                })
                .unwrap();
            Meeting {
                created_at: created_at.into(),
                ..m
            }
        }

        fn add_speaker(&self, meeting_id: &str, label: &str, name: &str, state: &str) {
            let speaker_id = uuid::Uuid::new_v4().to_string();
            self.store
                .with_conn(|conn| {
                    conn.execute(
                        "INSERT INTO speakers (id, name, created_at) VALUES (?1, ?2, '2026-01-01T00:00:00Z')",
                        params![speaker_id, name],
                    )
                    .map_err(storage_err)?;
                    conn.execute(
                        "INSERT INTO meeting_speakers (meeting_id, label, speaker_id, match_state, speech_ms)
                         VALUES (?1, ?2, ?3, ?4, 10000)",
                        params![meeting_id, label, speaker_id, state],
                    )
                    .map_err(storage_err)?;
                    Ok(())
                })
                .unwrap();
        }

        fn add_commitment(
            &self,
            meeting_id: &str,
            owner: Option<&str>,
            text: &str,
            status: &str,
            created_at: &str,
        ) {
            let id = uuid::Uuid::new_v4().to_string();
            self.store
                .with_conn(|conn| {
                    conn.execute(
                        "INSERT INTO commitments (id, meeting_id, owner, text, status, created_at)
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                        params![id, meeting_id, owner, text, status, created_at],
                    )
                    .map_err(storage_err)?;
                    Ok(())
                })
                .unwrap();
        }
    }

    fn event(
        id: &str,
        series_id: Option<&str>,
        title: &str,
        starts_at: &str,
        attendees: Vec<Attendee>,
    ) -> CalendarEvent {
        CalendarEvent {
            id: id.into(),
            series_id: series_id.map(ToString::to_string),
            title: title.into(),
            starts_at: starts_at.into(),
            ends_at: starts_at.into(),
            calendar_name: "Work".into(),
            attendees,
            join_service: None,
            join_url: None,
            notes: None,
        }
    }

    #[test]
    fn link_event_twice_replaces_rows_and_syncs_frontmatter() {
        let env = TestEnv::new();
        let m = env.add_meeting("Weekly Sync", "2026-05-01T09:00:00Z", MeetingStatus::Ready);

        let first = event(
            "e1@2026-05-01T09:00:00Z",
            Some("ser-1"),
            "Weekly Sync",
            "2026-05-01T09:00:00Z",
            vec![Attendee {
                name: Some("Alice Chen".into()),
                email: Some("ALICE@example.com".into()),
            }],
        );
        env.store.link_event(&m.id, &first).unwrap();

        let second = event(
            "e2@2026-05-01T09:30:00Z",
            Some("ser-2"),
            "Weekly Sync",
            "2026-05-01T09:30:00Z",
            vec![
                Attendee {
                    name: Some("Bob Jones".into()),
                    email: Some("bob@example.com".into()),
                },
                Attendee {
                    name: Some("Cara Diaz".into()),
                    email: None,
                },
            ],
        );
        env.store.link_event(&m.id, &second).unwrap();

        let (stored_event, stored_series, identities): (String, Option<String>, Vec<String>) = env
            .store
            .with_conn(|conn| {
                let (eid, sid): (String, Option<String>) = conn
                    .query_row(
                        "SELECT event_id, series_id FROM meeting_events WHERE meeting_id = ?1",
                        params![m.id],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .map_err(storage_err)?;
                let mut stmt = conn
                    .prepare(
                        "SELECT identity FROM meeting_attendees WHERE meeting_id = ?1 ORDER BY identity",
                    )
                    .map_err(storage_err)?;
                let ids: Vec<String> = stmt
                    .query_map(params![m.id], |r| r.get(0))
                    .map_err(storage_err)?
                    .collect::<Result<_, _>>()
                    .map_err(storage_err)?;
                Ok((eid, sid, ids))
            })
            .unwrap();

        assert_eq!(stored_event, "e2@2026-05-01T09:30:00Z");
        assert_eq!(stored_series.as_deref(), Some("ser-2"));
        assert_eq!(identities, vec!["bob@example.com", "cara diaz"]);

        let md = fs::read_to_string(&m.vault_path).unwrap();
        assert!(md.contains("attendees:"));
        assert!(md.contains("Bob Jones <bob@example.com>"));
        assert!(md.contains("Cara Diaz"));
        assert!(!md.contains("alice@example.com"));
    }

    #[test]
    fn match_reasons_order_dedupe_status_and_time_cutoff() {
        let env = TestEnv::new();

        // Series match (oldest among matches, still ranked first because SameSeries).
        let series_m = env.add_meeting("Alpha", "2026-05-01T09:00:00Z", MeetingStatus::Ready);
        env.store
            .link_event(
                &series_m.id,
                &event(
                    "s1",
                    Some("ser-a"),
                    "Alpha",
                    "2026-05-01T09:00:00Z",
                    vec![Attendee {
                        name: Some("Alice Chen".into()),
                        email: Some("alice@example.com".into()),
                    }],
                ),
            )
            .unwrap();

        // Shared attendee match (email match).
        let att_m = env.add_meeting("Budget Chat", "2026-05-10T09:00:00Z", MeetingStatus::Ready);
        env.store
            .link_event(
                &att_m.id,
                &event(
                    "a1",
                    None,
                    "Budget Chat",
                    "2026-05-10T09:00:00Z",
                    vec![Attendee {
                        name: Some("Alice Chen".into()),
                        email: Some("alice@example.com".into()),
                    }],
                ),
            )
            .unwrap();

        // Similar title match.
        let title_m = env.add_meeting(
            "Roadmap Launch 2026-05-15",
            "2026-05-15T09:00:00Z",
            MeetingStatus::Ready,
        );

        // Must be ignored: not Ready, and future meeting.
        let failed = env.add_meeting(
            "Roadmap Launch",
            "2026-05-16T09:00:00Z",
            MeetingStatus::Failed,
        );
        let future = env.add_meeting(
            "Roadmap Launch",
            "2026-06-10T09:00:00Z",
            MeetingStatus::Ready,
        );
        let _ = (failed, future);

        let upcoming = event(
            "u1",
            Some("ser-a"),
            "Roadmap Launch 2026-06-01",
            "2026-06-01T09:00:00Z",
            vec![Attendee {
                name: Some("Alice Chen".into()),
                email: Some("alice@example.com".into()),
            }],
        );
        let brief = build_brief(&env.store, &upcoming).unwrap();
        let summary: Vec<(String, MatchReason)> = brief
            .past_meetings
            .into_iter()
            .map(|p| (p.meeting_id, p.reason))
            .collect();
        assert_eq!(
            summary,
            vec![
                (series_m.id, MatchReason::SameSeries),
                (att_m.id, MatchReason::SharedAttendees),
                (title_m.id, MatchReason::SimilarTitle),
            ]
        );
    }

    #[test]
    fn speaker_matching_requires_full_name_and_confirmed_or_auto() {
        let env = TestEnv::new();
        let m_full = env.add_meeting("Design A", "2026-05-01T09:00:00Z", MeetingStatus::Ready);
        env.add_speaker(&m_full.id, "Speaker 1", "Maya Patel", "auto");

        let m_suggested = env.add_meeting("Design B", "2026-05-02T09:00:00Z", MeetingStatus::Ready);
        env.add_speaker(&m_suggested.id, "Speaker 1", "Maya Patel", "suggested");

        let m_first_only =
            env.add_meeting("Design C", "2026-05-03T09:00:00Z", MeetingStatus::Ready);
        env.add_speaker(&m_first_only.id, "Speaker 1", "Maya", "confirmed");

        let upcoming_full = event(
            "u1",
            None,
            "Sync",
            "2026-06-01T09:00:00Z",
            vec![Attendee {
                name: Some("Maya Patel".into()),
                email: None,
            }],
        );
        let brief = build_brief(&env.store, &upcoming_full).unwrap();
        assert_eq!(brief.past_meetings.len(), 1);
        assert_eq!(brief.past_meetings[0].meeting_id, m_full.id);

        let upcoming_first = event(
            "u2",
            None,
            "Sync",
            "2026-06-01T09:00:00Z",
            vec![Attendee {
                name: Some("Maya".into()),
                email: None,
            }],
        );
        assert!(
            build_brief(&env.store, &upcoming_first)
                .unwrap()
                .past_meetings
                .is_empty()
        );
    }

    #[test]
    fn attendee_in_nearly_every_meeting_does_not_match_alone_on_multi_person_event() {
        let env = TestEnv::new();
        let boss = Attendee {
            name: Some("Jordan Boss".into()),
            email: Some("boss@example.com".into()),
        };
        let target = Attendee {
            name: Some("Priya Nair".into()),
            email: Some("priya@example.com".into()),
        };

        // 5 past meetings: boss is in all 5; priya is only in m3.
        let mut target_id = String::new();
        for i in 1..=5 {
            let m = env.add_meeting(
                &format!("Topic {i}"),
                &format!("2026-05-0{i}T09:00:00Z"),
                MeetingStatus::Ready,
            );
            let mut attendees = vec![boss.clone()];
            if i == 3 {
                attendees.push(target.clone());
                target_id = m.id.clone();
            }
            env.store
                .link_event(
                    &m.id,
                    &event(&format!("e{i}"), None, &m.title, &m.created_at, attendees),
                )
                .unwrap();
        }

        let upcoming = event(
            "u1",
            None,
            "Pricing",
            "2026-06-01T09:00:00Z",
            vec![boss, target],
        );
        let brief = build_brief(&env.store, &upcoming).unwrap();
        assert_eq!(brief.past_meetings.len(), 1);
        assert_eq!(brief.past_meetings[0].meeting_id, target_id);
    }

    #[test]
    fn generic_titles_never_match_on_title_alone() {
        let env = TestEnv::new();
        for title in ["Meeting", "Call", "Sync", "1:1", "Catch up", "Weekly Sync"] {
            env.add_meeting(title, "2026-05-01T09:00:00Z", MeetingStatus::Ready);
        }
        for title in ["Meeting", "Call", "Sync", "1:1", "Catch up", "Weekly Sync"] {
            let upcoming = event("u", None, title, "2026-06-01T09:00:00Z", Vec::new());
            let brief = build_brief(&env.store, &upcoming).unwrap();
            assert!(
                brief.past_meetings.is_empty(),
                "generic title {title:?} should not match"
            );
        }
    }

    #[test]
    fn attendee_match_does_not_match_conflicting_emails_with_same_name() {
        let env = TestEnv::new();
        let m = env.add_meeting("Intro", "2026-05-01T09:00:00Z", MeetingStatus::Ready);
        env.store
            .link_event(
                &m.id,
                &event(
                    "e1",
                    None,
                    "Intro",
                    "2026-05-01T09:00:00Z",
                    vec![Attendee {
                        name: Some("Alex Rivera".into()),
                        email: Some("alex@old.example".into()),
                    }],
                ),
            )
            .unwrap();

        let upcoming = event(
            "u1",
            None,
            "Catch up",
            "2026-06-01T09:00:00Z",
            vec![Attendee {
                name: Some("Alex Rivera".into()),
                email: Some("alex@new.example".into()),
            }],
        );
        assert!(
            build_brief(&env.store, &upcoming)
                .unwrap()
                .past_meetings
                .is_empty()
        );

        // When either side has no email, lowercased name matches.
        let upcoming_no_email = event(
            "u2",
            None,
            "Catch up",
            "2026-06-01T09:00:00Z",
            vec![Attendee {
                name: Some("alex rivera".into()),
                email: None,
            }],
        );
        assert_eq!(
            build_brief(&env.store, &upcoming_no_email)
                .unwrap()
                .past_meetings
                .len(),
            1
        );
    }

    #[test]
    fn excerpts_prefer_enhanced_strip_markdown_citations_and_handle_missing_files() {
        let env = TestEnv::new();
        let m_enh = env.add_meeting("Pricing", "2026-05-01T09:00:00Z", MeetingStatus::Ready);
        env.store
            .save_raw_notes(&m_enh.id, "- raw note", &[])
            .unwrap();
        let long_enhanced = format!(
            "## Summary\n\n- **Budget** approved [12:34] with [finance](https://example.com) through Q2 [75:30]. {}",
            "Detailed follow-up notes on rollout milestones and customer onboarding schedules. "
                .repeat(5)
        );
        env.store
            .save_enhanced_notes(&m_enh.id, &long_enhanced)
            .unwrap();

        let m_raw = env.add_meeting("Pricing", "2026-05-02T09:00:00Z", MeetingStatus::Ready);
        env.store
            .save_raw_notes(&m_raw.id, "- [ ] check *margins* [03:15]", &[])
            .unwrap();

        let m_missing = env.add_meeting("Pricing", "2026-05-03T09:00:00Z", MeetingStatus::Ready);
        fs::remove_file(&m_missing.vault_path).unwrap();

        let upcoming = event("u1", None, "Pricing", "2026-06-01T09:00:00Z", Vec::new());
        let brief = build_brief(&env.store, &upcoming).unwrap();
        assert_eq!(brief.past_meetings.len(), 3);

        // Newest first: m_missing, m_raw, m_enh.
        assert_eq!(brief.past_meetings[0].excerpt, None);
        assert_eq!(
            brief.past_meetings[1].excerpt.as_deref(),
            Some("check margins")
        );
        let enh = brief.past_meetings[2].excerpt.as_deref().unwrap();
        assert!(enh.starts_with("Summary Budget approved with finance through Q2."));
        assert!(!enh.contains("[12:34]"));
        assert!(!enh.contains("[75:30]"));
        assert!(!enh.contains("**"));
        assert!(!enh.contains("https://"));
        assert!(enh.ends_with('…'));
        assert!(enh.chars().count() <= EXCERPT_MAX_CHARS + 1);
    }

    #[test]
    fn index_brief_quotes_the_index_and_can_hide_local_only_meetings() {
        let env = TestEnv::new();
        let cloud = env.add_meeting("Pricing", "2026-05-01T09:00:00Z", MeetingStatus::Ready);
        env.store
            .save_raw_notes(&cloud.id, "- cloud margins", &[])
            .unwrap();
        let local = env.add_meeting("Pricing", "2026-05-02T09:00:00Z", MeetingStatus::Ready);
        env.store
            .save_raw_notes(&local.id, "- local secret", &[])
            .unwrap();
        env.store
            .with_conn(|conn| {
                conn.execute(
                    "UPDATE meetings SET local_only = 1 WHERE id = ?1",
                    params![local.id],
                )
                .map_err(storage_err)?;
                for (meeting, text) in [
                    (&cloud.id, "Send cloud deck"),
                    (&local.id, "Send local deck"),
                ] {
                    conn.execute(
                        "INSERT INTO commitments
                            (id, meeting_id, owner, text, status, due_hint, timestamp_ms,
                             created_at, user_owned)
                         VALUES (?1, ?2, NULL, ?3, 'open', NULL, NULL, '2026-05-02T10:00:00Z', 1)",
                        params![uuid::Uuid::new_v4().to_string(), meeting, text],
                    )
                    .map_err(storage_err)?;
                }
                Ok(())
            })
            .unwrap();
        // The vault files are gone: an index brief must not need them.
        fs::remove_file(&cloud.vault_path).unwrap();
        fs::remove_file(&local.vault_path).unwrap();

        let upcoming = event("u1", None, "Pricing", "2026-06-01T09:00:00Z", Vec::new());
        let hidden = build_brief_from(&env.store, &upcoming, ExcerptSource::Index, false).unwrap();
        assert_eq!(hidden.past_meetings.len(), 1);
        assert_eq!(hidden.past_meetings[0].meeting_id, cloud.id);
        assert_eq!(
            hidden.past_meetings[0].excerpt.as_deref(),
            Some("cloud margins")
        );
        let texts: Vec<&str> = hidden
            .open_commitments
            .iter()
            .map(|c| c.text.as_str())
            .collect();
        assert_eq!(texts, vec!["Send cloud deck"]);

        let shown = build_brief_from(&env.store, &upcoming, ExcerptSource::Index, true).unwrap();
        assert_eq!(shown.past_meetings.len(), 2);
        assert_eq!(
            shown.past_meetings[0].excerpt.as_deref(),
            Some("local secret")
        );
        assert_eq!(shown.open_commitments.len(), 2);
    }

    #[test]
    fn open_commitments_include_matched_meetings_and_attendee_owners_capped_at_ten() {
        let env = TestEnv::new();
        let matched = env.add_meeting("Roadmap", "2026-05-01T09:00:00Z", MeetingStatus::Ready);
        let unrelated = env.add_meeting("Other", "2026-05-02T09:00:00Z", MeetingStatus::Ready);

        // 12 open commitments across matched meeting and attendee owner, plus 1 done and 1 unrelated.
        for i in 1..=11 {
            env.add_commitment(
                &matched.id,
                Some("Someone Else"),
                &format!("Matched task {i}"),
                "open",
                &format!("2026-05-01T09:{i:02}:00Z"),
            );
        }
        env.add_commitment(
            &matched.id,
            Some("Alice Chen"),
            "Completed task",
            "done",
            "2026-05-05T09:00:00Z",
        );
        env.add_commitment(
            &unrelated.id,
            Some("alice chen"),
            "Owner task",
            "open",
            "2026-05-06T09:00:00Z",
        );
        env.add_commitment(
            &unrelated.id,
            Some("Unrelated Person"),
            "Should not appear",
            "open",
            "2026-05-07T09:00:00Z",
        );

        let upcoming = event(
            "u1",
            None,
            "Roadmap",
            "2026-06-01T09:00:00Z",
            vec![Attendee {
                name: Some("Alice Chen".into()),
                email: Some("alice@example.com".into()),
            }],
        );
        let brief = build_brief(&env.store, &upcoming).unwrap();
        assert_eq!(brief.open_commitments.len(), 10);
        assert_eq!(brief.open_commitments[0].text, "Owner task");
        assert!(
            brief
                .open_commitments
                .iter()
                .all(|c| c.status == CommitmentStatus::Open)
        );
        assert!(
            brief
                .open_commitments
                .iter()
                .all(|c| c.text != "Should not appear")
        );
    }

    #[test]
    fn no_history_returns_empty_brief() {
        let env = TestEnv::new();
        let upcoming = event("u1", None, "New Topic", "2026-06-01T09:00:00Z", Vec::new());
        let brief = build_brief(&env.store, &upcoming).unwrap();
        assert!(brief.past_meetings.is_empty());
        assert!(brief.open_commitments.is_empty());
    }
}
