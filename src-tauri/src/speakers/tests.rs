use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use rusqlite::params;
use tempfile::TempDir;

use super::analyze::{
    CLUSTER_MERGE_THRESHOLD, ClusterSegment, Embedder, LabelObservation, Voiceprint,
    analyze_meeting_with_embedder, are_pieces_coherent, average_linkage_cluster, classify_labels,
    cluster_undiarized, merge_intervals, subtract_intervals,
};
use super::model::{
    ScalarType, Window, decode_row0, f16_to_f32, fill_mask_row0, fill_window_into, plan_windows,
};
use super::*;
use crate::contracts::{
    Meeting, MeetingStatus, SegmentDraft, Settings, SpeakerMatchState, SpeakerTarget, Track,
    VOICE_AUTO_THRESHOLD, VOICE_MIN_ENROLL_MS, VOICE_MIN_LEAD, VOICE_MIN_MATCH_MS,
    VOICE_SUGGEST_THRESHOLD,
};

struct TestEnv {
    _root: TempDir,
    audio_dir: PathBuf,
    store: Store,
}

impl TestEnv {
    fn new() -> Self {
        let root = TempDir::new().unwrap();
        let db_path = root.path().join("data").join("notetaker.sqlite3");
        let audio_dir = root.path().join("audio");
        let vault_dir = root.path().join("vault");
        fs::create_dir_all(&audio_dir).unwrap();
        fs::create_dir_all(&vault_dir).unwrap();

        let store = Store::open_with_trasher(
            &db_path,
            &audio_dir,
            Box::new(|path: &Path| {
                let _ = fs::remove_file(path);
                Ok(())
            }),
        )
        .unwrap();

        store
            .save_settings(&Settings {
                vault_path: Some(vault_dir.to_string_lossy().into_owned()),
                ..Settings::default()
            })
            .unwrap();

        Self {
            _root: root,
            audio_dir,
            store,
        }
    }

    fn create_meeting(&self, title: &str) -> Meeting {
        self.store
            .create_meeting(Some(title), MeetingStatus::Ready)
            .unwrap()
    }

    /// Creates a real stereo 16 kHz PCM WAV where each time slice holds a distinct tone so
    /// a test embedder can map any read window deterministically to a fixed vector.
    fn create_tagged_audio(
        &self,
        name: &str,
        duration_sec: u32,
        markers: &[(f64, f64, f32)],
    ) -> PathBuf {
        let path = self.audio_dir.join(name);
        let rate: u32 = 16_000;
        let channels: u16 = 2;
        let total = (rate * duration_sec) as usize;
        let mut pcm = Vec::with_capacity(total * channels as usize * 2);
        for i in 0..total {
            let t = i as f64 / f64::from(rate);
            let mut hz = 440.0_f64;
            for &(s, e, tag_hz) in markers {
                if t >= s && t < e {
                    hz = f64::from(tag_hz);
                    break;
                }
            }
            let sample = ((0.4 * (2.0 * std::f64::consts::PI * hz * t).sin()) * 32_767.0) as i16;
            let bytes = sample.to_le_bytes();
            pcm.extend_from_slice(&bytes);
            pcm.extend_from_slice(&bytes);
        }
        let data_len = pcm.len() as u32;
        let mut wav = Vec::with_capacity(44 + pcm.len());
        wav.extend_from_slice(b"RIFF");
        wav.extend_from_slice(&(36 + data_len).to_le_bytes());
        wav.extend_from_slice(b"WAVE");
        wav.extend_from_slice(b"fmt ");
        wav.extend_from_slice(&16_u32.to_le_bytes());
        wav.extend_from_slice(&1_u16.to_le_bytes()); // PCM
        wav.extend_from_slice(&channels.to_le_bytes());
        wav.extend_from_slice(&rate.to_le_bytes());
        wav.extend_from_slice(&(rate * u32::from(channels) * 2).to_le_bytes());
        wav.extend_from_slice(&(channels * 2).to_le_bytes());
        wav.extend_from_slice(&16_u16.to_le_bytes());
        wav.extend_from_slice(b"data");
        wav.extend_from_slice(&data_len.to_le_bytes());
        wav.extend_from_slice(&pcm);
        fs::write(&path, wav).unwrap();
        path
    }

    fn seed_meeting_speaker(
        &self,
        meeting_id: &str,
        label: &str,
        embedding: Option<&[f32]>,
        speech_ms: i64,
    ) {
        self.store
            .with_conn(|conn| {
                let (blob, model): (Option<Vec<u8>>, Option<&str>) = match embedding {
                    Some(e) => (Some(encode_embedding(e)), Some(VOICE_EMBEDDING_MODEL)),
                    None => (None, None),
                };
                conn.execute(
                    "INSERT INTO meeting_speakers
                        (meeting_id, label, speaker_id, match_state, score, embedding, embedding_model, speech_ms)
                     VALUES (?1, ?2, NULL, 'unknown', NULL, ?3, ?4, ?5)",
                    params![meeting_id, label, blob, model, speech_ms],
                )
                .map_err(|e| AppError::Storage(e.to_string()))?;
                Ok(())
            })
            .unwrap();
    }

