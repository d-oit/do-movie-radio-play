pub mod compare;
pub mod dataset;
pub mod provenance;
pub mod srt;
pub mod synthetic;

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::path::Path;

use movie_radio_io::json::{read_timeline, write_json_pretty};
use movie_radio_pipeline::pipeline::extract_timeline;
use movie_radio_types::{Segment, SegmentKind, TimelineOutput};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ValidationReport {
    pub profile: String,
    pub tolerance_ms: u64,
    /// Versioned detector, input, truth and duration provenance. Omitted by
    /// reports written before provenance existed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provenance: Option<provenance::ValidationProvenance>,
    pub expected_segments: usize,
    pub predicted_segments: usize,
    pub overlap_ratio: f32,
    pub boundary_error_ms: f32,
    pub speech_precision: f32,
    pub speech_recall: f32,
    pub non_voice_precision: f32,
    pub non_voice_recall: f32,
    pub speech_time_precision: f32,
    pub speech_time_recall: f32,
    pub non_voice_time_precision: f32,
    pub non_voice_time_recall: f32,
    pub speech_overlap_ms: u64,
    pub speech_predicted_ms: u64,
    pub speech_expected_ms: u64,
    pub non_voice_overlap_ms: u64,
    pub non_voice_predicted_ms: u64,
    pub non_voice_expected_ms: u64,
}

pub fn validate_against_timeline(
    predicted: &TimelineOutput,
    truth: &TimelineOutput,
    profile: &str,
    tolerance_ms: u64,
) -> ValidationReport {
    validate_against_timeline_with_total(predicted, truth, profile, tolerance_ms, None)
}

/// As [`validate_against_timeline`], deriving speech metrics from the film
/// length when both timelines carry only non-voice segments.
pub fn validate_against_timeline_with_total(
    predicted: &TimelineOutput,
    truth: &TimelineOutput,
    profile: &str,
    tolerance_ms: u64,
    total_ms: Option<u64>,
) -> ValidationReport {
    let metrics = compare::score_segments_with_total(
        &predicted.segments,
        &truth.segments,
        tolerance_ms,
        total_ms,
    );
    ValidationReport {
        profile: profile.to_string(),
        tolerance_ms,
        provenance: None,
        expected_segments: truth.segments.len(),
        predicted_segments: predicted.segments.len(),
        overlap_ratio: metrics.overlap_ratio,
        boundary_error_ms: metrics.boundary_error_ms,
        speech_precision: metrics.speech_precision,
        speech_recall: metrics.speech_recall,
        non_voice_precision: metrics.non_voice_precision,
        non_voice_recall: metrics.non_voice_recall,
        speech_time_precision: metrics.speech_time_precision,
        speech_time_recall: metrics.speech_time_recall,
        non_voice_time_precision: metrics.non_voice_time_precision,
        non_voice_time_recall: metrics.non_voice_time_recall,
        speech_overlap_ms: metrics.speech_overlap_ms,
        speech_predicted_ms: metrics.speech_predicted_ms,
        speech_expected_ms: metrics.speech_expected_ms,
        non_voice_overlap_ms: metrics.non_voice_overlap_ms,
        non_voice_predicted_ms: metrics.non_voice_predicted_ms,
        non_voice_expected_ms: metrics.non_voice_expected_ms,
    }
}

/// As [`validate_against_timeline_with_total`], attaching provenance.
#[allow(clippy::too_many_arguments)]
pub fn validate_against_timeline_with_provenance(
    predicted: &TimelineOutput,
    truth: &TimelineOutput,
    profile: &str,
    tolerance_ms: u64,
    total_ms: Option<u64>,
    provenance: provenance::ValidationProvenance,
) -> ValidationReport {
    let mut report =
        validate_against_timeline_with_total(predicted, truth, profile, tolerance_ms, total_ms);
    report.provenance = Some(provenance);
    report
}

pub fn validate_file(
    input_media: &Path,
    truth_json: &Path,
    output_report: &Path,
    cfg: &movie_radio_types::AnalysisConfig,
    tolerance_ms: u64,
    profile: &str,
) -> Result<()> {
    let predicted = extract_timeline(input_media, cfg)
        .with_context(|| format!("extract failed for {}", input_media.display()))?;
    let truth = read_timeline(truth_json)
        .with_context(|| format!("cannot read truth json {}", truth_json.display()))?;
    let report = validate_against_timeline(&predicted, &truth, profile, tolerance_ms);
    write_json_pretty(output_report, &report)
        .with_context(|| format!("cannot write {}", output_report.display()))?;
    Ok(())
}

