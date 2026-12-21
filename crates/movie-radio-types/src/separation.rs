use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::path::Path;

/// Default frame length (ms) of a Demucs vocal-activity track.
pub const DEFAULT_FRAME_MS: u32 = 20;

/// Veto policy for the opt-in Demucs vocal-separation track.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SeparationPolicy {
    /// Veto every vocal-activity span in the track.
    #[default]
    Binary,
    /// Dev-calibrated retention-preserving policy: veto a span only when its
    /// peak frame level is at least `CALIBRATED_MIN_PEAK_DB` and it lies
    /// within `CALIBRATED_MAX_CUE_GAP_MS` of a raw dialogue cue.
    Calibrated,
}

impl SeparationPolicy {
    pub const CALIBRATED_MIN_PEAK_DB: f32 = -18.0;
    pub const CALIBRATED_MAX_CUE_GAP_MS: u64 = 10_000;

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Binary => "binary",
            Self::Calibrated => "calibrated",
        }
    }

    pub fn parse(value: &str) -> Result<Self> {
        let trimmed = value.trim();
        match trimmed.to_ascii_lowercase().as_str() {
            "binary" => Ok(Self::Binary),
            "calibrated" => Ok(Self::Calibrated),
            _ => bail!("unknown separation policy '{trimmed}'; available: binary, calibrated"),
        }
    }
}

/// Vocal-activity track from the opt-in speech-separation sidecar
/// (`scripts/research/demucs_vocals.py`).
///
/// `speech_spans_ms` drives the veto; `frames_db`/`frame_ms` are kept so the
/// calibrated policy can filter spans by peak vocal level.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SeparationTrack {
    #[serde(default)]
    pub source: String,
    #[serde(default)]
    pub model: String,
    #[serde(default)]
    pub threshold_db: f32,
    #[serde(default = "default_frame_ms")]
    pub frame_ms: u32,
    #[serde(default)]
    pub frames_db: Vec<f32>,
    /// Half-open `[start_ms, end_ms)` spans where the vocals stem is at or
    /// above `threshold_db`.
    #[serde(default)]
    pub speech_spans_ms: Vec<(u64, u64)>,
}

fn default_frame_ms() -> u32 {
    DEFAULT_FRAME_MS
}

impl Default for SeparationTrack {
    fn default() -> Self {
        Self {
            source: String::new(),
            model: String::new(),
            threshold_db: 0.0,
            frame_ms: DEFAULT_FRAME_MS,
            frames_db: Vec::new(),
            speech_spans_ms: Vec::new(),
        }
    }
}

impl SeparationTrack {
    pub fn new(spans: Vec<(u64, u64)>) -> Self {
        Self {
            speech_spans_ms: spans,
            ..Self::default()
        }
        .normalized()
    }

    /// Drops empty spans, sorts, and merges overlapping or touching ones so
    /// range queries can binary search.
    fn normalized(mut self) -> Self {
        self.speech_spans_ms = merge_spans(std::mem::take(&mut self.speech_spans_ms));
        self
    }

    /// Load the sidecar's JSON document.
    pub fn load(path: &Path) -> Result<Self> {
        let content = std::fs::read_to_string(path).with_context(|| {
            format!(
                "cannot read separation track {} — create it with `python3 scripts/research/demucs_vocals.py <media> <out.json>`",
                path.display()
            )
        })?;
        let track: Self = serde_json::from_str(&content).with_context(|| {
            format!(
                "failed to parse separation track {} (expected {{\"speech_spans_ms\": [[start_ms, end_ms], ...]}})",
                path.display()
            )
        })?;
        Ok(track.normalized())
    }

    pub fn is_empty(&self) -> bool {
        self.speech_spans_ms.is_empty()
    }

    /// Sorted, merged speech spans.
    pub fn spans(&self) -> &[(u64, u64)] {
        &self.speech_spans_ms
    }

    /// Speech spans overlapping `[start_ms, end_ms)`.
    pub fn spans_in(&self, start_ms: u64, end_ms: u64) -> &[(u64, u64)] {
        let spans = &self.speech_spans_ms;
        let first = spans.partition_point(|&(_, e)| e <= start_ms);
        let last = spans.partition_point(|&(s, _)| s < end_ms);
        if first < last {
            &spans[first..last]
        } else {
            &[]
        }
    }

    /// Whether vocals above the threshold overlap `[start_ms, end_ms)`.
    pub fn overlaps(&self, start_ms: u64, end_ms: u64) -> bool {
        !self.spans_in(start_ms, end_ms).is_empty()
    }