    fn insert_voiceprint(
        &self,
        speaker_id: &str,
        meeting_id: Option<&str>,
        embedding: &[f32],
        model: &str,
        created_at: &str,
    ) {
        self.store
            .with_conn(|conn| {
                conn.execute(
                    "INSERT INTO speaker_voiceprints
                        (id, speaker_id, meeting_id, embedding, embedding_model, speech_ms, created_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                    params![
                        uuid::Uuid::new_v4().to_string(),
                        speaker_id,
                        meeting_id,
                        encode_embedding(embedding),
                        model,
                        VOICE_MIN_ENROLL_MS,
                        created_at,
                    ],
                )
                .map_err(|e| AppError::Storage(e.to_string()))?;
                Ok(())
            })
            .unwrap();
    }

    fn frontmatter(&self, meeting: &Meeting) -> String {
        let content = fs::read_to_string(&meeting.vault_path).unwrap();
        let after = content.strip_prefix("---\n").unwrap();
        let end = after.find("\n---\n").unwrap();
        after[..end].to_string()
    }
}

fn seg(track: Track, label: &str, start_ms: i64, end_ms: i64, text: &str) -> SegmentDraft {
    SegmentDraft {
        track,
        speaker_label: label.to_owned(),
        start_ms,
        end_ms,
        text: text.to_owned(),
        is_final: true,
    }
}

/// Returns a unit vector of length `EMBEDDING_DIM` pointing along basis axis `axis`.
fn basis(axis: usize) -> Vec<f32> {
    let mut v = vec![0.0_f32; EMBEDDING_DIM];
    v[axis] = 1.0;
    v
}

/// Returns a unit vector whose cosine with `basis(0)` is exactly `c`,
/// with the orthogonal remainder along `basis(other_axis)`.
fn vec_at_cosine(c: f32, other_axis: usize) -> Vec<f32> {
    let mut v = vec![0.0_f32; EMBEDDING_DIM];
    v[0] = c;
    v[other_axis] = (1.0 - c * c).max(0.0).sqrt();
    normalize(&mut v).unwrap();
    v
}

/// Estimates dominant frequency among candidate Hz values using Goertzel-style projection.
fn detect_hz(samples: &[f32], candidates: &[f64]) -> f64 {
    let rate = 16_000.0_f64;
    let mut best = (candidates[0], -1.0_f64);
    for &hz in candidates {
        let (mut re, mut im) = (0.0_f64, 0.0_f64);
        for (i, &s) in samples.iter().enumerate() {
            let phase = 2.0 * std::f64::consts::PI * hz * i as f64 / rate;
            re += f64::from(s) * phase.cos();
            im += f64::from(s) * phase.sin();
        }
        let mag = (re * re + im * im).sqrt();
        if mag > best.1 {
            best = (hz, mag);
        }
    }
    best.0
}

struct ToneEmbedder {
    map: Vec<(f64, Vec<f32>)>,
    calls: usize,
}

impl Embedder for ToneEmbedder {
    fn embed(&mut self, samples: &[f32]) -> AppResult<Vec<f32>> {
        self.calls += 1;
        let hz_list: Vec<f64> = self.map.iter().map(|(hz, _)| *hz).collect();
        let detected = detect_hz(samples, &hz_list);
        let (_, vec) = self
            .map
            .iter()
            .find(|(hz, _)| (*hz - detected).abs() < 1.0)
            .ok_or_else(|| AppError::LocalModel("Unknown tone".into()))?;
        Ok(vec.clone())
    }
}

// ---------------------------------------------------------------- thresholds & rules

#[test]
fn threshold_edges_auto_suggest_and_unknown() {
    let obs = vec![LabelObservation {
        label: "Speaker 1".into(),
        embedding: Some(basis(0)),
        speech_ms: VOICE_MIN_MATCH_MS,
    }];
    let no_confirmed = HashSet::new();

    // Auto threshold: just below -> Suggested, at/above -> Auto.
    let below_auto = vec![Voiceprint {
        speaker_id: "alice".into(),
        embedding: vec_at_cosine(VOICE_AUTO_THRESHOLD - 0.002, 1),
    }];
    let d = classify_labels(&obs, &below_auto, &no_confirmed);
    assert_eq!(d[0].state, SpeakerMatchState::Suggested);
    assert_eq!(d[0].speaker_id.as_deref(), Some("alice"));

    let above_auto = vec![Voiceprint {
        speaker_id: "alice".into(),
        embedding: vec_at_cosine(VOICE_AUTO_THRESHOLD + 0.002, 1),
    }];
    let d = classify_labels(&obs, &above_auto, &no_confirmed);
    assert_eq!(d[0].state, SpeakerMatchState::Auto);
    assert_eq!(d[0].speaker_id.as_deref(), Some("alice"));

    // Suggest threshold: just below -> Unknown, at/above -> Suggested.
    let below_suggest = vec![Voiceprint {
        speaker_id: "alice".into(),
        embedding: vec_at_cosine(VOICE_SUGGEST_THRESHOLD - 0.002, 1),
    }];
    let d = classify_labels(&obs, &below_suggest, &no_confirmed);
    assert_eq!(d[0].state, SpeakerMatchState::Unknown);
    assert_eq!(d[0].speaker_id, None);
    assert_eq!(d[0].score, None);

    let above_suggest = vec![Voiceprint {
        speaker_id: "alice".into(),
        embedding: vec_at_cosine(VOICE_SUGGEST_THRESHOLD + 0.002, 1),
    }];
    let d = classify_labels(&obs, &above_suggest, &no_confirmed);
    assert_eq!(d[0].state, SpeakerMatchState::Suggested);
    assert_eq!(d[0].speaker_id.as_deref(), Some("alice"));
}

#[test]
fn lead_rule_demotes_close_runner_up_to_suggested() {
    let obs = vec![LabelObservation {
        label: "Speaker 1".into(),
        embedding: Some(basis(0)),
        speech_ms: VOICE_MIN_MATCH_MS,
    }];
    let no_confirmed = HashSet::new();

    // Runner-up just too close: lead = VOICE_MIN_LEAD - 0.002.
    let tight = vec![
        Voiceprint {
            speaker_id: "alice".into(),
            embedding: vec_at_cosine(0.86, 1),
        },
        Voiceprint {
            speaker_id: "bob".into(),
            embedding: vec_at_cosine(0.86 - VOICE_MIN_LEAD + 0.002, 2),
        },
    ];
    let d = classify_labels(&obs, &tight, &no_confirmed);
    assert_eq!(d[0].state, SpeakerMatchState::Suggested);
    assert_eq!(d[0].speaker_id.as_deref(), Some("alice"));

    // Runner-up far enough behind: lead = VOICE_MIN_LEAD + 0.002.
    let clear = vec![
        Voiceprint {
            speaker_id: "alice".into(),
            embedding: vec_at_cosine(0.86, 1),
        },
        Voiceprint {
            speaker_id: "bob".into(),
            embedding: vec_at_cosine(0.86 - VOICE_MIN_LEAD - 0.002, 2),
        },
    ];
    let d = classify_labels(&obs, &clear, &no_confirmed);
    assert_eq!(d[0].state, SpeakerMatchState::Auto);
    assert_eq!(d[0].speaker_id.as_deref(), Some("alice"));
}

#[test]
fn person_score_uses_best_voiceprint() {
    let obs = vec![LabelObservation {
        label: "Speaker 1".into(),
        embedding: Some(basis(0)),
        speech_ms: VOICE_MIN_MATCH_MS,
    }];
    let voiceprints = vec![
        Voiceprint {
            speaker_id: "alice".into(),
            embedding: basis(5), // 0.0
        },
        Voiceprint {
            speaker_id: "alice".into(),
            embedding: vec_at_cosine(0.90, 1), // 0.90
        },
    ];
    let d = classify_labels(&obs, &voiceprints, &HashSet::new());
    assert_eq!(d[0].state, SpeakerMatchState::Auto);
    assert_eq!(d[0].speaker_id.as_deref(), Some("alice"));
    assert!((d[0].score.unwrap() - 0.90).abs() < 1e-4);
}

#[test]
fn two_labels_for_one_person_keep_only_strongest_auto() {
    let obs = vec![
        LabelObservation {
            label: "Speaker 1".into(),
            embedding: Some(vec_at_cosine(0.82, 1)),
            speech_ms: VOICE_MIN_MATCH_MS,
        },
        LabelObservation {
            label: "Speaker 2".into(),
            embedding: Some(vec_at_cosine(0.95, 2)),
            speech_ms: VOICE_MIN_MATCH_MS,
        },
    ];
    let vps = vec![Voiceprint {
        speaker_id: "alice".into(),
        embedding: basis(0),
    }];
    let d = classify_labels(&obs, &vps, &HashSet::new());
    assert_eq!(d[0].label, "Speaker 1");
    assert_eq!(d[0].state, SpeakerMatchState::Suggested);
    assert_eq!(d[1].label, "Speaker 2");
    assert_eq!(d[1].state, SpeakerMatchState::Auto);

    // If Alice is already Confirmed on another label, Auto also demotes to Suggested.
    let mut confirmed = HashSet::new();
    confirmed.insert("alice".to_owned());
    let d = classify_labels(&obs, &vps, &confirmed);
    assert_eq!(d[0].state, SpeakerMatchState::Suggested);
    assert_eq!(d[1].state, SpeakerMatchState::Suggested);
}

#[test]
fn too_little_speech_is_never_compared() {
    let obs = vec![
        LabelObservation {
            label: "Speaker 1".into(),
            embedding: Some(basis(0)),
            speech_ms: VOICE_MIN_MATCH_MS - 1,
        },
        LabelObservation {
            label: "Speaker 2".into(),
            embedding: Some(basis(0)),
            speech_ms: VOICE_MIN_MATCH_MS,
        },
    ];
    let vps = vec![Voiceprint {
        speaker_id: "alice".into(),
        embedding: basis(0),
    }];
    let d = classify_labels(&obs, &vps, &HashSet::new());
    assert_eq!(d[0].state, SpeakerMatchState::Unknown);
    assert_eq!(d[0].speaker_id, None);
    assert_eq!(d[0].score, None);
    assert!(d[0].embedding.is_some());
    assert_eq!(d[1].state, SpeakerMatchState::Auto);
}

#[test]
fn coherence_rejects_mixed_voices() {
    assert!(are_pieces_coherent(&[(basis(0), 2000.0)]));
    assert!(are_pieces_coherent(&[
        (basis(0), 2000.0),
        (vec_at_cosine(0.75, 1), 2000.0),
    ]));
    assert!(!are_pieces_coherent(&[
        (basis(0), 2000.0),
        (basis(1), 2000.0),
    ]));
    // One intruder among several consistent pieces is caught.
    assert!(!are_pieces_coherent(&[
        (basis(0), 3000.0),
        (vec_at_cosine(0.85, 1), 3000.0),
        (vec_at_cosine(0.20, 2), 3000.0),
    ]));
}

// ---------------------------------------------------------------- clustering

#[test]
fn interval_merge_and_subtract_exclude_me_crosstalk() {
    let merged = merge_intervals(&[(1000, 3000), (2500, 4000), (6000, 7000)]);
    assert_eq!(merged, vec![(1000, 4000), (6000, 7000)]);
    assert_eq!(
        subtract_intervals(0, 8000, &merged),
        vec![(0, 1000), (4000, 6000), (7000, 8000)]
    );
    assert!(subtract_intervals(1500, 3500, &merged).is_empty());
}

#[test]
fn average_linkage_clusters_by_threshold() {
    let v0 = basis(0);
    let v1 = vec_at_cosine(0.85, 1);
    let v2 = basis(2);
    // Construct v2b close to v2.
    let mut v2b = basis(2);
    v2b[3] = 0.25;
    normalize(&mut v2b).unwrap();
    assert!(cosine(&v2, &v2b) >= CLUSTER_MERGE_THRESHOLD);
    assert!(cosine(&v0, &v2) < CLUSTER_MERGE_THRESHOLD);

    let groups = average_linkage_cluster(&[&v0, &v2, &v1, &v2b], CLUSTER_MERGE_THRESHOLD);
    assert_eq!(groups.len(), 2);
}

#[test]
fn cluster_undiarized_groups_voices_and_handles_short_segments() {
    let segs = vec![
        // Voice A at 0–3 s
        ClusterSegment {
            id: "a1".into(),
            start_ms: 0,
            end_ms: 3_000,
            clear_intervals: vec![(0, 3_000)],
        },
        // Short segment clearly closest to A (200 ms gap vs 5000 ms to B)
        ClusterSegment {
            id: "short_clear".into(),
            start_ms: 3_200,
            end_ms: 3_800,
            clear_intervals: vec![(3_200, 3_800)],
        },
        // Voice B at 8.8–12 s
        ClusterSegment {
            id: "b1".into(),
            start_ms: 8_800,
            end_ms: 12_000,
            clear_intervals: vec![(8_800, 12_000)],
        },
        // Ambiguous short segment between B (gap 400 ms) and A (gap 500 ms)
        ClusterSegment {
            id: "short_ambig".into(),
            start_ms: 12_400,
            end_ms: 12_900,
            clear_intervals: vec![(12_400, 12_900)],
        },
        // Voice A again at 13.4–16.4 s
        ClusterSegment {
            id: "a2".into(),
            start_ms: 13_400,
            end_ms: 16_400,
            clear_intervals: vec![(13_400, 16_400)],
        },
        // Isolated short segment far from everyone (> 10 s gap)
        ClusterSegment {
            id: "short_far".into(),
            start_ms: 40_000,
            end_ms: 40_500,
            clear_intervals: vec![(40_000, 40_500)],
        },
    ];

    let result = cluster_undiarized(&segs, |s, _e| {
        if !(5_000..13_000).contains(&s) {
            Ok(basis(0))
        } else {
            Ok(basis(1))
        }
    })
    .unwrap();

    let by_id: HashMap<&str, &str> = result
        .relabels
        .iter()
        .map(|(id, l)| (id.as_str(), l.as_str()))
        .collect();
    assert_eq!(by_id.get("a1"), Some(&"Speaker 1"));
    assert_eq!(by_id.get("a2"), Some(&"Speaker 1"));
    assert_eq!(by_id.get("b1"), Some(&"Speaker 2"));
    assert_eq!(by_id.get("short_clear"), Some(&"Speaker 1"));
    assert!(!by_id.contains_key("short_ambig"));
    assert!(!by_id.contains_key("short_far"));
    assert_eq!(result.labels.len(), 2);
}

#[test]
fn cluster_undiarized_single_voice_and_long_meeting_bound() {
    let single = vec![
        ClusterSegment {
            id: "s1".into(),
            start_ms: 0,
            end_ms: 2_000,
            clear_intervals: vec![(0, 2_000)],
        },
        ClusterSegment {
            id: "s2".into(),
            start_ms: 3_000,
            end_ms: 5_000,
            clear_intervals: vec![(3_000, 5_000)],
        },
    ];
    let res = cluster_undiarized(&single, |_, _| Ok(basis(0))).unwrap();
    assert_eq!(res.labels.len(), 1);
    assert_eq!(res.labels[0].label, "Speaker 1");

    // 250 segments must embed at most MAX_CLUSTER_SEGMENTS (120).
    let many: Vec<ClusterSegment> = (0..250)
        .map(|i| {
            let start = i * 3_000;
            ClusterSegment {
                id: format!("m{i}"),
                start_ms: start,
                end_ms: start + 2_000,
                clear_intervals: vec![(start, start + 2_000)],
            }
        })
        .collect();
    let mut embed_calls = 0;
    let res = cluster_undiarized(&many, |s, _| {
        embed_calls += 1;
        Ok(if (s / 3_000) % 2 == 0 {
            basis(0)
        } else {
            basis(1)
        })
    })
    .unwrap();
    assert!(embed_calls <= super::analyze::MAX_CLUSTER_SEGMENTS);
    assert_eq!(res.labels.len(), 2);
}

// ---------------------------------------------------------------- analyze_meeting integration

#[test]
fn analyze_meeting_missing_audio_changes_nothing() {
    let env = TestEnv::new();
    let meeting = env.create_meeting("No audio");
    env.store
        .insert_segments(
            &meeting.id,
            &[seg(Track::Others, "Speaker 1", 0, 5_000, "hi")],
        )
        .unwrap();
    let mut embedder = ToneEmbedder {
        map: vec![(300.0, basis(0))],
        calls: 0,
    };
    analyze_meeting_with_embedder(
        &env.store,
        &mut embedder,
        VOICE_EMBEDDING_MODEL,
        &meeting.id,
    )
    .unwrap();
    assert_eq!(embedder.calls, 0);
    assert!(env.store.meeting(&meeting.id).unwrap().speakers.is_empty());
}

#[test]
fn analyze_meeting_diarized_idempotence_confirmed_dismissed_and_no_auto_voiceprint() {
    let env = TestEnv::new();
    let audio = env.create_tagged_audio(
        "call.wav",
        24,
        &[
            (0.0, 6.0, 300.0),   // Speaker 1: Alice
            (6.0, 12.0, 600.0),  // Speaker 2: Bob
            (12.0, 18.0, 900.0), // Speaker 3: incoherent mix (part 1)
            (18.0, 24.0, 300.0), // Speaker 3: incoherent mix (part 2)
        ],
    );
    let meeting = env.create_meeting("Team sync");
    env.store
        .finish_meeting(&meeting.id, 24, Some(&audio))
        .unwrap();
    env.store
        .insert_segments(
            &meeting.id,
            &[
                seg(Track::Others, "Speaker 1", 0, 5_500, "Hello"),
                seg(Track::Others, "Speaker 2", 6_500, 11_500, "Hi there"),
                seg(Track::Others, "Speaker 3", 12_500, 16_500, "Wait"),
                seg(Track::Others, "Speaker 3", 18_500, 22_500, "Actually"),
                seg(Track::Me, "Me", 23_000, 23_800, "Bye"),
            ],
        )
        .unwrap();

    // Seed Alice and Bob speakers & voiceprints (Alice matches Speaker 1, Bob matches Speaker 2).
    let alice_id = env
        .store
        .with_conn(|conn| {
            let id = "alice-id".to_owned();
            conn.execute(
                "INSERT INTO speakers (id, name, created_at) VALUES (?1, 'Alice', '2026-01-01T00:00:00Z')",
                params![id],
            )
            .map_err(|e| AppError::Storage(e.to_string()))?;
            conn.execute(
                "INSERT INTO speakers (id, name, created_at) VALUES ('bob-id', 'Bob', '2026-01-01T00:00:00Z')",
                [],
            )
            .map_err(|e| AppError::Storage(e.to_string()))?;
            Ok(id)
        })
        .unwrap();
    env.insert_voiceprint(
        &alice_id,
        None,
        &basis(0),
        VOICE_EMBEDDING_MODEL,
        "2026-01-01T00:00:00Z",
    );
    env.insert_voiceprint(
        "bob-id",
        None,
        &basis(1),
        VOICE_EMBEDDING_MODEL,
        "2026-01-01T00:00:00Z",
    );
    // A voiceprint from a different model must never be compared.
    env.insert_voiceprint(
        "bob-id",
        None,
        &basis(2),
        "other-model",
        "2026-01-01T00:00:00Z",
    );

    let mut embedder = ToneEmbedder {
        map: vec![(300.0, basis(0)), (600.0, basis(1)), (900.0, basis(2))],
        calls: 0,
    };

    analyze_meeting_with_embedder(
        &env.store,
        &mut embedder,
        VOICE_EMBEDDING_MODEL,
        &meeting.id,
    )
    .unwrap();
    let first = env.store.meeting(&meeting.id).unwrap().speakers;
    let s1 = first.iter().find(|s| s.label == "Speaker 1").unwrap();
    let s2 = first.iter().find(|s| s.label == "Speaker 2").unwrap();
    let s3 = first.iter().find(|s| s.label == "Speaker 3").unwrap();
    assert_eq!(s1.state, SpeakerMatchState::Auto);
    assert_eq!(s1.speaker_name.as_deref(), Some("Alice"));
    assert_eq!(s2.state, SpeakerMatchState::Auto);
    assert_eq!(s2.speaker_name.as_deref(), Some("Bob"));
    assert_eq!(s3.state, SpeakerMatchState::Unknown);
    assert_eq!(s3.speaker_id, None);

    // No voiceprint was created by the automatic match.
    let alice = env
        .store
        .list_speakers()
        .unwrap()
        .into_iter()
        .find(|s| s.id == alice_id)
        .unwrap();
    assert_eq!(alice.voiceprints, 1);

    // Frontmatter has Alice and Bob.
    let fm = env.frontmatter(&meeting);
    assert!(fm.contains("Speaker 1: Alice"));
    assert!(fm.contains("Speaker 2: Bob"));

    // Running again is idempotent.
    analyze_meeting_with_embedder(
        &env.store,
        &mut embedder,
        VOICE_EMBEDDING_MODEL,
        &meeting.id,
    )
    .unwrap();
    assert_eq!(env.store.meeting(&meeting.id).unwrap().speakers, first);

    // Confirm Speaker 1 as Carol and dismiss Speaker 2: re-running leaves both untouched.
    env.store
        .assign_speaker(
            &meeting.id,
            "Speaker 1",
            &SpeakerTarget::New {
                name: "Carol".into(),
            },
        )
        .unwrap();
    env.store.dismiss_speaker(&meeting.id, "Speaker 2").unwrap();
    analyze_meeting_with_embedder(
        &env.store,
        &mut embedder,
        VOICE_EMBEDDING_MODEL,
        &meeting.id,
    )
    .unwrap();
    let after = env.store.meeting(&meeting.id).unwrap().speakers;
    let s1 = after.iter().find(|s| s.label == "Speaker 1").unwrap();
    let s2 = after.iter().find(|s| s.label == "Speaker 2").unwrap();
    assert_eq!(s1.state, SpeakerMatchState::Confirmed);
    assert_eq!(s1.speaker_name.as_deref(), Some("Carol"));
    assert_eq!(s2.state, SpeakerMatchState::Dismissed);
    assert_eq!(s2.speaker_id, None);
}

#[test]
fn analyze_meeting_undiarized_splits_and_preserves_text_and_times() {
    let env = TestEnv::new();
    let audio = env.create_tagged_audio(
        "import.wav",
        12,
        &[(0.0, 4.0, 300.0), (4.0, 8.0, 700.0), (8.0, 12.0, 300.0)],
    );
    let meeting = env.create_meeting("Imported");
    env.store
        .finish_meeting(&meeting.id, 12, Some(&audio))
        .unwrap();
    let inserted = env
        .store
        .insert_segments(
            &meeting.id,
            &[
                seg(Track::Others, "Others", 200, 3_500, "First line"),
                seg(Track::Others, "Others", 4_200, 7_500, "Second line"),
                seg(Track::Others, "Others", 8_200, 11_500, "Third line"),
            ],
        )
        .unwrap();

    let mut embedder = ToneEmbedder {
        map: vec![(300.0, basis(0)), (700.0, basis(1))],
        calls: 0,
    };
    analyze_meeting_with_embedder(
        &env.store,
        &mut embedder,
        VOICE_EMBEDDING_MODEL,
        &meeting.id,
    )
    .unwrap();
    let segs = env.store.meeting(&meeting.id).unwrap().segments;
    assert_eq!(segs[0].speaker_label, "Speaker 1");
    assert_eq!(segs[1].speaker_label, "Speaker 2");
    assert_eq!(segs[2].speaker_label, "Speaker 1");
    for (before, after) in inserted.iter().zip(segs.iter()) {
        assert_eq!(before.text, after.text);
        assert_eq!(before.start_ms, after.start_ms);
        assert_eq!(before.end_ms, after.end_ms);
    }

    // Undiarized meeting where a person already named a label is left alone.
    let m2 = env.create_meeting("Already named");
    env.store.finish_meeting(&m2.id, 12, Some(&audio)).unwrap();
    env.store
        .insert_segments(
            &m2.id,
            &[
                seg(Track::Others, "Others", 200, 3_500, "A"),
                seg(Track::Others, "Others", 4_200, 7_500, "B"),
            ],
        )
        .unwrap();
    env.store
        .assign_speaker(
            &m2.id,
            "Others",
            &SpeakerTarget::New {
                name: "Dana".into(),
            },
        )
        .unwrap();
    let calls_before = embedder.calls;
    analyze_meeting_with_embedder(&env.store, &mut embedder, VOICE_EMBEDDING_MODEL, &m2.id)
        .unwrap();
    assert_eq!(embedder.calls, calls_before);
    let m2_segs = env.store.meeting(&m2.id).unwrap().segments;
    assert!(m2_segs.iter().all(|s| s.speaker_label == "Others"));
}

// ---------------------------------------------------------------- store methods

#[test]
fn assign_validation_enroll_limit_clear_rename_merge_delete() {
    let env = TestEnv::new();
    let m1 = env.create_meeting("M1");
    let m2 = env.create_meeting("M2");
    env.store
        .insert_segments(
            &m1.id,
            &[
                seg(Track::Me, "Me", 0, 1_000, "me"),
                seg(Track::Others, "Speaker 1", 1_000, 10_000, "one"),
                seg(Track::Others, "Speaker 2", 10_000, 15_000, "two"),
            ],
        )
        .unwrap();
    env.store
        .insert_segments(
            &m2.id,
            &[seg(Track::Others, "Speaker 1", 0, 9_000, "again")],
        )
        .unwrap();

    // Validation errors.
    assert!(matches!(
        env.store.assign_speaker(
            &m1.id,
            "Me",
            &SpeakerTarget::New {
                name: "Nope".into()
            }
        ),
        Err(AppError::InvalidInput(_))
    ));
    assert!(matches!(
        env.store.assign_speaker(
            &m1.id,
            "Speaker 1",
            &SpeakerTarget::New { name: "   ".into() }
        ),
        Err(AppError::InvalidInput(_))
    ));
    assert!(matches!(
        env.store.assign_speaker(
            &m1.id,
            "Speaker 9",
            &SpeakerTarget::New {
                name: "Ghost".into()
            }
        ),
        Err(AppError::NotFound(_))
    ));

    // Seed embeddings: Speaker 1 has >= 8 s (enrolls), Speaker 2 has < 8 s (does not enroll).
    let emb1 = basis(0);
    let emb2 = basis(1);
    env.seed_meeting_speaker(&m1.id, "Speaker 1", Some(&emb1), VOICE_MIN_ENROLL_MS);
    env.seed_meeting_speaker(&m1.id, "Speaker 2", Some(&emb2), VOICE_MIN_ENROLL_MS - 1);

    // Trim new name + enrolls voiceprint.
    env.store
        .assign_speaker(
            &m1.id,
            "Speaker 1",
            &SpeakerTarget::New {
                name: "  Alice  ".into(),
            },
        )
        .unwrap();
    let speakers = env.store.list_speakers().unwrap();
    assert_eq!(speakers.len(), 1);
    assert_eq!(speakers[0].name, "Alice");
    assert_eq!(speakers[0].voiceprints, 1);
    assert_eq!(speakers[0].meetings, 1);
    let alice_id = speakers[0].id.clone();
    assert!(env.frontmatter(&m1).contains("Speaker 1: Alice"));

    // Speaker 2 has too little speech: names the speaker without storing a voiceprint.
    env.store
        .assign_speaker(
            &m1.id,
            "Speaker 2",
            &SpeakerTarget::Existing {
                speaker_id: alice_id.clone(),
            },
        )
        .unwrap();
    let alice = env
        .store
        .list_speakers()
        .unwrap()
        .into_iter()
        .find(|s| s.id == alice_id)
        .unwrap();
    assert_eq!(alice.voiceprints, 1);
    // Still 1 distinct meeting.
    assert_eq!(alice.meetings, 1);

    // Re-assigning Speaker 1 replaces the voiceprint Alice got from that label.
    env.store
        .assign_speaker(
            &m1.id,
            "Speaker 1",
            &SpeakerTarget::New { name: "Bob".into() },
        )
        .unwrap();
    let list = env.store.list_speakers().unwrap();
    let alice = list.iter().find(|s| s.name == "Alice").unwrap();
    let bob = list.iter().find(|s| s.name == "Bob").unwrap();
    assert_eq!(alice.voiceprints, 0);
    assert_eq!(bob.voiceprints, 1);
    let bob_id = bob.id.clone();
    assert!(env.frontmatter(&m1).contains("Speaker 1: Bob"));

    // Rename Bob -> Robert; missing note file on another meeting does not undo DB change.
    env.store
        .assign_speaker(
            &m2.id,
            "Speaker 1",
            &SpeakerTarget::Existing {
                speaker_id: bob_id.clone(),
            },
        )
        .unwrap();
    assert!(matches!(
        env.store.rename_speaker(&bob_id, "  "),
        Err(AppError::InvalidInput(_))
    ));
    env.store.rename_speaker(&bob_id, "  Robert  ").unwrap();
    assert!(env.frontmatter(&m1).contains("Speaker 1: Robert"));
    assert!(env.frontmatter(&m2).contains("Speaker 1: Robert"));

    // Test missing vault file: rename succeeds in DB, syncs m1, returns NotFound for m2.
    let m2_backup = fs::read_to_string(&m2.vault_path).unwrap();
    fs::remove_file(&m2.vault_path).unwrap();
    let rename_err = env.store.rename_speaker(&bob_id, "Rob");
    assert!(matches!(rename_err, Err(AppError::NotFound(_))));
    assert!(env.frontmatter(&m1).contains("Speaker 1: Rob"));
    assert_eq!(
        env.store
            .list_speakers()
            .unwrap()
            .iter()
            .find(|s| s.id == bob_id)
            .unwrap()
            .name,
        "Rob"
    );
    fs::write(&m2.vault_path, m2_backup).unwrap();

    // 10-per-person voiceprint limit drops oldest.
    for i in 0..12 {
        env.insert_voiceprint(
            &bob_id,
            None,
            &basis(i + 10),
            VOICE_EMBEDDING_MODEL,
            &format!("2026-01-01T00:00:{i:02}Z"),
        );
    }
    let rob = env
        .store
        .list_speakers()
        .unwrap()
        .into_iter()
        .find(|s| s.id == bob_id)
        .unwrap();
    assert!(rob.voiceprints >= 10);
    // Assigning one more via a real meeting enforces the 10 limit and keeps the newest.
    let m3 = env.create_meeting("M3");
    env.store
        .insert_segments(&m3.id, &[seg(Track::Others, "Speaker 1", 0, 10_000, "x")])
        .unwrap();
    env.seed_meeting_speaker(&m3.id, "Speaker 1", Some(&basis(30)), VOICE_MIN_ENROLL_MS);
    env.store
        .assign_speaker(
            &m3.id,
            "Speaker 1",
            &SpeakerTarget::Existing {
                speaker_id: bob_id.clone(),
            },
        )
        .unwrap();
    let rob = env
        .store
        .list_speakers()
        .unwrap()
        .into_iter()
        .find(|s| s.id == bob_id)
        .unwrap();
    assert_eq!(rob.voiceprints, 10);

    // Self-merge is InvalidInput.
    assert!(matches!(
        env.store.merge_speakers(&bob_id, &bob_id),
        Err(AppError::InvalidInput(_))
    ));

    // Merge Rob into Alice: moves voiceprints & meetings, deletes Rob, updates frontmatter.
    env.store.merge_speakers(&bob_id, &alice_id).unwrap();
    let list = env.store.list_speakers().unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].id, alice_id);
    assert_eq!(list[0].voiceprints, 10);
    assert_eq!(list[0].meetings, 3);
    assert!(env.frontmatter(&m1).contains("Speaker 1: Alice"));
    assert!(env.frontmatter(&m3).contains("Speaker 1: Alice"));

    // Clear removes the voiceprint contributed by m3 Speaker 1 and resets row to Unknown.
    env.store.clear_speaker(&m3.id, "Speaker 1").unwrap();
    let m3_s1 = env
        .store
        .meeting(&m3.id)
        .unwrap()
        .speakers
        .into_iter()
        .find(|s| s.label == "Speaker 1")
        .unwrap();
    assert_eq!(m3_s1.state, SpeakerMatchState::Unknown);
    assert_eq!(m3_s1.speaker_id, None);
    assert!(!env.frontmatter(&m3).contains("speakers:"));

    // Delete voiceprints keeps the name on past meetings but clears stored embeddings.
    env.store.delete_voiceprints(&alice_id).unwrap();
    let alice = env
        .store
        .list_speakers()
        .unwrap()
        .into_iter()
        .find(|s| s.id == alice_id)
        .unwrap();
    assert_eq!(alice.voiceprints, 0);
    assert!(env.frontmatter(&m1).contains("Speaker 1: Alice"));
    let emb_left: Option<Vec<u8>> = env
        .store
        .with_conn(|conn| {
            Ok(conn
                .query_row(
                    "SELECT embedding FROM meeting_speakers WHERE meeting_id = ?1 AND label = 'Speaker 1'",
                    params![m1.id],
                    |row| row.get(0),
                )
                .unwrap())
        })
        .unwrap();
    assert!(emb_left.is_none());

    // Delete speaker leaves rows as unknown with no speaker_id and clears frontmatter.
    env.store.delete_speaker(&alice_id).unwrap();
    assert!(env.store.list_speakers().unwrap().is_empty());
    let m1_s1 = env
        .store
        .meeting(&m1.id)
        .unwrap()
        .speakers
        .into_iter()
        .find(|s| s.label == "Speaker 1")
        .unwrap();
    assert_eq!(m1_s1.state, SpeakerMatchState::Unknown);
    assert_eq!(m1_s1.speaker_id, None);
    assert!(!env.frontmatter(&m1).contains("speakers:"));
}

