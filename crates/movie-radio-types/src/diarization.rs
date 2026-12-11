use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::path::Path;

/// Sub-frame gaps inside one speaker's turns are an artifact of frame-level
/// resegmentation, not a change of speaker; merge runs separated by less.
pub const SPEAKER_RUN_MERGE_GAP_MS: u64 = 250;

pub const META_SPEAKER: &str = "speaker";
pub const META_SPEAKER_PURITY: &str = "speaker_purity";
pub const META_SPEAKER_TURN_COUNT: &str = "speaker_turn_count";
pub const META_SPEAKER_TURNS: &str = "speaker_turns";

/// One diarized speaker turn on the analysis timeline.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpeakerTurn {
    pub start_ms: u64,
    pub end_ms: u64,
    pub speaker: String,
}

/// Dominant speaker of an interval and how much of that interval it covers.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SpeakerAttribution {
    pub speaker: String,
    /// Fraction of the interval attributed to `speaker`, in `0.0..=1.0`.
    pub purity: f32,
    /// Number of diarized turns overlapping the interval.
    pub turn_count: u32,
}

impl SpeakerAttribution {
    /// Record the attribution (and the overlapping turns) on a
    /// `VoiceReference` metadata map, where `voice list` reads it back.
    pub fn insert_metadata(
        &self,
        metadata: &mut HashMap<String, serde_json::Value>,
        turns: &[SpeakerTurn],
    ) {
        metadata.insert(
            META_SPEAKER.to_string(),
            serde_json::Value::String(self.speaker.clone()),
        );
        metadata.insert(
            META_SPEAKER_PURITY.to_string(),
            serde_json::json!(self.purity),
        );
        metadata.insert(
            META_SPEAKER_TURN_COUNT.to_string(),
            serde_json::json!(self.turn_count),
        );
        metadata.insert(META_SPEAKER_TURNS.to_string(), serde_json::json!(turns));
    }

    pub fn from_metadata(metadata: &HashMap<String, serde_json::Value>) -> Option<Self> {
        let speaker = metadata.get(META_SPEAKER)?.as_str()?.to_string();
        let purity = metadata
            .get(META_SPEAKER_PURITY)
            .and_then(serde_json::Value::as_f64)
            .unwrap_or(0.0) as f32;
        let turn_count = u32::try_from(
            metadata
                .get(META_SPEAKER_TURN_COUNT)
                .and_then(serde_json::Value::as_u64)
                .unwrap_or(0),
        )
        .unwrap_or(u32::MAX);
        Some(Self {
            speaker,
            purity,
            turn_count,
        })
    }
}

/// Speaker turns for one film, as emitted by `scripts/research/diarize_cues.py`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(from = "DiarizationInput")]
pub struct DiarizationTrack {
    #[serde(default)]
    pub source: String,
    #[serde(default)]
    pub model: String,
    pub turns: Vec<SpeakerTurn>,
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum DiarizationInput {
    Track {
        #[serde(default)]
        source: String,
        #[serde(default)]
        model: String,
        turns: Vec<SpeakerTurn>,
    },
    Turns(Vec<SpeakerTurn>),
}

impl From<DiarizationInput> for DiarizationTrack {
    fn from(input: DiarizationInput) -> Self {
        match input {
            DiarizationInput::Track {
                source,
                model,
                turns,
            } => Self {
                source,
                model,
                turns,
            },
            DiarizationInput::Turns(turns) => Self {
                source: String::new(),
                model: String::new(),
                turns,
            },
        }
    }
}

impl DiarizationTrack {
    pub fn new(turns: Vec<SpeakerTurn>) -> Result<Self> {
        Self {
            turns,
            ..Self::default()
        }
        .normalized()
    }

    fn normalized(mut self) -> Result<Self> {
        for turn in &mut self.turns {
            turn.speaker = turn.speaker.trim().to_string();
            if turn.speaker.is_empty() {
                bail!("speaker turn at {}ms must name a speaker", turn.start_ms);
            }
            if turn.end_ms <= turn.start_ms {
                bail!(
                    "speaker turn '{}' must end after it starts ({}ms..{}ms)",
                    turn.speaker,
                    turn.start_ms,
                    turn.end_ms
                );
            }
        }
        self.turns.sort_by(|a, b| {
            a.start_ms
                .cmp(&b.start_ms)
                .then(a.end_ms.cmp(&b.end_ms))
                .then(a.speaker.cmp(&b.speaker))
        });
        self.turns.dedup();
        Ok(self)
    }

