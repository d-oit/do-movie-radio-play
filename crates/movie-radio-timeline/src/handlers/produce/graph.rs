//! Input fingerprints and the `--dry-run` execution graph for `produce`.

use anyhow::{Context, Result};
use std::collections::BTreeMap;
use std::path::Path;

use movie_radio_goap::production::{self, file_digest, fingerprint, input_class, InputIdentity};
use movie_radio_pipeline::pipeline::decode::AudioTrackSelection;
use movie_radio_types::{AnalysisConfig, AppConfig, NarratorConfig};
use movie_radio_voice::config::VoiceSynthesisConfig;

use super::super::cues::{CueOrigin, CueTuning};
use super::{goal_state, ProduceOptions};

pub(super) struct FingerprintInputs<'a> {
    pub opts: &'a ProduceOptions,
    pub input: &'a InputIdentity,
    pub audio_track: Option<usize>,
    pub voice: &'a VoiceSynthesisConfig,
    pub deliverable: &'a Path,
    pub timeline: Option<&'a Path>,
    pub cues: Option<&'a Path>,
    pub cue_origin: CueOrigin,
    pub tuning: CueTuning,
    pub config: &'a AppConfig,
    pub analysis: &'a AnalysisConfig,
    pub narrator: &'a NarratorConfig,
    pub known_characters: &'a [String],
}

/// Per-input-class hashes, so a stage is reused while the classes it does not
/// read stay unchanged.
pub(super) fn run_fingerprints(inputs: &FingerprintInputs<'_>) -> Result<BTreeMap<String, String>> {
    let opts = inputs.opts;
    let input = inputs.input;
    let voice = inputs.voice;
    let deliverable = inputs.deliverable;
    let cfg = inputs.config;
    let mut map = BTreeMap::new();
    let source = match inputs.audio_track {
        Some(track) => format!("{}|audio_track={track}", input.fingerprint_label()),
        None => input.fingerprint_label(),
    };
    map.insert(
        input_class::SOURCE.to_string(),
        fingerprint(&[("source", source)]),
    );
    let timeline_label = match inputs.timeline {
        Some(path) => format!(
            "{}|{}",
            path.display(),
            file_digest(path)
                .with_context(|| format!("cannot hash supplied timeline: {}", path.display()))?
        ),
        None => "none".to_string(),
    };
    map.insert(
        input_class::TIMELINE.to_string(),
        fingerprint(&[("timeline", timeline_label)]),
    );
    let cues_label = match inputs.cues {
        Some(path) => format!(
            "origin={}|{}|{}",
            inputs.cue_origin.as_str(),
            path.display(),
            file_digest(path)
                .with_context(|| format!("cannot hash dialogue cues: {}", path.display()))?
        ),
        None => format!("origin={}", inputs.cue_origin.as_str()),
    };
    map.insert(
        input_class::CUES.to_string(),
        fingerprint(&[("cues", cues_label)]),
    );
    map.insert(
        input_class::ANALYSIS.to_string(),
        fingerprint(&[("analysis", analysis_label(inputs.analysis))]),
    );
    map.insert(
        input_class::GAPS.to_string(),
        fingerprint(&[(
            "gaps",
            format!(
                "confidence={:?} no_auto_cues={} derived_pad_ms={} evidence_floor={:?} origin={}",
                opts.gap_confidence,
                opts.no_auto_cues,
                inputs.tuning.pad_ms,
                inputs.tuning.evidence_floor,
                inputs.cue_origin.as_str()
            ),
        )]),
    );
    let narrator_label = serde_json::to_string(inputs.narrator)?;
    let characters_label = serde_json::to_string(inputs.known_characters)?;
    map.insert(
        input_class::NARRATION.to_string(),
        fingerprint(&[(
            "narration",
            format!(
                "lang={}|narrator={}|characters={}",
                voice.language, narrator_label, characters_label
            ),
        )]),
    );
    map.insert(
        input_class::VOICE.to_string(),
        fingerprint(&[(
            "voice",
            format!(
                "provider={} chain={} voice_id={:?} lang={} emotion={}",
                voice.provider,
                voice.fallback_chain.join(","),
                voice.voice_id,
                voice.language,
                voice.emotion_mapping
            ),
        )]),
    );
    map.insert(
        input_class::ASSEMBLY.to_string(),
        fingerprint(&[(
            "assembly",
            format!(
                "out={}|sfx={}|mastering={}",
                deliverable.display(),
                serde_json::to_string(&cfg.sound_effects)?,
                opts.mastering_profile
                    .as_deref()
                    .unwrap_or(movie_radio_render::mastering::DEFAULT_PROFILE)
            ),
        )]),
    );
    map.insert(
        input_class::VERIFICATION.to_string(),
        fingerprint(&[(
            "verification",
            format!(
                "verify={} mastering={} no_learn={}",
                opts.verify_quality,
                opts.mastering_profile
                    .as_deref()
                    .unwrap_or(movie_radio_render::mastering::DEFAULT_PROFILE),
                opts.no_learn
            ),
        )]),
    );
    Ok(map)
}