    /// Effective vocal spans for `policy`. `cues_ms` are raw (unpadded)
    /// dialogue cues, used by the calibrated cue-proximity filter.
    pub fn veto_spans(&self, policy: SeparationPolicy, cues_ms: &[(u64, u64)]) -> Vec<(u64, u64)> {
        match policy {
            SeparationPolicy::Binary => self.speech_spans_ms.clone(),
            SeparationPolicy::Calibrated => {
                let cues = merge_spans(cues_ms.to_vec());
                self.speech_spans_ms
                    .iter()
                    .filter(|&&(start, end)| {
                        distance_to_nearest_ms((start, end), &cues)
                            .is_some_and(|gap| gap <= SeparationPolicy::CALIBRATED_MAX_CUE_GAP_MS)
                            && self.span_peak_db(start, end).is_some_and(|peak| {
                                peak >= SeparationPolicy::CALIBRATED_MIN_PEAK_DB
                            })
                    })
                    .copied()
                    .collect()
            }
        }
    }

    /// Peak frame level in dB over `[start_ms, end_ms)`, or `None` when no
    /// frame covers the span.
    pub fn span_peak_db(&self, start_ms: u64, end_ms: u64) -> Option<f32> {
        if self.frames_db.is_empty() || self.frame_ms == 0 || end_ms <= start_ms {
            return None;
        }
        let frame_ms = u64::from(self.frame_ms);
        let len = self.frames_db.len() as u64;
        let lo = (start_ms / frame_ms).min(len);
        let hi = end_ms.div_ceil(frame_ms).min(len).max(lo);
        if hi <= lo {
            return None;
        }
        self.frames_db[lo as usize..hi as usize]
            .iter()
            .copied()
            .reduce(f32::max)
    }
}

fn merge_spans(mut spans: Vec<(u64, u64)>) -> Vec<(u64, u64)> {
    spans.retain(|&(start, end)| end > start);
    spans.sort_unstable();
    let mut merged: Vec<(u64, u64)> = Vec::with_capacity(spans.len());
    for (start, end) in spans {
        match merged.last_mut() {
            Some(last) if start <= last.1 => last.1 = last.1.max(end),
            _ => merged.push((start, end)),
        }
    }
    merged
}

