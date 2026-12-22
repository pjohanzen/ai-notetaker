//! Speaker embedding extraction, clustering of undiarized transcripts, and voiceprint matching.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use rusqlite::{OptionalExtension, params};

use crate::{
    audio::reader::{Channel, RecordingReader},
    contracts::{
        AppError, AppResult, SpeakerMatchState, Track, VOICE_AUTO_THRESHOLD, VOICE_MIN_LEAD,
        VOICE_MIN_MATCH_MS, VOICE_SUGGEST_THRESHOLD,
    },
    helper::{MAX_SAMPLES, ModelHelper},
    storage::Store,
};

use super::{
    EMBEDDING_DIM, VoiceRequest, average_and_normalize, cosine, decode_embedding, encode_embedding,
    normalize,
};

/// Segments shorter than this are skipped (or treated as too short to judge when clustering).
const MIN_SEGMENT_MS: i64 = 1_000;
/// Maximum clear speech embedded per diarized label.
const MAX_LABEL_SPEECH_MS: i64 = 60_000;
/// Maximum distinct segments embedded per diarized label to bound Core ML work.
const MAX_SEGMENTS_PER_LABEL: usize = 12;
/// Minimum pairwise cosine required between segments of the same diarized label.
/// Below this, Deepgram likely reused a speaker number after a reconnect.
pub(crate) const COHERENCE_THRESHOLD: f32 = 0.55;
/// Average-linkage cosine merge threshold when splitting `Others` into `Speaker N`.
/// Clean synthetic same-voice clips scored 0.71–0.94; different voices scored at most 0.59.
pub(crate) const CLUSTER_MERGE_THRESHOLD: f32 = 0.62;
/// Caps the number of segments fed into average-linkage HAC so clustering stays bounded.
pub(crate) const MAX_CLUSTER_SEGMENTS: usize = 120;
/// A short segment only joins a neighbouring cluster within this gap.
const MAX_NEIGHBOR_GAP_MS: i64 = 10_000;
/// When between two different clusters, the closer one must lead by at least this much.
const CLEAR_GAP_MARGIN_MS: i64 = 1_000;
/// Max audio duration passed to one embed call (matches `helper::MAX_SAMPLES`).
const MAX_CALL_MS: i64 = (MAX_SAMPLES as i64 * 1_000) / 16_000;

pub(crate) trait Embedder {
    fn embed(&mut self, samples: &[f32]) -> AppResult<Vec<f32>>;
}

pub(crate) struct HelperEmbedder<'a> {
    pub helper: &'a ModelHelper,
    pub model_path: String,
}

impl Embedder for HelperEmbedder<'_> {
    fn embed(&mut self, samples: &[f32]) -> AppResult<Vec<f32>> {
        let request = VoiceRequest {
            model_path: self.model_path.clone(),
        };
        let bytes = self.helper.call(&request, samples)?;
        let mut vec = decode_embedding(&bytes).ok_or_else(|| {
            AppError::LocalModel("Voice helper returned a malformed embedding.".into())
        })?;
        normalize(&mut vec)?;
        Ok(vec)
    }
}

#[derive(Debug, Clone)]
struct SegmentRow {
    id: String,
    track: Track,
    speaker_label: String,
    start_ms: i64,
    end_ms: i64,
}

#[derive(Debug, Clone)]
struct ExistingSpeaker {
    speaker_id: Option<String>,
    state: SpeakerMatchState,
}

#[derive(Debug, Clone)]
pub(crate) struct Voiceprint {
    pub speaker_id: String,
    pub embedding: Vec<f32>,
}