fn analysis_label(cfg: &AnalysisConfig) -> String {
    format!(
        "sr={} frame={} hangover={} merge={} min_speech={} min_non_voice={} \
         max_non_voice={:?} energy={} delta={} engine={}",
        cfg.sample_rate_hz,
        cfg.frame_ms,
        cfg.speech_hangover_ms,
        cfg.merge_gap_ms,
        cfg.min_speech_ms,
        cfg.min_non_voice_ms,
        cfg.max_non_voice_ms,
        cfg.energy_threshold,
        cfg.vad_threshold_delta,
        cfg.vad_engine
    )
}

fn credential_state(provider: &str) -> String {
    match PROVIDER_CREDENTIALS.iter().find(|(id, _)| *id == provider) {
        Some((_, env)) => format!(
            "env {env} {}",
            if std::env::var_os(env).is_some() {
                "present"
            } else {
                "MISSING"
            }
        ),
        None => "no credential mapping".to_string(),
    }
}

pub(super) fn print_graph(
    opts: &ProduceOptions,
    input: &InputIdentity,
    run_dir: &Path,
    checkpoint_path: &Path,
    deliverable: &Path,
    fingerprints: &BTreeMap<String, String>,
    voice: &VoiceSynthesisConfig,
    cache_decision: &str,
    checkpoint_decision: &str,
    audio_selection: &AudioTrackSelection,
) {
    let goal = goal_state(opts);
    let required = production::required_stages(&goal);
    println!("produce dry-run (full radio-play production)");
    println!("  input:        {}", opts.input.display());
    println!("  run dir:      {}", run_dir.display());
    println!("  checkpoint:   {}", checkpoint_path.display());
    println!("  deliverable:  {}", deliverable.display());
    if opts.verify_input_content {
        println!(
            "  input check:  content (streamed {} bytes once; shared by source fingerprint \
             and derived-cue cache metadata; extra I/O versus metadata mode)",
            input.size_bytes
        );
    } else {
        println!(
            "  input check:  metadata (0 media bytes streamed; path, size and mtime only; \
             pass --verify-input-content to stream the input once)"
        );
    }
    println!("  cue cache:    {cache_decision}");
    println!("  checkpoint:   {checkpoint_decision}");
    println!("  audio track:  {}", audio_selection.describe());
    println!(
        "  voice chain:  {} (language={} voice_id={})",
        voice.fallback_chain.join(" -> "),
        voice.language,
        voice.voice_id.as_deref().unwrap_or("<provider default>")
    );
    let mut credentialed = false;
    for provider in &voice.fallback_chain {
        let state = credential_state(provider);
        credentialed |= state.ends_with("present");
        println!("    {provider}: {state}");
    }
    if !credentialed {
        println!(
            "    WARNING: no voice provider in the chain has credentials; \
             synthesis will fail instead of shipping a silent deliverable"
        );
    }
    println!("  input classes:");
    for (class, hash) in fingerprints {
        println!("    {class:<13} {hash}");
    }
    println!("  stages ({} required):", required.len());
    for (i, stage) in required.iter().enumerate() {
        println!(
            "    {}/{} {:<20} action={} inputs={} artifacts={}",
            i + 1,
            required.len(),
            stage.name,
            stage.action,
            stage.inputs.join(","),
            stage.produces
        );
        println!("        requirements: {}", stage.requirements);
    }
    for stage in production::STAGES {
        if !required.iter().any(|s| s.name == stage.name) {
            println!("    skipped: {} (goal flag not set)", stage.name);
        }
    }
    println!(
        "  external work: one TTS request per narration script, to the first \
         provider in the chain that has credentials"
    );
}

/// Provider id → environment variable that must be set for it to serve work.
const PROVIDER_CREDENTIALS: &[(&str, &str)] = &[
    ("modal", movie_radio_voice::config::ENV_MODAL_TTS_ENDPOINT),
    (
        "elevenlabs",
        movie_radio_voice::config::ENV_ELEVENLABS_API_KEY,
    ),
    (
        "openai_compatible_sidecar",
        movie_radio_voice::config::ENV_OPENAI_COMPATIBLE_TTS_BASE_URL,
    ),
    ("kokoro", movie_radio_voice::config::ENV_KOKORO_ENDPOINT_URL),
];
