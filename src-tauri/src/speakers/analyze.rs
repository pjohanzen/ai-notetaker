//! Listens to a finished recording, tells its voices apart, and compares them with stored
//! voiceprints.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;

use rusqlite::{OptionalExtension, params};

use crate::{
    audio::reader::{Channel, RecordingReader},
    contracts::{
        AppError, AppResult, SpeakerMatchState, Track, VOICE_MIN_LEAD, VOICE_MIN_MATCH_MS,
        VoiceStrictness, VoiceThresholds,
    },
    helper::ModelHelper,
    storage::Store,
};

use super::{
    EMBEDDING_DIM, VoiceRequest, cosine, decode_embedding, encode_embedding,
    grouping::{Clip, single_voice_with_threshold, split_voices_with_threshold},
    normalize,
};

/// Too short to judge a voice by.
const MIN_CLIP_MS: i64 = 1_000;
/// More of one segment adds time but little certainty.
const MAX_CLIP_MS: i64 = 20_000;
/// The clearest minute of a diarized label is enough to know the voice.
const MAX_LABEL_SPEECH_MS: i64 = 60_000;
const MAX_CLIPS_PER_LABEL: usize = 12;
/// A segment too short to judge only joins a neighbour within this gap.
const MAX_NEIGHBOR_GAP_MS: i64 = 10_000;
/// Between two different voices, the closer one must be closer by at least this much.
const CLEAR_GAP_MARGIN_MS: i64 = 1_000;
/// The model is not going to recover after this many failures in a row.
const MAX_FAILURES: u32 = 3;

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

/// Reads clips of the recording and turns them into embeddings.
struct Listener<'a> {
    reader: RecordingReader,
    channel: Channel,
    embedder: &'a mut dyn Embedder,
    heard: bool,
    failures: u32,
    error: Option<AppError>,
}