#[derive(Debug, Clone)]
pub(crate) struct LabelObservation {
    pub label: String,
    pub embedding: Option<Vec<f32>>,
    pub speech_ms: i64,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct LabelDecision {
    pub label: String,
    pub speaker_id: Option<String>,
    pub state: SpeakerMatchState,
    pub score: Option<f32>,
    pub embedding: Option<Vec<f32>>,
    pub speech_ms: i64,
}

#[derive(Debug, Clone)]
pub(crate) struct ClusterSegment {
    pub id: String,
    pub start_ms: i64,
    pub end_ms: i64,
    pub clear_intervals: Vec<(i64, i64)>,
}

#[derive(Debug, Clone)]
pub(crate) struct ClusteringResult {
    /// Segment id -> new label (`"Speaker 1"`, `"Speaker 2"`, ...). Only assigned segments appear.
    pub relabels: Vec<(String, String)>,
    /// One observation per created `"Speaker N"` label.
    pub labels: Vec<LabelObservation>,
}

fn state_from_str(s: &str) -> SpeakerMatchState {
    match s {
        "suggested" => SpeakerMatchState::Suggested,
        "auto" => SpeakerMatchState::Auto,
        "confirmed" => SpeakerMatchState::Confirmed,
        "dismissed" => SpeakerMatchState::Dismissed,
        _ => SpeakerMatchState::Unknown,
    }
}

fn state_to_str(state: SpeakerMatchState) -> &'static str {
    match state {
        SpeakerMatchState::Unknown => "unknown",
        SpeakerMatchState::Suggested => "suggested",
        SpeakerMatchState::Auto => "auto",
        SpeakerMatchState::Confirmed => "confirmed",
        SpeakerMatchState::Dismissed => "dismissed",
    }
}

fn storage_err(err: impl std::fmt::Display) -> AppError {
    AppError::Storage(err.to_string())
}

