use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::path::Path;

/// Vocal-activity track from the opt-in speech-separation sidecar
/// (`scripts/research/demucs_vocals.py`).
///
/// Only the merged `speech_spans_ms` drive the veto; per-frame levels in the
/// JSON are ignored so a feature-length track stays small in memory.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SeparationTrack {
    #[serde(default)]
    pub source: String,
    #[serde(default)]
    pub model: String,
    #[serde(default)]
    pub threshold_db: f32,
    /// Half-open `[start_ms, end_ms)` spans where the vocals stem is at or
    /// above `threshold_db`.
    #[serde(default)]
    pub speech_spans_ms: Vec<(u64, u64)>,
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
        self.speech_spans_ms.retain(|&(s, e)| e > s);
        self.speech_spans_ms.sort_unstable();
        let mut merged: Vec<(u64, u64)> = Vec::with_capacity(self.speech_spans_ms.len());
        for &(start, end) in &self.speech_spans_ms {
            match merged.last_mut() {
                Some(last) if start <= last.1 => last.1 = last.1.max(end),
                _ => merged.push((start, end)),
            }
        }
        self.speech_spans_ms = merged;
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
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn loads_sidecar_json_and_ignores_frame_levels() -> Result<()> {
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
        assert_eq!(track.spans(), &[(0, 60)]);
        Ok(())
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