fn distance_to_nearest_ms(span: (u64, u64), cues: &[(u64, u64)]) -> Option<u64> {
    let mut nearest: Option<u64> = None;
    for &(cue_start, cue_end) in cues {
        let gap = if span.1 <= cue_start {
            cue_start - span.1
        } else if cue_end <= span.0 {
            span.0 - cue_end
        } else {
            return Some(0);
        };
        nearest = Some(nearest.map_or(gap, |best| best.min(gap)));
    }
    nearest
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track_with_frames(spans: Vec<(u64, u64)>, frames_db: Vec<f32>) -> SeparationTrack {
        let mut track = SeparationTrack::new(spans);
        track.frame_ms = DEFAULT_FRAME_MS;
        track.frames_db = frames_db;
        track
    }

    #[test]
    fn overlap_is_half_open() {
        let track = SeparationTrack::new(vec![(1_000, 2_000), (5_000, 6_000)]);
        assert!(track.overlaps(1_500, 1_600));
        assert!(track.overlaps(0, 1_001));
        assert!(track.overlaps(1_999, 3_000));
        assert!(!track.overlaps(2_000, 5_000));
        assert!(!track.overlaps(0, 1_000));
        assert!(!track.overlaps(6_000, 9_000));
        assert!(track.overlaps(0, 10_000));
    }

    #[test]
    fn empty_track_overlaps_nothing() {
        let track = SeparationTrack::default();
        assert!(track.is_empty());
        assert!(!track.overlaps(0, u64::MAX));
    }

    #[test]
    fn new_sorts_merges_and_drops_empty_spans() {
        let track =
            SeparationTrack::new(vec![(5_000, 6_000), (1_000, 3_000), (2_000, 4_000), (7, 7)]);
        assert_eq!(track.spans(), &[(1_000, 4_000), (5_000, 6_000)]);
    }

    #[test]
    fn spans_in_returns_only_overlapping_spans() {
        let track = SeparationTrack::new(vec![(0, 100), (200, 300), (400, 500)]);
        assert_eq!(track.spans_in(250, 450), &[(200, 300), (400, 500)]);
        assert!(track.spans_in(100, 200).is_empty());
    }

    #[test]
    fn loads_sidecar_json_and_frame_levels() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("vocals.json");
        std::fs::write(
            &path,
            r#"{"source":"m.wav","model":"htdemucs","sample_rate_hz":16000,"frame_ms":20,
               "threshold_db":-40.0,"frames_db":[-80.0,-30.5,-30.0],
               "speech_spans_ms":[[20,60],[0,20]]}"#,
        )?;
        let track = SeparationTrack::load(&path)?;
        assert_eq!(track.model, "htdemucs");
        assert_eq!(track.frame_ms, 20);
        assert_eq!(track.frames_db, vec![-80.0, -30.5, -30.0]);
        assert_eq!(track.spans(), &[(0, 60)]);
        Ok(())
    }

    #[test]
    fn missing_frame_fields_use_track_defaults() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("minimal.json");
        std::fs::write(&path, r#"{"speech_spans_ms":[[0,20]]}"#)?;
        let track = SeparationTrack::load(&path)?;
        assert_eq!(track.frame_ms, DEFAULT_FRAME_MS);
        assert!(track.frames_db.is_empty());
        Ok(())
    }

    #[test]
    fn separation_policy_parses_known_names() -> Result<()> {
        assert_eq!(SeparationPolicy::default(), SeparationPolicy::Binary);
        assert_eq!(
            SeparationPolicy::parse(" calibrated ")?,
            SeparationPolicy::Calibrated
        );
        assert_eq!(SeparationPolicy::parse("BINARY")?, SeparationPolicy::Binary);
        assert!(SeparationPolicy::parse("unknown").is_err());
        assert_eq!(SeparationPolicy::Calibrated.as_str(), "calibrated");
        Ok(())
    }

    #[test]
    fn binary_policy_keeps_every_span() {
        let track = track_with_frames(vec![(2_000, 4_000), (10_000, 12_000)], Vec::new());
        assert_eq!(
            track.veto_spans(SeparationPolicy::Binary, &[]),
            vec![(2_000, 4_000), (10_000, 12_000)]
        );
    }

    #[test]
    fn calibrated_policy_filters_by_peak_and_cue_distance() {
        let mut frames = vec![-40.0_f32; 1_000];
        frames[100..200].fill(-10.0);
        frames[500..600].fill(-30.0);
        frames[800..850].fill(-10.0);
        let track = track_with_frames(
            vec![(2_000, 4_000), (10_000, 12_000), (16_000, 17_000)],
            frames,
        );
        // 500 ms from span 1, 5 s from span 2, 11 s from span 3.
        let cues = [(4_500, 5_000)];
        assert_eq!(
            track.veto_spans(SeparationPolicy::Calibrated, &cues),
            vec![(2_000, 4_000)]
        );
    }

    #[test]
    fn calibrated_policy_requires_cues_and_frame_levels() {
        let frames = vec![-10.0_f32; 500];
        let cues = [(9_000, 10_000)];
        let with_frames = track_with_frames(vec![(1_000, 3_000)], frames);
        assert!(with_frames
            .veto_spans(SeparationPolicy::Calibrated, &[])
            .is_empty());
        assert_eq!(
            with_frames.veto_spans(SeparationPolicy::Calibrated, &cues),
            vec![(1_000, 3_000)]
        );
        let without_frames = SeparationTrack::new(vec![(1_000, 3_000)]);
        assert!(without_frames
            .veto_spans(SeparationPolicy::Calibrated, &cues)
            .is_empty());
    }

    #[test]
    fn calibrated_policy_checks_exact_thresholds() {
        let at_boundary = track_with_frames(vec![(16_000, 17_000)], vec![-18.0_f32; 1_000]);
        let cues = [(5_000, 6_000)];
        assert_eq!(
            at_boundary.veto_spans(SeparationPolicy::Calibrated, &cues),
            vec![(16_000, 17_000)]
        );
        let below_peak = track_with_frames(vec![(16_000, 17_000)], vec![-18.1_f32; 1_000]);
        assert!(below_peak
            .veto_spans(SeparationPolicy::Calibrated, &cues)
            .is_empty());
        let past_gap = track_with_frames(vec![(16_001, 17_000)], vec![-10.0_f32; 1_000]);
        assert!(past_gap
            .veto_spans(SeparationPolicy::Calibrated, &cues)
            .is_empty());
    }

    #[test]
    fn span_peak_db_reads_covering_frames() {
        let track = track_with_frames(vec![], vec![-40.0, -10.0, -20.0]);
        assert_eq!(track.span_peak_db(10, 35), Some(-10.0));
        assert_eq!(track.span_peak_db(40, 60), Some(-20.0));
        assert_eq!(track.span_peak_db(60, 80), None);
        assert_eq!(track.span_peak_db(40, 40), None);
        let mut zero_frame = track;
        zero_frame.frame_ms = 0;
        assert_eq!(zero_frame.span_peak_db(0, 20), None);
    }

    #[test]
    fn load_reports_missing_and_malformed_files() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let missing = SeparationTrack::load(&dir.path().join("none.json"));
        assert!(format!("{:#}", missing.unwrap_err()).contains("demucs_vocals.py"));
        let bad = dir.path().join("bad.json");
        std::fs::write(&bad, "[1,2]")?;
        assert!(SeparationTrack::load(&bad).is_err());
        Ok(())
    }
}
