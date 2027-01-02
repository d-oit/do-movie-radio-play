//! Run metadata recorded before the first production stage.

use anyhow::Result;
use std::collections::BTreeMap;
use std::path::Path;

use movie_radio_goap::production::{self, Checkpoint, InputIdentity};
use movie_radio_goap::{PipelineContext, WorldState};
use movie_radio_types::AppConfig;

/// Records the effective configuration so the manifest can explain the run
/// even when a later stage fails.
pub(super) fn write_run_metadata(
    run_dir: &Path,
    ctx: &PipelineContext,
    input: &InputIdentity,
    verification: &str,
    fingerprints: &BTreeMap<String, String>,
    goal: &WorldState,
    cfg: &AppConfig,
) -> Result<()> {
    let voice = ctx.voice_config.as_ref();
    let mut tts_models = BTreeMap::new();
    if let Some(voice) = voice {
        if let Some(provider) = &voice.providers.elevenlabs {
            tts_models.insert("elevenlabs".to_string(), provider.model.clone());
        }
        if let Some(provider) = &voice.providers.openai_compatible_sidecar {
            tts_models.insert(
                "openai_compatible_sidecar".to_string(),
                provider.model.clone(),
            );
        }
        if let Some(provider) = &voice.providers.kokoro {
            tts_models.insert(
                "kokoro".to_string(),
                provider.model_path.display().to_string(),
            );
        }
        if let Some(provider) = &voice.providers.orpheus {
            tts_models.insert(
                "orpheus".to_string(),
                provider.model_path.display().to_string(),
            );
        }
        if let Some(provider) = &voice.providers.audio_cpp {
            if !provider.model.is_empty() {
                tts_models.insert("audio_cpp".to_string(), provider.model.clone());
            }
        }
    }
    let mut sfx_providers = Vec::new();
    if cfg.sound_effects.enabled {
        if !cfg.sound_effects.local.root.is_empty() {
            sfx_providers.push("local".to_string());
        }
        if cfg.sound_effects.freesound.enabled {
            sfx_providers.push("freesound".to_string());
        }
        if cfg.sound_effects.ai_generate.enabled {
            sfx_providers.push(format!(
                "ai_generate:{}",
                cfg.sound_effects.ai_generate.provider
            ));
        }
    }
    let parts: Vec<(&str, String)> = fingerprints
        .iter()
        .map(|(key, value)| (key.as_str(), value.clone()))
        .collect();
    let metadata = production::RunMetadata {
        schema_version: movie_radio_goap::production::manifest::MANIFEST_SCHEMA_VERSION,
        run_id: ctx.run_id.clone().unwrap_or_default(),
        created_unix_ms: movie_radio_goap::production::checkpoint::now_unix_ms(),
        input: input.clone(),
        input_verification: verification.to_string(),
        config_hash: production::fingerprint(&parts),
        vad_engine: ctx.config.vad_engine.clone(),
        vad_model: if ctx.config.vad_engine == "silero" {
            movie_radio_pipeline::pipeline::vad::silero_model_path()
                .display()
                .to_string()
        } else {
            String::new()
        },
        cue_source: match (&ctx.subtitles_path, ctx.subtitles_derived) {
            (Some(_), true) => "derived".to_string(),
            (Some(_), false) => "subtitles".to_string(),
            (None, _) => "none".to_string(),
        },
        language: voice.map_or_else(String::new, |voice| voice.language.clone()),
        narrator_provider: voice.map_or_else(String::new, |voice| voice.provider.clone()),
        tts_fallback_chain: voice.map_or_else(Vec::new, |voice| voice.fallback_chain.clone()),
        tts_models,
        sfx_providers,
        sfx_assets: Vec::new(),
        mastering_profile: ctx.mastering_profile.clone(),
        goal_stages: production::required_stages(goal)
            .iter()
            .map(|stage| stage.name.to_string())
            .collect(),
        max_cost_per_run_usd: voice.map_or(0.0, |voice| voice.max_cost_per_run_usd),
    };
    production::write_run_metadata(run_dir, &metadata)
}

pub(super) fn describe_checkpoint_decision(
    checkpoint_path: &Path,
    input: &InputIdentity,
    verified: bool,
) -> String {
    if !checkpoint_path.exists() {
        return "none yet; a fresh checkpoint will be created".to_string();
    }
    let checkpoint = match Checkpoint::load(checkpoint_path) {
        Ok(checkpoint) => checkpoint,
        Err(_) => return "unreadable; a fresh checkpoint will be created".to_string(),
    };
    if checkpoint.schema_version != production::checkpoint::SCHEMA_VERSION {
        return "incompatible schema; a fresh checkpoint will be created".to_string();
    }
    if !checkpoint.input.matches_metadata(input) {
        return "source metadata changed; all stages will rerun".to_string();
    }
    match (&checkpoint.input.content_digest, &input.content_digest) {
        (None, Some(_)) => {
            "metadata-only checkpoint; --verify-input-content will rebuild source-dependent work once"
                .to_string()
        }
        (Some(old), Some(new)) if old != new => {
            "source content differs; all stages will rerun".to_string()
        }
        (Some(_), None) => {
            "content-verified checkpoint; metadata-only mode will rebuild source-dependent work"
                .to_string()
        }
        _ if !verified => "metadata match; reusable stages will be reused".to_string(),
        _ => "verified content match; reusable stages will be reused".to_string(),
    }
}