    /// Load a diarization track from JSON. Accepts either the sidecar's
    /// `{"turns": [...]}` document or a bare array of turns.
    pub fn load(path: &Path) -> Result<Self> {
        let content = std::fs::read_to_string(path).with_context(|| {
            format!(
                "cannot read diarization track {} — create it with `python3 scripts/research/diarize_cues.py <media> <out.json>`",
                path.display()
            )
        })?;
        let track: Self = serde_json::from_str(&content).with_context(|| {
            format!(
                "failed to parse diarization track {} (expected {{\"turns\": [...]}} or a bare array of {{start_ms, end_ms, speaker}} turns)",
                path.display()
            )
        })?;
        track.normalized()
    }

    pub fn is_empty(&self) -> bool {
        self.turns.is_empty()
    }

    /// Sorted, unique speaker labels in the track.
    pub fn speakers(&self) -> Vec<String> {
        let mut names: Vec<String> = self.turns.iter().map(|t| t.speaker.clone()).collect();
        names.sort();
        names.dedup();
        names
    }

    /// Turns overlapping `[start_ms, end_ms)`, in timeline order.
    pub fn overlapping_turns(&self, start_ms: u64, end_ms: u64) -> Vec<SpeakerTurn> {
        self.turns
            .iter()
            .filter(|t| overlap_ms(t.start_ms, t.end_ms, start_ms, end_ms) > 0)
            .cloned()
            .collect()
    }

    /// Turns that touch `[start_ms - window_ms, end_ms + window_ms]` (bounds
    /// inclusive), sorted by start, end, then speaker so the result is
    /// deterministic even for a hand-built, unsorted track.
    pub fn turns_within(&self, start_ms: u64, end_ms: u64, window_ms: u64) -> Vec<SpeakerTurn> {
        let low = start_ms.saturating_sub(window_ms);
        let high = end_ms.saturating_add(window_ms);
        let mut turns: Vec<SpeakerTurn> = self
            .turns
            .iter()
            .filter(|t| t.end_ms >= low && t.start_ms <= high)
            .cloned()
            .collect();
        turns.sort_by(|a, b| {
            a.start_ms
                .cmp(&b.start_ms)
                .then(a.end_ms.cmp(&b.end_ms))
                .then(a.speaker.cmp(&b.speaker))
        });
        turns
    }

    /// Contiguous runs of one speaker clipped to `[start_ms, end_ms)`.
    pub fn speaker_runs(&self, speaker: &str, start_ms: u64, end_ms: u64) -> Vec<(u64, u64)> {
        let mut runs: Vec<(u64, u64)> = Vec::new();
        for turn in self.turns.iter().filter(|t| t.speaker == speaker) {
            let start = turn.start_ms.max(start_ms);
            let end = turn.end_ms.min(end_ms);
            if end <= start {
                continue;
            }
            match runs.last_mut() {
                Some((_, prev_end))
                    if start <= prev_end.saturating_add(SPEAKER_RUN_MERGE_GAP_MS) =>
                {
                    *prev_end = (*prev_end).max(end);
                }
                _ => runs.push((start, end)),
            }
        }
        runs
    }

