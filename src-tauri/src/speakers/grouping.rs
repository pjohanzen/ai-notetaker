//! Decides which clips were spoken by the same voice.
//!
//! One short clip says little about a voice, but an average of several says a lot. Measured
//! with 8 synthetic voices: of two clips from the *same* voice, 55% scored under 0.55 at 1 s
//! and 7% at 2 s, while different voices reached 0.65. So clips are never judged in pairs.
//! Groups are compared by their averages, and a clip by the average of a group.

use super::{average_and_normalize, cosine};

/// Shorter clips can join a group but never start one.
const SEED_MS: i64 = 2_000;
/// Less speech than this is not enough to call someone a separate speaker.
const MIN_VOICE_MS: i64 = 4_000;
/// A clip joins the closest voice from here, if no other voice is nearly as close.
const JOIN_SCORE: f32 = 0.45;
const JOIN_LEAD: f32 = 0.10;
/// Below this, a clip under a diarized label counts as somebody else.
const SAME_LABEL_SCORE: f32 = 0.55;
/// How much of a label may sound like somebody else before the label is not trusted.
const MAX_OTHER_SHARE: f64 = 0.20;
/// Grouping compares every pair, so only the longest clips take part.
pub(crate) const MAX_SEEDS: usize = 120;

#[derive(Debug, Clone)]
pub(crate) struct Clip {
    /// Unit length.
    pub embedding: Vec<f32>,
    pub ms: i64,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Voice {
    pub embedding: Vec<f32>,
    pub ms: i64,
}

impl Voice {
    fn of<'a>(clips: impl Iterator<Item = &'a Clip>) -> Option<Self> {
        let weighted: Vec<(Vec<f32>, f64)> = clips
            .map(|clip| (clip.embedding.clone(), clip.ms as f64))
            .collect();
        Some(Self {
            embedding: average_and_normalize(&weighted).ok()?,
            ms: weighted.iter().map(|(_, ms)| *ms as i64).sum(),
        })
    }
}

/// The voice behind one diarized label. `None` when more than one person seems to share it.
#[cfg(test)]
pub(crate) fn single_voice(clips: &[Clip]) -> Option<Voice> {
    single_voice_with_threshold(
        clips,
        crate::contracts::VoiceStrictness::Balanced
            .thresholds()
            .same_voice,
    )
}

/// The voice behind one diarized label, using the given grouping threshold.
/// `None` when more than one person seems to share it.
pub(crate) fn single_voice_with_threshold(clips: &[Clip], same_voice: f32) -> Option<Voice> {
    let mut seeds = longest_seeds(clips.iter().enumerate());
    if seeds.is_empty() {
        seeds = (0..clips.len().min(MAX_SEEDS)).collect();
    }
    let main = group(clips, &seeds, same_voice)
        .into_iter()
        .max_by_key(|members| total_ms(clips, members))?;
    let average = Voice::of(main.iter().map(|&index| &clips[index]))?;

    let same: Vec<&Clip> = clips
        .iter()
        .enumerate()
        .filter(|(index, clip)| {
            main.contains(index) || cosine(&clip.embedding, &average.embedding) >= SAME_LABEL_SCORE
        })
        .map(|(_, clip)| clip)
        .collect();
    let voice = Voice::of(same.into_iter())?;
    let total: i64 = clips.iter().map(|clip| clip.ms).sum();
    ((total - voice.ms) as f64 <= total as f64 * MAX_OTHER_SHARE).then_some(voice)
}

/// Splits clips in time order by who is speaking. Returns the voices by first appearance, and
/// for each clip the index of its voice. `None` in, or a clip that fits nobody, is `None` out.
#[cfg(test)]
pub(crate) fn split_voices(clips: &[Option<Clip>]) -> (Vec<Voice>, Vec<Option<usize>>) {
    split_voices_with_threshold(
        clips,
        crate::contracts::VoiceStrictness::Balanced
            .thresholds()
            .same_voice,
    )
}