/// As [`validate_file`], recording versioned provenance in the report.
/// `total_ms`, when given, also drives the speech-complement metrics.
#[allow(clippy::too_many_arguments)]
pub fn validate_file_with_provenance(
    input_media: &Path,
    truth_json: &Path,
    output_report: &Path,
    cfg: &movie_radio_types::AnalysisConfig,
    tolerance_ms: u64,
    profile: &str,
    total_ms: Option<u64>,
    calibration: provenance::CalibrationIdentity,
) -> Result<()> {
    let predicted = extract_timeline(input_media, cfg)
        .with_context(|| format!("extract failed for {}", input_media.display()))?;
    let truth = read_timeline(truth_json)
        .with_context(|| format!("cannot read truth json {}", truth_json.display()))?;
    let provenance = provenance::ValidationProvenance::build(
        cfg,
        calibration,
        provenance::input_identity(input_media)?,
        provenance::TruthSource::TruthJson,
        &truth,
        &predicted,
        total_ms,
    );
    let report = validate_against_timeline_with_provenance(
        &predicted,
        &truth,
        profile,
        tolerance_ms,
        total_ms,
        provenance,
    );
    write_json_pretty(output_report, &report)
        .with_context(|| format!("cannot write {}", output_report.display()))?;
    Ok(())
}

pub fn timeline_from_speech_segments(
    file: String,
    sample_rate: u32,
    frame_ms: u32,
    speech: &[Segment],
    total_ms: u64,
    min_non_voice_ms: u32,
) -> TimelineOutput {
    let non_voice = movie_radio_pipeline::pipeline::segmenter::invert_to_non_voice(
        speech,
        total_ms,
        min_non_voice_ms,
        frame_ms,
        &[],
    );
    TimelineOutput {
        file,
        analysis_sample_rate: sample_rate,
        frame_ms,
        segments: non_voice,
    }
}

pub fn speech_segment(start_ms: u64, end_ms: u64) -> Segment {
    Segment {
        start_ms,
        end_ms,
        kind: SegmentKind::Speech,
        confidence: 1.0,
        tags: vec![],
        prompt: None,
        sfx_trigger: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reports_without_provenance_remain_readable() {
        let legacy = r#"{
            "profile": "movie",
            "tolerance_ms": 250,
            "expected_segments": 1,
            "predicted_segments": 1,
            "overlap_ratio": 1.0,
            "boundary_error_ms": 0.0,
            "speech_precision": 1.0,
            "speech_recall": 1.0,
            "non_voice_precision": 1.0,
            "non_voice_recall": 1.0,
            "speech_time_precision": 1.0,
            "speech_time_recall": 1.0,
            "non_voice_time_precision": 1.0,
            "non_voice_time_recall": 1.0,
            "speech_overlap_ms": 0,
            "speech_predicted_ms": 0,
            "speech_expected_ms": 0,
            "non_voice_overlap_ms": 1000,
            "non_voice_predicted_ms": 1000,
            "non_voice_expected_ms": 1000
        }"#;
        let report: ValidationReport = serde_json::from_str(legacy).expect("legacy report parses");
        assert!(report.provenance.is_none());
    }

    #[test]
    fn provenance_does_not_change_scores() {
        let truth = TimelineOutput {
            file: "movie.wav".to_string(),
            analysis_sample_rate: 16_000,
            frame_ms: 20,
            segments: vec![speech_segment(1000, 3000)],
        };
        let predicted = truth.clone();
        let plain = validate_against_timeline(&predicted, &truth, "movie", 250);
        let provenance = provenance::ValidationProvenance::build(
            &movie_radio_types::AnalysisConfig::default(),
            provenance::CalibrationIdentity::not_used(),
            provenance::InputIdentity {
                digest_algorithm: provenance::DIGEST_ALGORITHM.to_string(),
                digest: "0000000000000000".to_string(),
                size_bytes: 0,
            },
            provenance::TruthSource::TruthJson,
            &truth,
            &predicted,
            None,
        );
        let with_prov = validate_against_timeline_with_provenance(
            &predicted, &truth, "movie", 250, None, provenance,
        );
        let a = serde_json::to_value(&plain).expect("plain json");
        let b = serde_json::to_value(&with_prov).expect("prov json");
        for key in [
            "speech_precision",
            "speech_recall",
            "non_voice_precision",
            "non_voice_recall",
            "overlap_ratio",
            "boundary_error_ms",
        ] {
            assert_eq!(a[key], b[key], "{key} changed with provenance");
        }
        assert!(with_prov.provenance.is_some());
    }
}