// ---------------------------------------------------------------- windowing & tiling

#[test]
fn tiling_window_planning_and_mask() {
    assert!(plan_windows(0).is_err());
    assert_eq!(plan_windows(16_000).unwrap(), vec![Window::Tiled]);
    assert_eq!(
        plan_windows(WINDOW_SAMPLES).unwrap(),
        vec![Window::Slice { start: 0 }]
    );
    assert_eq!(
        plan_windows(WINDOW_SAMPLES + 80_000).unwrap(),
        vec![Window::Slice { start: 0 }, Window::Slice { start: 80_000 }]
    );
    assert_eq!(
        plan_windows(WINDOW_SAMPLES * 2).unwrap(),
        vec![
            Window::Slice { start: 0 },
            Window::Slice {
                start: WINDOW_SAMPLES
            }
        ]
    );

    let short = [0.25_f32, -0.5, 0.75];
    let row_stride = WINDOW_SAMPLES + 8;
    let mut dst = vec![99.0_f32; 3 * row_stride];
    fill_window_into(&short, Window::Tiled, &mut dst, row_stride, 1).unwrap();
    for i in 0..WINDOW_SAMPLES {
        assert_eq!(dst[i], short[i % short.len()]);
    }
    // Rows 1 and 2 stay zero.
    assert!(dst[row_stride..].iter().all(|&v| v == 0.0));

    let mut mask = vec![99.0_f32; 3 * (MASK_FRAMES + 4)];
    fill_mask_row0(&mut mask, 1).unwrap();
    assert!(mask[..MASK_FRAMES].iter().all(|&v| v == 1.0));
    assert!(mask[MASK_FRAMES..].iter().all(|&v| v == 0.0));
}