pub(crate) fn analyze_meeting_with_embedder(
    store: &Store,
    embedder: &mut dyn Embedder,
    model_id: &str,
    meeting_id: &str,
) -> AppResult<()> {
    let (audio_path, segments, existing, voiceprints) = store.with_conn(|conn| {
        let audio_path: Option<String> = conn
            .prepare_cached("SELECT audio_path FROM meetings WHERE id = ?1")
            .map_err(storage_err)?
            .query_row(params![meeting_id], |row| row.get(0))
            .optional()
            .map_err(storage_err)?
            .ok_or_else(|| AppError::NotFound(format!("Meeting not found: {meeting_id}")))?;

        let segments = {
            let mut stmt = conn
                .prepare_cached(
                    "SELECT id, track, speaker_label, start_ms, end_ms
                     FROM transcript_segments
                     WHERE meeting_id = ?1
                     ORDER BY start_ms ASC, rowid ASC",
                )
                .map_err(storage_err)?;
            let rows = stmt
                .query_map(params![meeting_id], |row| {
                    let track_str: String = row.get(1)?;
                    Ok(SegmentRow {
                        id: row.get(0)?,
                        track: if track_str == "me" {
                            Track::Me
                        } else {
                            Track::Others
                        },
                        speaker_label: row.get(2)?,
                        start_ms: row.get(3)?,
                        end_ms: row.get(4)?,
                    })
                })
                .map_err(storage_err)?;
            rows.collect::<Result<Vec<_>, _>>().map_err(storage_err)?
        };

        let existing = {
            let mut stmt = conn
                .prepare_cached(
                    "SELECT label, speaker_id, match_state
                     FROM meeting_speakers
                     WHERE meeting_id = ?1",
                )
                .map_err(storage_err)?;
            let rows = stmt
                .query_map(params![meeting_id], |row| {
                    let state_str: String = row.get(2)?;
                    Ok((
                        row.get::<_, String>(0)?,
                        ExistingSpeaker {
                            speaker_id: row.get(1)?,
                            state: state_from_str(&state_str),
                        },
                    ))
                })
                .map_err(storage_err)?;
            rows.collect::<Result<HashMap<_, _>, _>>()
                .map_err(storage_err)?
        };

        let voiceprints = {
            let mut stmt = conn
                .prepare_cached(
                    "SELECT speaker_id, embedding
                     FROM speaker_voiceprints
                     WHERE embedding_model = ?1",
                )
                .map_err(storage_err)?;
            let rows = stmt
                .query_map(params![model_id], |row| {
                    let speaker_id: String = row.get(0)?;
                    let blob: Vec<u8> = row.get(1)?;
                    Ok((speaker_id, blob))
                })
                .map_err(storage_err)?;
            let mut list = Vec::new();
            for row in rows {
                let (speaker_id, blob) = row.map_err(storage_err)?;
                if let Some(embedding) = decode_embedding(&blob) {
                    list.push(Voiceprint {
                        speaker_id,
                        embedding,
                    });
                }
            }
            list
        };

        Ok((audio_path, segments, existing, voiceprints))
    })?;

    let Some(audio_path) = audio_path else {
        return Ok(());
    };
    let audio_file = Path::new(&audio_path);
    if !audio_file.is_file() {
        return Ok(());
    }

    let me_raw: Vec<(i64, i64)> = segments
        .iter()
        .filter(|s| s.track == Track::Me)
        .map(|s| (s.start_ms, s.end_ms))
        .collect();
    let channel = if me_raw.is_empty() {
        Channel::Mix
    } else {
        Channel::Others
    };
    let me_intervals = merge_intervals(&me_raw);

    let others_segments: Vec<&SegmentRow> = segments
        .iter()
        .filter(|s| s.track == Track::Others && s.speaker_label != "Me")
        .collect();
    if others_segments.is_empty() {
        return Ok(());
    }

    let is_undiarized = others_segments.iter().all(|s| s.speaker_label == "Others");
    let has_user_decision = existing.values().any(|row| {
        matches!(
            row.state,
            SpeakerMatchState::Confirmed | SpeakerMatchState::Dismissed
        )
    });

    if is_undiarized && has_user_decision {
        return Ok(());
    }

    let mut reader = RecordingReader::open(audio_file)?;

    let (relabels, observations) = if is_undiarized {
        let cluster_segs: Vec<ClusterSegment> = others_segments
            .iter()
            .map(|seg| ClusterSegment {
                id: seg.id.clone(),
                start_ms: seg.start_ms,
                end_ms: seg.end_ms,
                clear_intervals: subtract_intervals(seg.start_ms, seg.end_ms, &me_intervals),
            })
            .collect();
        let clustered = cluster_undiarized(&cluster_segs, |start_ms, end_ms| {
            read_and_embed(&mut reader, channel, embedder, start_ms, end_ms)
        })?;
        (clustered.relabels, clustered.labels)
    } else {
        let obs = extract_diarized_observations(
            &others_segments,
            &me_intervals,
            &existing,
            &mut reader,
            channel,
            embedder,
        )?;
        (Vec::new(), obs)
    };

    if relabels.is_empty() && observations.is_empty() {
        return Ok(());
    }

    let confirmed_ids: HashSet<String> = existing
        .values()
        .filter(|row| row.state == SpeakerMatchState::Confirmed)
        .filter_map(|row| row.speaker_id.clone())
        .collect();

    let decisions = classify_labels(&observations, &voiceprints, &confirmed_ids);
    let remove_stale_others = is_undiarized
        && !relabels.is_empty()
        && relabels.len() == others_segments.len()
        && !existing.contains_key("Others");

    store.with_conn(|conn| {
        let tx = conn.transaction().map_err(storage_err)?;
        if !relabels.is_empty() {
            let mut stmt = tx
                .prepare_cached("UPDATE transcript_segments SET speaker_label = ?2 WHERE id = ?1")
                .map_err(storage_err)?;
            for (seg_id, new_label) in &relabels {
                stmt.execute(params![seg_id, new_label])
                    .map_err(storage_err)?;
            }
        }

        if remove_stale_others {
            tx.prepare_cached(
                "DELETE FROM meeting_speakers
                 WHERE meeting_id = ?1 AND label = 'Others'
                   AND match_state NOT IN ('confirmed', 'dismissed')",
            )
            .map_err(storage_err)?
            .execute(params![meeting_id])
            .map_err(storage_err)?;
        }

        {
            let mut stmt = tx
                .prepare_cached(
                    "INSERT INTO meeting_speakers
                        (meeting_id, label, speaker_id, match_state, score, embedding, embedding_model, speech_ms)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
                     ON CONFLICT(meeting_id, label) DO UPDATE SET
                        speaker_id = excluded.speaker_id,
                        match_state = excluded.match_state,
                        score = excluded.score,
                        embedding = excluded.embedding,
                        embedding_model = excluded.embedding_model,
                        speech_ms = excluded.speech_ms
                     WHERE meeting_speakers.match_state NOT IN ('confirmed', 'dismissed')",
                )
                .map_err(storage_err)?;

            for decision in &decisions {
                if let Some(prev) = existing.get(&decision.label)
                    && matches!(
                        prev.state,
                        SpeakerMatchState::Confirmed | SpeakerMatchState::Dismissed
                    )
                {
                    continue;
                }
                let (blob, model): (Option<Vec<u8>>, Option<&str>) = match &decision.embedding {
                    Some(emb) => (Some(encode_embedding(emb)), Some(model_id)),
                    None => (None, None),
                };
                stmt.execute(params![
                    meeting_id,
                    decision.label,
                    decision.speaker_id,
                    state_to_str(decision.state),
                    decision.score.map(f64::from),
                    blob,
                    model,
                    decision.speech_ms,
                ])
                .map_err(storage_err)?;
            }
        }

        tx.commit().map_err(storage_err)?;
        Ok(())
    })?;

    store.sync_people(meeting_id)
}

