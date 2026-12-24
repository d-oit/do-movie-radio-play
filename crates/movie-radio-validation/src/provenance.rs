//! Versioned provenance attached to validation reports.
//!
//! To compare detectors, keep the report's `profile`, `tolerance_ms`,
//! [`ValidationProvenance::input`], [`ValidationProvenance::truth`],
//! [`ValidationProvenance::scoring_duration`] and the sample-rate, frame and
//! duration fields of [`DetectorSettings`] constant; only `vad_engine`,
//! `energy_threshold`, the threshold delta/effective threshold,
//! `parallel_features` and [`CalibrationIdentity`] should change.
//!
//! The input media is streamed once with a 64 KiB buffer to compute its
//! digest. Directories are omitted so provenance is stable across parent
//! directories, and no audio or raw subtitle text is embedded.

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::fs::{self, File};
use std::io::Read;
use std::path::Path;

use movie_radio_types::{AnalysisConfig, SegmentKind, TimelineOutput};

pub const SCHEMA_VERSION: u32 = 1;
pub const DIGEST_ALGORITHM: &str = "fnv1a_64";
const UNKNOWN: &str = "unknown";
const FNV_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
const FNV_PRIME: u64 = 0x100_0000_01b3;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ValidationProvenance {
    pub schema_version: u32,
    pub tool_version: String,
    pub input: InputIdentity,
    pub truth: TruthIdentity,
    pub detector: DetectorSettings,
    pub calibration: CalibrationIdentity,
    pub scoring_duration: ScoringDuration,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InputIdentity {
    pub digest_algorithm: String,
    pub digest: String,
    pub size_bytes: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TruthSource {
    TruthJson,
    Subtitles,
    DatasetManifest,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TruthIdentity {
    pub source: TruthSource,
    pub digest_algorithm: String,
    /// Digest over the ordered normalized truth annotations.
    pub annotations_digest: String,
    pub normalized_segment_count: usize,
    pub speech_annotation_count: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DetectorSettings {
    pub vad_engine: String,
    pub energy_threshold: f32,
    pub vad_threshold_delta: f32,
    pub effective_energy_threshold: f32,
    pub sample_rate_hz: u32,
    pub frame_ms: u32,
    pub speech_hangover_ms: u32,
    pub merge_gap_ms: u32,
    pub min_speech_ms: u32,
    pub min_non_voice_ms: u32,
    /// `null` means no upper bound was configured.
    pub max_non_voice_ms: Option<u32>,
    pub parallel_features: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum CalibrationIdentity {
    NotUsed,
    Used {
        name: String,
        /// `"unknown"` when the profile omitted an id.
        profile_id: String,
        version: u32,
        energy_threshold_delta: f32,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DurationSource {
    ExplicitTotal,
    InferredFromTimelines,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScoringDuration {
    pub scored_ms: u64,
    pub source: DurationSource,
}

impl CalibrationIdentity {
    pub fn not_used() -> Self {
        Self::NotUsed
    }

    pub fn used(
        name: impl Into<String>,
        profile_id: Option<String>,
        version: u32,
        energy_threshold_delta: f32,
    ) -> Self {
        Self::Used {
            name: name.into(),
            profile_id: profile_id.unwrap_or_else(|| UNKNOWN.to_string()),
            version,
            energy_threshold_delta,
        }
    }
}

impl DetectorSettings {
    pub fn from_config(cfg: &AnalysisConfig) -> Self {
        Self {
            vad_engine: cfg.vad_engine.clone(),
            energy_threshold: cfg.energy_threshold,
            vad_threshold_delta: cfg.vad_threshold_delta,
            effective_energy_threshold: cfg.energy_threshold + cfg.vad_threshold_delta,
            sample_rate_hz: cfg.sample_rate_hz,
            frame_ms: cfg.frame_ms,
            speech_hangover_ms: cfg.speech_hangover_ms,
            merge_gap_ms: cfg.merge_gap_ms,
            min_speech_ms: cfg.min_speech_ms,
            min_non_voice_ms: cfg.min_non_voice_ms,
            max_non_voice_ms: cfg.max_non_voice_ms,
            parallel_features: cfg.parallel_features,
        }
    }
}

impl ValidationProvenance {
    #[allow(clippy::too_many_arguments)]
    pub fn build(
        cfg: &AnalysisConfig,
        calibration: CalibrationIdentity,
        input: InputIdentity,
        truth_source: TruthSource,
        truth: &TimelineOutput,
        predicted: &TimelineOutput,
        total_ms: Option<u64>,
    ) -> Self {
        Self {
            schema_version: SCHEMA_VERSION,
            tool_version: env!("CARGO_PKG_VERSION").to_string(),
            input,
            truth: truth_identity(truth_source, truth),
            detector: DetectorSettings::from_config(cfg),
            calibration,
            scoring_duration: scoring_duration(total_ms, predicted, truth),
        }
    }
}

/// FNV-1a 64-bit digest of a file, streamed so large media stay cheap.
pub fn file_digest(path: &Path) -> Result<String> {
    let mut file = File::open(path).with_context(|| format!("cannot open {}", path.display()))?;
    let mut hash = FNV_OFFSET;
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let read = file
            .read(&mut buffer)
            .with_context(|| format!("cannot read {}", path.display()))?;
        if read == 0 {
            break;
        }
        fnv_update(&mut hash, &buffer[..read]);
    }
    Ok(format!("{hash:016x}"))
}

pub fn input_identity(media: &Path) -> Result<InputIdentity> {
    let meta = fs::metadata(media)
        .with_context(|| format!("cannot stat input media: {}", media.display()))?;
    Ok(InputIdentity {
        digest_algorithm: DIGEST_ALGORITHM.to_string(),
        digest: file_digest(media)?,
        size_bytes: meta.len(),
    })
}

pub fn truth_identity(source: TruthSource, truth: &TimelineOutput) -> TruthIdentity {
    let mut hash = FNV_OFFSET;
    let mut speech_annotation_count = 0;
    for segment in &truth.segments {
        let kind = match segment.kind {
            SegmentKind::Speech => {
                speech_annotation_count += 1;
                "speech"
            }
            SegmentKind::NonVoice => "non_voice",
        };
        fnv_update(&mut hash, kind.as_bytes());
        fnv_update(&mut hash, b"\0");
        fnv_update(&mut hash, &segment.start_ms.to_le_bytes());
        fnv_update(&mut hash, &segment.end_ms.to_le_bytes());
        fnv_update(&mut hash, b"\n");
    }
    TruthIdentity {
        source,
        digest_algorithm: DIGEST_ALGORITHM.to_string(),
        annotations_digest: format!("{hash:016x}"),
        normalized_segment_count: truth.segments.len(),
        speech_annotation_count,
    }
}

pub fn scoring_duration(
    total_ms: Option<u64>,
    predicted: &TimelineOutput,
    truth: &TimelineOutput,
) -> ScoringDuration {
    match total_ms {
        Some(ms) => ScoringDuration {
            scored_ms: ms,
            source: DurationSource::ExplicitTotal,
        },
        None => {
            let inferred = predicted
                .segments
                .iter()
                .chain(truth.segments.iter())
                .map(|segment| segment.end_ms)
                .max()
                .unwrap_or(0);
            ScoringDuration {
                scored_ms: inferred,
                source: DurationSource::InferredFromTimelines,
            }
        }
    }
}

fn fnv_update(hash: &mut u64, bytes: &[u8]) {
    for byte in bytes {
        *hash ^= u64::from(*byte);
        *hash = hash.wrapping_mul(FNV_PRIME);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use movie_radio_types::{Segment, TimelineOutput};

    fn timeline(file: &str, segments: Vec<Segment>) -> TimelineOutput {
        TimelineOutput {
            file: file.to_string(),
            analysis_sample_rate: 16_000,
            frame_ms: 20,
            segments,
        }
    }

    fn segment(start_ms: u64, end_ms: u64) -> Segment {
        Segment {
            start_ms,
            end_ms,
            kind: SegmentKind::NonVoice,
            confidence: 1.0,
            tags: vec![],
            prompt: None,
            sfx_trigger: None,
        }
    }

    #[test]
    fn truth_digest_ignores_file_path_and_changes_with_annotations() {
        let a = truth_identity(
            TruthSource::TruthJson,
            &timeline("dir/a/movie.wav", vec![segment(0, 1000)]),
        );
        let b = truth_identity(
            TruthSource::TruthJson,
            &timeline("other/movie.wav", vec![segment(0, 1000)]),
        );
        let changed = truth_identity(
            TruthSource::TruthJson,
            &timeline("dir/a/movie.wav", vec![segment(0, 1001)]),
        );
        assert_eq!(a, b);
        assert_ne!(a.annotations_digest, changed.annotations_digest);
    }

    #[test]
    fn scoring_duration_distinguishes_explicit_total_from_inferred() {
        let truth = timeline("movie.wav", vec![segment(0, 3000)]);
        let predicted = timeline("movie.wav", vec![segment(0, 2800)]);
        let explicit = scoring_duration(Some(12_000), &predicted, &truth);
        assert_eq!(explicit.scored_ms, 12_000);
        assert_eq!(explicit.source, DurationSource::ExplicitTotal);
        let inferred = scoring_duration(None, &predicted, &truth);
        assert_eq!(inferred.scored_ms, 3000);
        assert_eq!(inferred.source, DurationSource::InferredFromTimelines);
    }
}