#[test]
fn f16_and_strided_row0_decoding() {
    assert_eq!(f16_to_f32(0x0000), 0.0);
    assert_eq!(f16_to_f32(0x3c00), 1.0);
    assert_eq!(f16_to_f32(0xbc00), -1.0);
    assert_eq!(f16_to_f32(0x3800), 0.5);
    assert!(f16_to_f32(0x0001) > 0.0 && f16_to_f32(0x0001) < 1e-6);
    assert!(f16_to_f32(0x7c00).is_infinite());
    assert!(f16_to_f32(0x7e00).is_nan());

    // Float32 with column stride 2.
    let mut bytes = Vec::new();
    for v in [1.0_f32, 999.0, 2.0, 999.0, 3.0, 999.0] {
        bytes.extend_from_slice(&v.to_ne_bytes());
    }
    let decoded = decode_row0(&bytes, ScalarType::Float32, 2, 3).unwrap();
    assert_eq!(decoded, vec![1.0, 2.0, 3.0]);

    // Float16 with column stride 1.
    let mut hbytes = Vec::new();
    for bits in [0x3c00_u16, 0x3800, 0xbc00] {
        hbytes.extend_from_slice(&bits.to_ne_bytes());
    }
    assert_eq!(
        decode_row0(&hbytes, ScalarType::Float16, 1, 3).unwrap(),
        vec![1.0, 0.5, -1.0]
    );

    // Float64 with column stride 1.
    let mut dbytes = Vec::new();
    for v in [1.5_f64, -2.5] {
        dbytes.extend_from_slice(&v.to_ne_bytes());
    }
    assert_eq!(
        decode_row0(&dbytes, ScalarType::Float64, 1, 2).unwrap(),
        vec![1.5, -2.5]
    );

    // Rejects NaN and zero vector in normalize.
    assert!(normalize(&mut [0.0; 4]).is_err());
    assert!(normalize(&mut [f32::NAN, 1.0]).is_err());
}