fn read_and_embed(
    reader: &mut RecordingReader,
    channel: Channel,
    embedder: &mut dyn Embedder,
    start_ms: i64,
    end_ms: i64,
) -> AppResult<Vec<f32>> {
    let duration_ms = (end_ms - start_ms).clamp(0, MAX_CALL_MS);
    let samples = reader.read(start_ms, duration_ms, channel)?;
    if samples.is_empty() {
        return Err(AppError::LocalModel("Audio segment had no samples.".into()));
    }
    let mut emb = embedder.embed(&samples)?;
    normalize(&mut emb)?;
    Ok(emb)
}

fn extract_diarized_observations(
    others_segments: &[&SegmentRow],
    me_intervals: &[(i64, i64)],
    existing: &HashMap<String, ExistingSpeaker>,
    reader: &mut RecordingReader,
    channel: Channel,
    embedder: &mut dyn Embedder,
) -> AppResult<Vec<LabelObservation>> {
    let mut by_label: HashMap<&str, Vec<(i64, i64)>> = HashMap::new();
    for seg in others_segments {
        if seg.speaker_label == "Others" {
            continue;
        }
        let clear = subtract_intervals(seg.start_ms, seg.end_ms, me_intervals);
        let entry = by_label.entry(seg.speaker_label.as_str()).or_default();
        for (s, e) in clear {
            if e - s >= MIN_SEGMENT_MS {
                entry.push((s, e));
            }
        }
    }

    let mut labels: Vec<&str> = by_label.keys().copied().collect();
    labels.sort_unstable();

    let mut observations = Vec::with_capacity(labels.len());
    for label in labels {
        if let Some(prev) = existing.get(label)
            && matches!(
                prev.state,
                SpeakerMatchState::Confirmed | SpeakerMatchState::Dismissed
            )
        {
            continue;
        }

        let mut intervals = by_label.remove(label).unwrap_or_default();
        // Longest clear pieces first, tie-break by start time for determinism.
        intervals.sort_by(|a, b| (b.1 - b.0).cmp(&(a.1 - a.0)).then_with(|| a.0.cmp(&b.0)));

        let mut selected = Vec::new();
        let mut budget = MAX_LABEL_SPEECH_MS;
        for (s, e) in intervals {
            if selected.len() >= MAX_SEGMENTS_PER_LABEL || budget < MIN_SEGMENT_MS {
                break;
            }
            let dur = (e - s).min(budget).min(MAX_CALL_MS);
            if dur >= MIN_SEGMENT_MS {
                selected.push((s, s + dur));
                budget -= dur;
            }
        }

        if selected.is_empty() {
            observations.push(LabelObservation {
                label: label.to_owned(),
                embedding: None,
                speech_ms: 0,
            });
            continue;
        }

        let mut pieces = Vec::with_capacity(selected.len());
        let mut speech_ms = 0_i64;
        for (s, e) in selected {
            match read_and_embed(reader, channel, embedder, s, e) {
                Ok(emb) => {
                    let dur = e - s;
                    speech_ms += dur;
                    pieces.push((emb, dur as f64));
                }
                Err(_) => continue,
            }
        }

        if pieces.is_empty() {
            observations.push(LabelObservation {
                label: label.to_owned(),
                embedding: None,
                speech_ms: 0,
            });
            continue;
        }

        if !are_pieces_coherent(&pieces) {
            observations.push(LabelObservation {
                label: label.to_owned(),
                embedding: None,
                speech_ms,
            });
            continue;
        }

        let embedding = average_and_normalize(&pieces)?;
        observations.push(LabelObservation {
            label: label.to_owned(),
            embedding: Some(embedding),
            speech_ms,
        });
    }

    Ok(observations)
}

