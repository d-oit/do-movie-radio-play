use std::path::Path;
use std::sync::{Arc, Mutex};

use anyhow::Result;
use movie_radio_types::{
    DiarizationTrack, GapTrend, NarratorConfig, NarratorOpenRouterConfig, NarratorParams, Segment,
    SegmentKind, SpeakerTurn, TimelineOutput, VisualGap,
};

use super::llm::{generate_scripts, LlmNarrator, NarrationBackend};
use super::speakers::{gap_speaker_turns, speaker_evidence, SPEAKER_EVIDENCE_ID};
use super::{stage, NarrationGenerator};

const DE_RESPONSE: &str = include_str!("../../../../testdata/narration/gap_response_de.json");

fn turn(start_ms: u64, end_ms: u64, speaker: &str) -> SpeakerTurn {
    SpeakerTurn {
        start_ms,
        end_ms,
        speaker: speaker.to_string(),
    }
}

/// Gap is 20 s..26 s, so the ±5 s window is 15 s..31 s (bounds inclusive).
fn track() -> DiarizationTrack {
    DiarizationTrack {
        turns: vec![
            turn(31_001, 32_000, "S5"),
            turn(31_000, 32_000, "S4"),
            turn(22_500, 24_000, "S3"),
            turn(22_000, 23_000, "S2"),
            turn(0, 15_000, "S1"),
            turn(0, 14_999, "S0"),
        ],
        ..DiarizationTrack::default()
    }
}

fn labels(turns: &[SpeakerTurn]) -> Vec<&str> {
    turns.iter().map(|t| t.speaker.as_str()).collect()
}

fn timeline() -> TimelineOutput {
    TimelineOutput {
        file: "movie.mkv".to_string(),
        analysis_sample_rate: 16_000,
        frame_ms: 20,
        segments: vec![Segment {
            start_ms: 20_000,
            end_ms: 26_000,
            kind: SegmentKind::NonVoice,
            confidence: 0.9,
            tags: vec!["ambience".to_string()],
            prompt: None,
            sfx_trigger: None,
        }],
    }
}

fn gap() -> VisualGap {
    VisualGap {
        start_ms: 20_000,
        end_ms: 26_000,
        confidence: 0.9,
        reason: "long pause".to_string(),
        priority: 1,
        tags: vec!["ambience".to_string()],
        trend: Some(GapTrend::Rising),
    }
}

/// Names an unset key variable so an ambient credential cannot switch the
/// stage onto the network path.
fn deterministic_config() -> NarratorConfig {
    NarratorConfig {
        openrouter: NarratorOpenRouterConfig {
            api_key_env: "SPEAKERS_TESTS_ABSENT_KEY".to_string(),
            ..Default::default()
        },
        ..Default::default()
    }
}

struct CapturingBackend {
    prompts: Mutex<Vec<String>>,
}

#[async_trait::async_trait]
impl NarrationBackend for CapturingBackend {
    fn provider(&self) -> &str {
        "mock"
    }

    fn model(&self) -> &str {
        "mock-1"
    }

    async fn complete(&self, prompt: &str, _params: &NarratorParams) -> Result<String> {
        self.prompts
            .lock()
            .map_err(|_| anyhow::anyhow!("prompt log poisoned"))?
            .push(prompt.to_string());
        Ok(DE_RESPONSE.to_string())
    }
}

#[test]
fn window_bounds_are_inclusive_and_overlaps_are_ordered() {
    let turns = gap_speaker_turns(&track(), 20_000, 26_000);
    assert_eq!(labels(&turns), vec!["S1", "S2", "S3", "S4"]);
}

#[test]
fn no_nearby_turns_yield_no_context_or_evidence() {
    let far = DiarizationTrack {
        turns: vec![turn(0, 1_000, "S0")],
        ..DiarizationTrack::default()
    };
    let turns = gap_speaker_turns(&far, 20_000, 26_000);
    assert!(turns.is_empty());
    assert!(speaker_evidence(&turns).is_none());
}

#[tokio::test]
async fn stage_attaches_sorted_speakers_to_each_script() {
    let generator = NarrationGenerator::default();
    let track = track();
    let outcome = stage::generate(
        &generator,
        &deterministic_config(),
        &[],
        Path::new("movie.mkv"),
        &timeline(),
        &[gap()],
        Some(&track),
    )
    .await
    .expect("stage");
    assert_eq!(outcome.scripts.len(), 1);
    assert_eq!(
        labels(&outcome.scripts[0].speaker_context),
        vec!["S1", "S2", "S3", "S4"]
    );
}

#[tokio::test]
async fn without_a_track_serialized_scripts_keep_the_legacy_shape() {
    let generator = NarrationGenerator::default();
    let outcome = stage::generate(
        &generator,
        &deterministic_config(),
        &[],
        Path::new("movie.mkv"),
        &timeline(),
        &[gap()],
        None,
    )
    .await
    .expect("stage");
    let value = serde_json::to_value(&outcome.scripts[0]).expect("serialize");
    let mut keys: Vec<&str> = value
        .as_object()
        .expect("object")
        .keys()
        .map(String::as_str)
        .collect();
    keys.sort_unstable();
    assert_eq!(
        keys,
        vec![
            "duration_ms",
            "emotion",
            "evidence",
            "gap_end_ms",
            "gap_start_ms",
            "text",
            "word_count"
        ]
    );
    let legacy: super::NarrationScript = serde_json::from_value(value).expect("legacy round trip");
    assert!(legacy.speaker_context.is_empty());
}

#[tokio::test]
async fn llm_evidence_names_nearby_speakers_only_when_a_track_is_given() {
    let generator = NarrationGenerator::default();
    let track = track();

    let with_track = Arc::new(CapturingBackend {
        prompts: Mutex::new(Vec::new()),
    });
    let narrator = LlmNarrator::new(with_track.clone(), 1);
    let outcome = generate_scripts(
        &generator,
        &narrator,
        "radio_drama",
        &NarratorParams::default(),
        &timeline(),
        &[gap()],
        Some(&track),
    )
    .await
    .expect("generate scripts");
    assert_eq!(
        labels(&outcome.scripts[0].speaker_context),
        vec!["S1", "S2", "S3", "S4"]
    );
    {
        let prompts = with_track.prompts.lock().expect("prompts");
        assert!(prompts[0].contains(SPEAKER_EVIDENCE_ID));
        assert!(prompts[0].contains("S1 0-15000 ms; S2 22000-23000 ms"));
    }

    let without = Arc::new(CapturingBackend {
        prompts: Mutex::new(Vec::new()),
    });
    let narrator = LlmNarrator::new(without.clone(), 1);
    let outcome = generate_scripts(
        &generator,
        &narrator,
        "radio_drama",
        &NarratorParams::default(),
        &timeline(),
        &[gap()],
        None,
    )
    .await
    .expect("generate scripts");
    assert!(outcome.scripts[0].speaker_context.is_empty());
    let prompts = without.prompts.lock().expect("prompts");
    assert!(!prompts[0].contains(SPEAKER_EVIDENCE_ID));
}