// ---------------------------------------------------------------- real Core ML e2e test

#[test]
#[ignore]
fn real_coreml_model_separates_same_and_different_voices() {
    use crate::audio::reader::{Channel, RecordingReader};

    let model_dir =
        std::env::var("NOTETAKER_TEST_VOICE_MODEL").expect("set NOTETAKER_TEST_VOICE_MODEL");
    let voices_dir = std::env::var("NOTETAKER_TEST_VOICES").expect("set NOTETAKER_TEST_VOICES");

    let mut files: Vec<PathBuf> = fs::read_dir(&voices_dir)
        .unwrap()
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().and_then(|s| s.to_str()) == Some("wav"))
        .collect();
    files.sort();
    assert!(!files.is_empty(), "no .wav files found in {voices_dir}");

    let mut handler = helper_handler();
    let request = serde_json::to_vec(&VoiceRequest {
        model_path: model_dir,
    })
    .unwrap();

    let mut embeddings: Vec<(String, Vec<f32>)> = Vec::new();
    for file in &files {
        let mut reader = RecordingReader::open(file).unwrap();
        let dur = reader.duration_ms().min(60_000);
        let samples = reader.read(0, dur, Channel::Mix).unwrap();
        let bytes = handler(&request, &samples).unwrap();
        assert_eq!(bytes.len(), EMBEDDING_DIM * 4);
        let vec = decode_embedding(&bytes).unwrap();
        let norm: f32 = vec.iter().map(|v| v * v).sum::<f32>().sqrt();
        assert!((norm - 1.0).abs() < 1e-4, "embedding norm was {norm}");
        let stem = file.file_stem().unwrap().to_str().unwrap().to_owned();
        embeddings.push((stem, vec));
    }

    let mut same_min = f32::INFINITY;
    let mut diff_max = f32::NEG_INFINITY;
    for i in 0..embeddings.len() {
        for j in (i + 1)..embeddings.len() {
            let (ref na, ref ea) = embeddings[i];
            let (ref nb, ref eb) = embeddings[j];
            let score = cosine(ea, eb);
            if na.split('-').next() == nb.split('-').next() {
                same_min = same_min.min(score);
            } else {
                diff_max = diff_max.max(score);
            }
        }
    }
    assert!(
        same_min > diff_max,
        "expected same voice min ({same_min:.3}) > different voice max ({diff_max:.3})"
    );
}