/// Checks whether all embedded segments for one diarized label sound like the same person.
pub(crate) fn are_pieces_coherent(pieces: &[(Vec<f32>, f64)]) -> bool {
    if pieces.len() <= 1 {
        return true;
    }
    for i in 0..pieces.len() {
        for j in (i + 1)..pieces.len() {
            if cosine(&pieces[i].0, &pieces[j].0) < COHERENCE_THRESHOLD {
                return false;
            }
        }
    }
    true
}

/// Groups undiarized `Others` segments by voice using bounded average-linkage clustering on cosine.
pub(crate) fn cluster_undiarized(
    segments: &[ClusterSegment],
    mut embed_interval: impl FnMut(i64, i64) -> AppResult<Vec<f32>>,
) -> AppResult<ClusteringResult> {
    if segments.is_empty() {
        return Ok(ClusteringResult {
            relabels: Vec::new(),
            labels: Vec::new(),
        });
    }

    // For each segment, pick its longest clear interval >= MIN_SEGMENT_MS.
    let mut judgeable: Vec<(usize, i64, i64, i64)> = Vec::new();
    for (idx, seg) in segments.iter().enumerate() {
        let best = seg
            .clear_intervals
            .iter()
            .copied()
            .filter(|&(s, e)| e - s >= MIN_SEGMENT_MS)
            .max_by(|a, b| (a.1 - a.0).cmp(&(b.1 - b.0)).then_with(|| b.0.cmp(&a.0)));
        if let Some((s, e)) = best {
            let dur = (e - s).min(MAX_CALL_MS);
            judgeable.push((idx, s, s + dur, dur));
        }
    }

    if judgeable.is_empty() {
        return Ok(ClusteringResult {
            relabels: Vec::new(),
            labels: Vec::new(),
        });
    }

    // Bound clustering work on long meetings: pick at most MAX_CLUSTER_SEGMENTS longest segments.
    if judgeable.len() > MAX_CLUSTER_SEGMENTS {
        judgeable.sort_by(|a, b| b.3.cmp(&a.3).then_with(|| a.1.cmp(&b.1)));
        judgeable.truncate(MAX_CLUSTER_SEGMENTS);
        judgeable.sort_by_key(|item| item.0);
    }

    let mut embedded: Vec<(usize, Vec<f32>, i64)> = Vec::with_capacity(judgeable.len());
    for (seg_idx, s, e, dur) in judgeable {
        if let Ok(emb) = embed_interval(s, e) {
            embedded.push((seg_idx, emb, dur));
        }
    }

    if embedded.is_empty() {
        return Ok(ClusteringResult {
            relabels: Vec::new(),
            labels: Vec::new(),
        });
    }

    let cluster_members = average_linkage_cluster(
        &embedded
            .iter()
            .map(|(_, e, _)| e.as_slice())
            .collect::<Vec<_>>(),
        CLUSTER_MERGE_THRESHOLD,
    );

    // Order clusters by first appearance (`start_ms`, then segment index).
    let mut ordered_clusters: Vec<(i64, usize, Vec<usize>)> = cluster_members
        .into_iter()
        .map(|members| {
            let first = members
                .iter()
                .map(|&m| {
                    let seg_idx = embedded[m].0;
                    (segments[seg_idx].start_ms, seg_idx)
                })
                .min()
                .unwrap_or((i64::MAX, usize::MAX));
            (first.0, first.1, members)
        })
        .collect();
    ordered_clusters.sort_by_key(|(start_ms, seg_idx, _)| (*start_ms, *seg_idx));

    let mut assigned: Vec<Option<usize>> = vec![None; segments.len()];
    let mut observations = Vec::with_capacity(ordered_clusters.len());
    for (cluster_idx, (_, _, members)) in ordered_clusters.into_iter().enumerate() {
        let label = format!("Speaker {}", cluster_idx + 1);
        let mut weighted = Vec::with_capacity(members.len());
        let mut speech_ms = 0_i64;
        for m in members {
            let (seg_idx, ref emb, dur) = embedded[m];
            assigned[seg_idx] = Some(cluster_idx);
            speech_ms += dur;
            weighted.push((emb.clone(), dur as f64));
        }
        let embedding = average_and_normalize(&weighted)?;
        observations.push(LabelObservation {
            label,
            embedding: Some(embedding),
            speech_ms,
        });
    }

    // Assign unjudged (short / overflow) segments to their closest timed neighbour only when clear.
    let judged_indices: Vec<usize> = assigned
        .iter()
        .enumerate()
        .filter_map(|(idx, c)| c.map(|_| idx))
        .collect();

    for seg_idx in 0..segments.len() {
        if assigned[seg_idx].is_some() {
            continue;
        }
        let seg = &segments[seg_idx];
        let mut best_prev: Option<(i64, usize)> = None;
        let mut best_next: Option<(i64, usize)> = None;
        for &j in &judged_indices {
            let Some(cluster_idx) = assigned[j] else {
                continue;
            };
            let other = &segments[j];
            if other.start_ms <= seg.start_ms {
                let gap = (seg.start_ms - other.end_ms).max(0);
                if best_prev.is_none_or(|(d, _)| gap < d) {
                    best_prev = Some((gap, cluster_idx));
                }
            }
            if other.start_ms >= seg.start_ms {
                let gap = (other.start_ms - seg.end_ms).max(0);
                if best_next.is_none_or(|(d, _)| gap < d) {
                    best_next = Some((gap, cluster_idx));
                }
            }
        }

        let picked = match (best_prev, best_next) {
            (Some((dp, cp)), Some((dn, cn))) if cp == cn => {
                (dp.min(dn) <= MAX_NEIGHBOR_GAP_MS).then_some(cp)
            }
            (Some((dp, cp)), Some((dn, cn))) => {
                if dp <= MAX_NEIGHBOR_GAP_MS
                    && (dn >= dp + CLEAR_GAP_MARGIN_MS || (dp == 0 && dn > 0))
                {
                    Some(cp)
                } else if dn <= MAX_NEIGHBOR_GAP_MS
                    && (dp >= dn + CLEAR_GAP_MARGIN_MS || (dn == 0 && dp > 0))
                {
                    Some(cn)
                } else {
                    None
                }
            }
            (Some((dp, cp)), None) => (dp <= MAX_NEIGHBOR_GAP_MS).then_some(cp),
            (None, Some((dn, cn))) => (dn <= MAX_NEIGHBOR_GAP_MS).then_some(cn),
            (None, None) => None,
        };
        assigned[seg_idx] = picked;
    }

    let mut relabels = Vec::new();
    for (seg_idx, cluster_opt) in assigned.into_iter().enumerate() {
        if let Some(cluster_idx) = cluster_opt {
            relabels.push((
                segments[seg_idx].id.clone(),
                format!("Speaker {}", cluster_idx + 1),
            ));
        }
    }

    Ok(ClusteringResult {
        relabels,
        labels: observations,
    })
}