impl Listener<'_> {
    /// `None` when there is too little audio, or when the model failed on this clip.
    fn clip(&mut self, start_ms: i64, end_ms: i64) -> Option<Clip> {
        let ms = (end_ms - start_ms).min(MAX_CLIP_MS);
        if ms < MIN_CLIP_MS || self.failures >= MAX_FAILURES {
            return None;
        }
        let result = self
            .reader
            .read(start_ms, ms, self.channel)
            .and_then(|samples| {
                // A transcript can run past the end of the audio.
                let ms = ms.min(samples.len() as i64 / 16);
                if ms < MIN_CLIP_MS {
                    return Ok(None);
                }
                let mut embedding = self.embedder.embed(&samples)?;
                normalize(&mut embedding)?;
                Ok(Some(Clip { embedding, ms }))
            });
        match result {
            Ok(clip) => {
                if clip.is_some() {
                    self.heard = true;
                    self.failures = 0;
                }
                clip
            }
            Err(error) => {
                self.failures += 1;
                self.error = Some(error);
                None
            }
        }
    }

    /// One bad clip does not matter. A model that does not work must be reported, or every
    /// voice would look unknown for no visible reason.
    fn check(self) -> AppResult<()> {
        match self.error {
            Some(error) if !self.heard || self.failures >= MAX_FAILURES => Err(error),
            _ => Ok(()),
        }
    }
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
    let thresholds = store
        .settings()
        .map(|settings| settings.voice_strictness)
        .unwrap_or(VoiceStrictness::Balanced)
        .thresholds();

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

    // The `others` track never contains the microphone, so nothing has to be cut out of it. An
    // import has one track, and no `me` segments.
    let channel = if segments.iter().any(|s| s.track == Track::Me) {
        Channel::Others
    } else {
        Channel::Mix
    };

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

    let mut listener = Listener {
        reader: RecordingReader::open(audio_file)?,
        channel,
        embedder,
        heard: false,
        failures: 0,
        error: None,
    };
    let (relabels, observations) = if is_undiarized {
        split_undiarized(&others_segments, &mut listener, thresholds.same_voice)
    } else {
        (
            Vec::new(),
            observe_labels(
                &others_segments,
                &existing,
                &mut listener,
                thresholds.same_voice,
            ),
        )
    };
    listener.check()?;

    if relabels.is_empty() && observations.is_empty() {
        return Ok(());
    }

    let confirmed_ids: HashSet<String> = existing
        .values()
        .filter(|row| row.state == SpeakerMatchState::Confirmed)
        .filter_map(|row| row.speaker_id.clone())
        .collect();

    let decisions =
        classify_labels_with_thresholds(&observations, &voiceprints, &confirmed_ids, thresholds);
    let remove_stale_others = is_undiarized
        && !relabels.is_empty()
        && relabels.len() == others_segments.len()
        && !existing.contains_key("Others");

    store.with_conn(|conn| {
        let tx = conn.transaction().map_err(storage_err)?;
        if !relabels.is_empty() {
            // Listening takes a while. Someone may have named "Others" in the meantime.
            let decided: bool = tx
                .query_row(
                    "SELECT EXISTS (SELECT 1 FROM meeting_speakers
                     WHERE meeting_id = ?1 AND match_state IN ('confirmed', 'dismissed'))",
                    params![meeting_id],
                    |row| row.get(0),
                )
                .map_err(storage_err)?;
            if decided {
                return Ok(());
            }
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

/// One observation per diarized label that a person has not decided on.
fn observe_labels(
    segments: &[&SegmentRow],
    existing: &HashMap<String, ExistingSpeaker>,
    listener: &mut Listener<'_>,
    same_voice: f32,
) -> Vec<LabelObservation> {
    let mut by_label: BTreeMap<&str, Vec<(i64, i64)>> = BTreeMap::new();
    for segment in segments {
        let decided = existing.get(&segment.speaker_label).is_some_and(|row| {
            matches!(
                row.state,
                SpeakerMatchState::Confirmed | SpeakerMatchState::Dismissed
            )
        });
        if segment.speaker_label != "Others" && !decided {
            by_label
                .entry(&segment.speaker_label)
                .or_default()
                .push((segment.start_ms, segment.end_ms));
        }
    }

    by_label
        .into_iter()
        .map(|(label, mut spans)| {
            spans.sort_by_key(|&(start, end)| (start - end, start));
            let mut clips = Vec::new();
            let mut budget = MAX_LABEL_SPEECH_MS;
            for (start, end) in spans.into_iter().take(MAX_CLIPS_PER_LABEL) {
                if let Some(clip) = listener.clip(start, end.min(start + budget)) {
                    budget -= clip.ms;
                    clips.push(clip);
                }
            }
            let voice = single_voice_with_threshold(&clips, same_voice);
            LabelObservation {
                label: label.to_owned(),
                speech_ms: voice
                    .as_ref()
                    .map_or_else(|| clips.iter().map(|clip| clip.ms).sum(), |voice| voice.ms),
                embedding: voice.map(|voice| voice.embedding),
            }
        })
        .collect()
}

/// Splits a transcript without speakers into "Speaker 1", "Speaker 2" and so on. Returns the
/// new label of each segment that gets one, and one observation per speaker.
fn split_undiarized(
    segments: &[&SegmentRow],
    listener: &mut Listener<'_>,
    same_voice: f32,
) -> (Vec<(String, String)>, Vec<LabelObservation>) {
    let clips: Vec<Option<Clip>> = segments
        .iter()
        .map(|segment| listener.clip(segment.start_ms, segment.end_ms))
        .collect();
    let (voices, mut assigned) = split_voices_with_threshold(&clips, same_voice);

    let judged: Vec<(i64, i64, Option<usize>)> = segments
        .iter()
        .zip(&clips)
        .zip(&assigned)
        .filter(|((_, clip), _)| clip.is_some())
        .map(|((segment, _), voice)| (segment.start_ms, segment.end_ms, *voice))
        .collect();
    for (index, segment) in segments.iter().enumerate() {
        if clips[index].is_none() {
            assigned[index] = neighbor_voice(&judged, segment.start_ms, segment.end_ms);
        }
    }

    let label = |voice: usize| format!("Speaker {}", voice + 1);
    let relabels = segments
        .iter()
        .zip(assigned)
        .filter_map(|(segment, voice)| Some((segment.id.clone(), label(voice?))))
        .collect();
    let observations = voices
        .into_iter()
        .enumerate()
        .map(|(index, voice)| LabelObservation {
            label: label(index),
            embedding: Some(voice.embedding),
            speech_ms: voice.ms,
        })
        .collect();
    (relabels, observations)
}

/// Who a segment too short to judge belongs to, going by the judged segments around it.
/// `None` when that is not clear, or when the closest voice is itself unknown.
pub(crate) fn neighbor_voice(
    judged: &[(i64, i64, Option<usize>)],
    start_ms: i64,
    end_ms: i64,
) -> Option<usize> {
    let before = judged
        .iter()
        .filter(|(start, _, _)| *start <= start_ms)
        .map(|&(_, end, voice)| ((start_ms - end).max(0), voice))
        .min_by_key(|&(gap, _)| gap);
    let after = judged
        .iter()
        .filter(|(start, _, _)| *start > start_ms)
        .map(|&(start, _, voice)| ((start - end_ms).max(0), voice))
        .min_by_key(|&(gap, _)| gap);
    let (gap, voice) = match (before, after) {
        (Some(b), Some(a)) if a.1 == b.1 => (a.0.min(b.0), a.1),
        (Some(b), Some(a)) if a.0 >= b.0 + CLEAR_GAP_MARGIN_MS => b,
        (Some(b), Some(a)) if b.0 >= a.0 + CLEAR_GAP_MARGIN_MS => a,
        (Some(only), None) | (None, Some(only)) => only,
        _ => return None,
    };
    voice.filter(|_| gap <= MAX_NEIGHBOR_GAP_MS)
}

/// Applies matching thresholds, runner-up lead rule, and one-person-one-auto deduplication.
#[cfg(test)]
pub(crate) fn classify_labels(
    observations: &[LabelObservation],
    voiceprints: &[Voiceprint],
    confirmed_speaker_ids: &HashSet<String>,
) -> Vec<LabelDecision> {
    classify_labels_with_thresholds(
        observations,
        voiceprints,
        confirmed_speaker_ids,
        VoiceStrictness::Balanced.thresholds(),
    )
}

/// Applies the given matching thresholds, runner-up lead rule, and one-person-one-auto
/// deduplication.
pub(crate) fn classify_labels_with_thresholds(
    observations: &[LabelObservation],
    voiceprints: &[Voiceprint],
    confirmed_speaker_ids: &HashSet<String>,
    thresholds: VoiceThresholds,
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

        let (speaker_id, state, score) = if best_score >= thresholds.auto && has_lead {
            (
                Some(best_id.to_owned()),
                SpeakerMatchState::Auto,
                Some(best_score),
            )
        } else if best_score >= thresholds.suggest {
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