/// Splits clips in time order by who is speaking, using the given grouping threshold.
pub(crate) fn split_voices_with_threshold(
    clips: &[Option<Clip>],
    same_voice: f32,
) -> (Vec<Voice>, Vec<Option<usize>>) {
    let known: Vec<(usize, &Clip)> = clips
        .iter()
        .enumerate()
        .filter_map(|(index, clip)| Some((index, clip.as_ref()?)))
        .collect();
    let owned: Vec<Clip> = known.iter().map(|(_, clip)| (*clip).clone()).collect();

    let seeds = longest_seeds(owned.iter().enumerate());
    let mut groups: Vec<(Vec<usize>, Voice)> = group(&owned, &seeds, same_voice)
        .into_iter()
        .filter(|members| total_ms(&owned, members) >= MIN_VOICE_MS)
        .filter_map(|members| {
            let voice = Voice::of(members.iter().map(|&index| &owned[index]))?;
            Some((members, voice))
        })
        .collect();

    let mut joined = Vec::new();
    for (index, clip) in owned.iter().enumerate() {
        if groups.iter().any(|(members, _)| members.contains(&index)) {
            continue;
        }
        let mut scores: Vec<(f32, usize)> = groups
            .iter()
            .enumerate()
            .map(|(group, (_, voice))| (cosine(&clip.embedding, &voice.embedding), group))
            .collect();
        scores.sort_by(|a, b| b.0.total_cmp(&a.0));
        if let Some(&(best, group)) = scores.first()
            && best >= JOIN_SCORE
            && scores
                .get(1)
                .is_none_or(|(next, _)| best - next >= JOIN_LEAD)
        {
            joined.push((group, index));
        }
    }
    for (group, index) in joined {
        groups[group].0.push(index);
    }
    groups.sort_by_key(|(members, _)| members.iter().copied().min());

    let mut assigned = vec![None; clips.len()];
    let mut voices = Vec::with_capacity(groups.len());
    for (members, seeded) in groups {
        for &member in &members {
            assigned[known[member].0] = Some(voices.len());
        }
        voices.push(Voice::of(members.iter().map(|&index| &owned[index])).unwrap_or(seeded));
    }
    (voices, assigned)
}

fn longest_seeds<'a>(clips: impl Iterator<Item = (usize, &'a Clip)>) -> Vec<usize> {
    let mut seeds: Vec<(usize, i64)> = clips
        .filter(|(_, clip)| clip.ms >= SEED_MS)
        .map(|(index, clip)| (index, clip.ms))
        .collect();
    seeds.sort_by_key(|&(index, ms)| (std::cmp::Reverse(ms), index));
    seeds.truncate(MAX_SEEDS);
    let mut indices: Vec<usize> = seeds.into_iter().map(|(index, _)| index).collect();
    indices.sort_unstable();
    indices
}

fn total_ms(clips: &[Clip], members: &[usize]) -> i64 {
    members.iter().map(|&index| clips[index].ms).sum()
}

/// Joins the two closest groups, by their averages, until none are close enough.
fn group(clips: &[Clip], seeds: &[usize], same_voice: f32) -> Vec<Vec<usize>> {
    let mut groups: Vec<Vec<usize>> = seeds.iter().map(|&index| vec![index]).collect();
    let mut sums: Vec<Vec<f32>> = seeds
        .iter()
        .map(|&index| {
            let clip = &clips[index];
            clip.embedding.iter().map(|v| v * clip.ms as f32).collect()
        })
        .collect();
    let mut scores: Vec<Vec<f32>> = sums
        .iter()
        .map(|a| sums.iter().map(|b| cosine(a, b)).collect())
        .collect();

    loop {
        let mut closest = (same_voice, None);
        for (a, row) in scores.iter().enumerate() {
            for (b, &score) in row.iter().enumerate().skip(a + 1) {
                if score >= closest.0 {
                    closest = (score, Some((a, b)));
                }
            }
        }
        let Some((a, b)) = closest.1 else {
            return groups;
        };

        // `b` is after `a`, so removing it leaves `a` where it was.
        let (members, sum) = (groups.remove(b), sums.remove(b));
        scores.remove(b);
        for row in &mut scores {
            row.remove(b);
        }
        groups[a].extend(members);
        for (value, added) in sums[a].iter_mut().zip(sum) {
            *value += added;
        }
        for other in 0..groups.len() {
            let score = cosine(&sums[a], &sums[other]);
            scores[a][other] = score;
            scores[other][a] = score;
        }
    }
}