/// Lance-Williams average-linkage HAC (UPGMA) on cosine similarity.
/// Callers bound `vectors.len() <= MAX_CLUSTER_SEGMENTS`.
pub(crate) fn average_linkage_cluster(vectors: &[&[f32]], threshold: f32) -> Vec<Vec<usize>> {
    let n = vectors.len();
    if n == 0 {
        return Vec::new();
    }
    if n == 1 {
        return vec![vec![0]];
    }

    let mut sim = vec![0.0_f32; n * n];
    for i in 0..n {
        for j in (i + 1)..n {
            let c = cosine(vectors[i], vectors[j]);
            sim[i * n + j] = c;
            sim[j * n + i] = c;
        }
    }

    let mut active = vec![true; n];
    let mut members: Vec<Vec<usize>> = (0..n).map(|i| vec![i]).collect();

    loop {
        let mut best: Option<(f32, usize, usize)> = None;
        for i in 0..n {
            if !active[i] {
                continue;
            }
            for j in (i + 1)..n {
                if !active[j] {
                    continue;
                }
                let s = sim[i * n + j];
                if best.is_none_or(|(bs, _, _)| s > bs) {
                    best = Some((s, i, j));
                }
            }
        }
        let Some((best_sim, a, b)) = best else {
            break;
        };
        if best_sim < threshold {
            break;
        }

        let na = members[a].len() as f32;
        let nb = members[b].len() as f32;
        let total = na + nb;
        for k in 0..n {
            if !active[k] || k == a || k == b {
                continue;
            }
            let updated = (sim[a * n + k] * na + sim[b * n + k] * nb) / total;
            sim[a * n + k] = updated;
            sim[k * n + a] = updated;
        }
        let merged_b = std::mem::take(&mut members[b]);
        members[a].extend(merged_b);
        active[b] = false;
    }

    active
        .into_iter()
        .enumerate()
        .filter(|&(_, is_active)| is_active)
        .map(|(i, _)| std::mem::take(&mut members[i]))
        .collect()
}