    /// Dominant speaker and purity over `[start_ms, end_ms)`; `None` when no
    /// turn overlaps at all.
    pub fn attribution(&self, start_ms: u64, end_ms: u64) -> Option<SpeakerAttribution> {
        if end_ms <= start_ms {
            return None;
        }
        let mut overlap_by_speaker: BTreeMap<&str, u64> = BTreeMap::new();
        let mut turn_count: u32 = 0;
        for turn in &self.turns {
            let overlap = overlap_ms(turn.start_ms, turn.end_ms, start_ms, end_ms);
            if overlap == 0 {
                continue;
            }
            turn_count = turn_count.saturating_add(1);
            *overlap_by_speaker.entry(turn.speaker.as_str()).or_default() += overlap;
        }
        // Ties resolve to the lexicographically smallest label.
        let (speaker, best_overlap) = overlap_by_speaker
            .into_iter()
            .max_by(|a, b| a.1.cmp(&b.1).then_with(|| b.0.cmp(a.0)))?;
        let purity = (best_overlap as f32 / (end_ms - start_ms) as f32).min(1.0);
        Some(SpeakerAttribution {
            speaker: speaker.to_string(),
            purity: (purity * 10_000.0).round() / 10_000.0,
            turn_count,
        })
    }
}

fn overlap_ms(a_start: u64, a_end: u64, b_start: u64, b_end: u64) -> u64 {
    a_end.min(b_end).saturating_sub(a_start.max(b_start))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn turn(start_ms: u64, end_ms: u64, speaker: &str) -> SpeakerTurn {
        SpeakerTurn {
            start_ms,
            end_ms,
            speaker: speaker.to_string(),
        }
    }

    #[test]
    fn object_and_bare_array_forms_parse() -> Result<()> {
        let object = r#"{"source":"movie.wav","model":"m","turns":[{"start_ms":0,"end_ms":10,"speaker":"A"}]}"#;
        let track: DiarizationTrack = serde_json::from_str(object)?;
        assert_eq!(track.turns.len(), 1);
        assert_eq!(track.source, "movie.wav");

        let bare = r#"[{"start_ms":0,"end_ms":10,"speaker":"A"}]"#;
        let track: DiarizationTrack = serde_json::from_str(bare)?;
        assert_eq!(track.turns.len(), 1);
        assert!(track.source.is_empty());
        Ok(())
    }

    #[test]
    fn turns_are_sorted_and_trimmed() -> Result<()> {
        let track = DiarizationTrack::new(vec![turn(5_000, 6_000, " B "), turn(0, 1_000, "A")])?;
        assert_eq!(track.turns[0].speaker, "A");
        assert_eq!(track.turns[1].speaker, "B");
        Ok(())
    }

    #[test]
    fn invalid_turns_are_rejected() {
        assert!(DiarizationTrack::new(vec![turn(10, 10, "A")]).is_err());
        assert!(DiarizationTrack::new(vec![turn(0, 10, "  ")]).is_err());
    }

    #[test]
    fn attribution_reports_dominant_speaker_purity_and_turns() -> Result<()> {
        let track = DiarizationTrack::new(vec![turn(0, 8_000, "A"), turn(8_000, 10_000, "B")])?;
        let attribution = track.attribution(0, 10_000).expect("attribution");
        assert_eq!(attribution.speaker, "A");
        assert_eq!(attribution.purity, 0.8);
        assert_eq!(attribution.turn_count, 2);
        Ok(())
    }

    #[test]
    fn speaker_runs_merge_sub_frame_gaps() -> Result<()> {
        let track = DiarizationTrack::new(vec![
            turn(0, 4_000, "A"),
            turn(4_200, 7_000, "A"),
            turn(7_000, 9_000, "B"),
        ])?;
        assert_eq!(track.speaker_runs("A", 0, 10_000), vec![(0, 7_000)]);
        assert_eq!(track.speaker_runs("B", 0, 10_000), vec![(7_000, 9_000)]);
        Ok(())
    }

    #[test]
    fn attribution_round_trips_through_metadata() -> Result<()> {
        let track = DiarizationTrack::new(vec![turn(0, 1_000, "A")])?;
        let attribution = track.attribution(0, 1_000).expect("attribution");
        let mut metadata = HashMap::new();
        attribution.insert_metadata(&mut metadata, &track.turns);
        let parsed = SpeakerAttribution::from_metadata(&metadata).expect("metadata attribution");
        assert_eq!(parsed, attribution);
        Ok(())
    }

    #[test]
    fn turns_within_includes_exact_window_bounds_and_sorts() {
        let track = DiarizationTrack {
            turns: vec![
                turn(20_000, 21_000, "B"),
                turn(0, 5_000, "A"),
                turn(0, 4_999, "A"),
                turn(26_000, 27_000, "C"),
                turn(26_001, 27_000, "D"),
                turn(30_000, 31_000, "E"),
            ],
            ..DiarizationTrack::default()
        };
        // Window is [10_000, 26_000]: ends at 10_000 and starts at 26_000 count.
        let near = track.turns_within(15_000, 21_000, 5_000);
        let labels: Vec<&str> = near.iter().map(|t| t.speaker.as_str()).collect();
        assert_eq!(labels, vec!["B", "C"]);
        let wide = track.turns_within(5_000, 21_000, 5_000);
        let labels: Vec<&str> = wide.iter().map(|t| t.speaker.as_str()).collect();
        assert_eq!(labels, vec!["A", "A", "B", "C"]);
        assert!(wide[0].end_ms < wide[1].end_ms);
    }
}