/// Applies matching thresholds, runner-up lead rule, and one-person-one-auto deduplication.
pub(crate) fn classify_labels(
    observations: &[LabelObservation],
    voiceprints: &[Voiceprint],
    confirmed_speaker_ids: &HashSet<String>,
) -> Vec<LabelDecision> {
    let mut decisions = Vec::with_capacity(observations.len());

    for obs in observations {
        let Some(ref emb) = obs.embedding else {
            decisions.push(LabelDecision {
                label: obs.label.clone(),
                speaker_id: None,
                state: SpeakerMatchState::Unknown,
                score: None,
                embedding: None,
                speech_ms: obs.speech_ms,
            });
            continue;
        };

        if obs.speech_ms < VOICE_MIN_MATCH_MS
            || voiceprints.is_empty()
            || emb.len() != EMBEDDING_DIM
        {
            decisions.push(LabelDecision {
                label: obs.label.clone(),
                speaker_id: None,
                state: SpeakerMatchState::Unknown,
                score: None,
                embedding: Some(emb.clone()),
                speech_ms: obs.speech_ms,
            });
            continue;
        }

        // A person's score is their best voiceprint.
        let mut best_by_person: HashMap<&str, f32> = HashMap::new();
        for vp in voiceprints {
            if vp.embedding.len() != emb.len() {
                continue;
            }
            let score = cosine(emb, &vp.embedding);
            best_by_person
                .entry(vp.speaker_id.as_str())
                .and_modify(|best| {
                    if score > *best {
                        *best = score;
                    }
                })
                .or_insert(score);
        }

        let mut ranked: Vec<(&str, f32)> = best_by_person.into_iter().collect();
        ranked.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(b.0)));

        let Some(&(best_id, best_score)) = ranked.first() else {
            decisions.push(LabelDecision {
                label: obs.label.clone(),
                speaker_id: None,
                state: SpeakerMatchState::Unknown,
                score: None,
                embedding: Some(emb.clone()),
                speech_ms: obs.speech_ms,
            });
            continue;
        };

        let has_lead = ranked
            .get(1)
            .is_none_or(|&(_, runner_up)| best_score - runner_up >= VOICE_MIN_LEAD);

        let (speaker_id, state, score) = if best_score >= VOICE_AUTO_THRESHOLD && has_lead {
            (
                Some(best_id.to_owned()),
                SpeakerMatchState::Auto,
                Some(best_score),
            )
        } else if best_score >= VOICE_SUGGEST_THRESHOLD {
            (
                Some(best_id.to_owned()),
                SpeakerMatchState::Suggested,
                Some(best_score),
            )
        } else {
            (None, SpeakerMatchState::Unknown, None)
        };

        decisions.push(LabelDecision {
            label: obs.label.clone(),
            speaker_id,
            state,
            score,
            embedding: Some(emb.clone()),
            speech_ms: obs.speech_ms,
        });
    }

    // One person cannot hold two Auto labels in the same meeting; if one is already Confirmed
    // for that person or two labels both qualify as Auto, keep only the strongest Auto.
    let mut autos_by_person: HashMap<String, Vec<usize>> = HashMap::new();
    for (idx, decision) in decisions.iter().enumerate() {
        if decision.state == SpeakerMatchState::Auto
            && let Some(ref speaker_id) = decision.speaker_id
        {
            if confirmed_speaker_ids.contains(speaker_id) {
                continue;
            }
            autos_by_person
                .entry(speaker_id.clone())
                .or_default()
                .push(idx);
        }
    }

    for decision in &mut decisions {
        if decision.state == SpeakerMatchState::Auto
            && let Some(ref speaker_id) = decision.speaker_id
            && confirmed_speaker_ids.contains(speaker_id)
        {
            decision.state = SpeakerMatchState::Suggested;
        }
    }

    for indices in autos_by_person.values() {
        if indices.len() <= 1 {
            continue;
        }
        let mut sorted = indices.clone();
        sorted.sort_by(|&a, &b| {
            let sa = decisions[a].score.unwrap_or(f32::NEG_INFINITY);
            let sb = decisions[b].score.unwrap_or(f32::NEG_INFINITY);
            sb.total_cmp(&sa)
                .then_with(|| decisions[a].label.cmp(&decisions[b].label))
        });
        for &demote_idx in &sorted[1..] {
            decisions[demote_idx].state = SpeakerMatchState::Suggested;
        }
    }

    decisions
}

pub(crate) fn merge_intervals(raw: &[(i64, i64)]) -> Vec<(i64, i64)> {
    let mut intervals: Vec<(i64, i64)> = raw.iter().copied().filter(|&(s, e)| e > s).collect();
    intervals.sort_unstable();
    let mut merged: Vec<(i64, i64)> = Vec::with_capacity(intervals.len());
    for (s, e) in intervals {
        if let Some(last) = merged.last_mut()
            && s <= last.1
        {
            last.1 = last.1.max(e);
        } else {
            merged.push((s, e));
        }
    }
    merged
}

/// Returns the sub-intervals of `[start, end)` that do not overlap any merged interval in `busy`.
pub(crate) fn subtract_intervals(start: i64, end: i64, busy: &[(i64, i64)]) -> Vec<(i64, i64)> {
    if end <= start {
        return Vec::new();
    }
    let mut cursor = start;
    let mut out = Vec::new();
    for &(bs, be) in busy {
        if be <= cursor {
            continue;
        }
        if bs >= end {
            break;
        }
        if bs > cursor {
            out.push((cursor, bs));
        }
        cursor = cursor.max(be);
        if cursor >= end {
            break;
        }
    }
    if cursor < end {
        out.push((cursor, end));
    }
    out
}
