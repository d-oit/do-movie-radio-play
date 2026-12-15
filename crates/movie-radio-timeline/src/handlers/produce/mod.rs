//! `produce`: the resumable entry point for the complete radio-play workflow.
//!
//! Every stage of the shared production contract
//! (`movie_radio_goap::production::STAGES`) commits its artifacts to the run
//! directory and is recorded in `checkpoint.json` only after those artifacts
//! exist on disk. `--resume` therefore re-runs exactly the stages whose input
//! classes, stage version or artifacts changed.

use anyhow::{bail, Context, Result};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use tracing::{info, warn};

use movie_radio_goap::production::{self, artifacts, identify_input, Checkpoint, InputIdentity};
use movie_radio_goap::{PipelineContext, WorldState};
use movie_radio_types::{AnalysisConfig, AppConfig};
use movie_radio_voice::config::VoiceSynthesisConfig;

use super::cues::{CueOrigin, CueTuning};

mod graph;
mod observer;
mod validation;

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_resume;
#[cfg(test)]
mod tests_workflow;

use graph::{print_graph, run_fingerprints, FingerprintInputs};
use observer::{ensure_complete, print_summary, CheckpointObserver};
use validation::{effective_analysis_config, known_characters, validate_paths, validate_write_set};

const CHECKPOINT_FILE: &str = "checkpoint.json";
const LEARNING_STATE_FILE: &str = "learning_state.json";
/// Options for a `produce` run.
#[derive(Debug, Default, Clone)]
pub struct ProduceOptions {
    pub input: PathBuf,
    /// Deliverable path; defaults to `<run dir>/<stem>.radio-play.wav`.
    pub output: Option<PathBuf>,
    /// Existing checkpoint to continue from.
    pub resume: Option<PathBuf>,
    pub dry_run: bool,
    /// Adds the `verify_quality` (and `apply_learnings`) stages to the goal.
    pub verify_quality: bool,
    /// Reuse an existing timeline instead of extracting one.
    pub timeline: Option<PathBuf>,
    /// Dialogue cues for gap clipping.
    pub subtitles: Option<PathBuf>,
    /// Narration language (text and TTS).
    pub language: Option<String>,
    /// Gap confidence threshold (lower narrates more gaps).
    pub gap_confidence: Option<f32>,
    /// Do not derive dialogue cues when no subtitles are given.
    pub no_auto_cues: bool,
    /// Freeze learning adaptations.
    pub no_learn: bool,
    /// Mastering profile for normalization and quality validation.
    pub mastering_profile: Option<String>,
    /// Safety margin around derived (speech-to-text) dialogue cues.
    pub derived_cue_pad_ms: Option<u64>,
    /// Minimum VAD evidence a derived dialogue cue must carry.
    pub derived_cue_evidence_floor: Option<f32>,
}

pub fn handle_produce(opts: ProduceOptions, cfg: &AppConfig) -> Result<()> {
    run_produce(opts, cfg, None)
}

/// Shared body. `voice_orchestrator` replaces the chain built from the
/// environment, which lets tests and offline runs use deterministic providers.
pub(crate) fn run_produce(
    opts: ProduceOptions,
    cfg: &AppConfig,
    voice_orchestrator: Option<std::sync::Arc<movie_radio_voice::voice::SynthesisOrchestrator>>,
) -> Result<()> {
    validate_paths(&opts)?;
    let run_dir = run_dir(&opts);
    let checkpoint_path = opts
        .resume
        .clone()
        .unwrap_or_else(|| run_dir.join(CHECKPOINT_FILE));
    let deliverable = deliverable_path(&opts, &run_dir);
    let tuning =
        super::cues::resolve_cue_tuning(opts.derived_cue_pad_ms, opts.derived_cue_evidence_floor)?;
    validate_write_set(&opts, &run_dir, &checkpoint_path, &deliverable, tuning)?;
    tracing::info!(
        pad_ms = tuning.pad_ms,
        evidence_floor = tuning.evidence_floor,
        "derived-cue tuning"
    );
    let input = identify_input(&opts.input)?;
    let voice = build_voice_config(&opts);
    let goal = goal_state(&opts);
    let analysis = effective_analysis_config(cfg);
    let cache = run_dir.join("cues.srt");

    if opts.dry_run {
        let preview = super::cues::preview_cues(
            &opts.input,
            opts.subtitles.as_deref(),
            opts.language.as_deref(),
            &cache,
            !opts.no_auto_cues,
            tuning.evidence_floor,
        );
        let known_characters = known_characters(cfg);
        let fingerprint_inputs = FingerprintInputs {
            opts: &opts,
            input: &input,
            voice: &voice,
            deliverable: &deliverable,
            timeline: opts.timeline.as_deref(),
            cues: preview.cues.as_ref().map(|cues| cues.path.as_path()),
            cue_origin: preview.origin,
            tuning,
            config: cfg,
            analysis: &analysis,
            narrator: &cfg.narrator,
            known_characters: &known_characters,
        };
        let fingerprints = run_fingerprints(&fingerprint_inputs)?;
        print_graph(
            &opts,
            &run_dir,
            &checkpoint_path,
            &deliverable,
            &fingerprints,
            &voice,
        );
        return Ok(());
    }

    fs::create_dir_all(&run_dir)
        .with_context(|| format!("cannot create run directory {}", run_dir.display()))?;

    let (mut ctx, cue_origin) = build_context(
        &opts,
        &run_dir,
        deliverable.clone(),
        voice.clone(),
        cfg,
        &analysis,
        tuning,
        voice_orchestrator,
    )?;
    let fingerprint_inputs = FingerprintInputs {
        opts: &opts,
        input: &input,
        voice: &voice,
        deliverable: &deliverable,
        timeline: opts.timeline.as_deref(),
        cues: ctx.subtitles_path.as_deref(),
        cue_origin,
        tuning,
        config: cfg,
        analysis: &ctx.config,
        narrator: &cfg.narrator,
        known_characters: &ctx.visual.known_characters,
    };
    let fingerprints = run_fingerprints(&fingerprint_inputs)?;
    write_run_metadata(&run_dir, &ctx, &fingerprints, &goal, cfg)?;
    let mut checkpoint = open_checkpoint(&checkpoint_path, input, fingerprints.clone())?;
    let start = restore_reusable(&mut ctx, &mut checkpoint, &fingerprints, &goal);
    checkpoint.save(&checkpoint_path)?;

    info!("produce: executing the radio-play production contract");
    let observer = Box::new(CheckpointObserver::new(
        checkpoint,
        checkpoint_path.clone(),
        run_dir.clone(),
    ));
    let runtime = tokio::runtime::Runtime::new().context("cannot start async runtime")?;
    let outcome = runtime.block_on(production::run_contract(
        &mut ctx,
        start,
        goal,
        Some(observer),
    ));

    let saved = Checkpoint::load(&checkpoint_path).ok();
    if let Some(ref saved) = saved {
        print_summary(saved, &goal, &deliverable);
    }
    if let Some(err) = outcome.err() {
        if let Err(report_err) = generate_report(&run_dir) {
            warn!(error = %report_err, "failed to write the production report");
        }
        bail!(
            "produce failed: {err:#}\n  checkpoint kept at {}; continue with \
             `timeline produce --input {} --resume {}`",
            checkpoint_path.display(),
            opts.input.display(),
            checkpoint_path.display()
        );
    }
    let saved = saved.context("checkpoint disappeared during a successful run")?;
    ensure_complete(&saved, &goal)?;
    report_output(&ctx)?;
    let (manifest_path, report_path) = generate_report(&run_dir)?;
    println!("produce complete: {}", deliverable.display());
    println!("  manifest: {}", manifest_path.display());
    println!("  report:   {}", report_path.display());
    Ok(())
}

fn generate_report(run_dir: &Path) -> Result<(PathBuf, PathBuf)> {
    let manifest = production::build_manifest(run_dir)?;
    let paths = production::write_manifest_and_report(run_dir, &manifest)?;
    if let Some(credits) = production::write_credits(run_dir, &manifest)? {
        println!("  credits:  {}", credits.display());
    }
    Ok(paths)
}

/// Records the effective configuration before the first stage, so the manifest
/// can explain provider selection even when a later stage fails.
fn write_run_metadata(
    run_dir: &Path,
    ctx: &PipelineContext,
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
        input: identify_input(&ctx.movie_path)?,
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

/// Reports what the deliverable actually contains, so a run that found nothing
/// to narrate cannot be mistaken for a fully narrated radio play.
fn report_output(ctx: &PipelineContext) -> Result<()> {
    let gaps = ctx.gap_analysis.as_ref().map_or(0, |a| a.gaps.len());
    let scripts = ctx.scripts.as_ref().map_or(0, Vec::len);
    let clips = ctx.narration_audio.iter().filter(|a| a.is_some()).count();
    println!("produce output: gaps={gaps} narration_scripts={scripts} narration_clips={clips}");
    if scripts > 0 && clips == 0 {
        bail!("produce produced {scripts} narration scripts but no synthesized audio");
    }
    if scripts == 0 {
        println!(
            "  note: no gap met the confidence threshold; the deliverable keeps the source \
             audio, lower --gap-confidence to narrate more gaps"
        );
    }
    Ok(())
}

fn goal_state(opts: &ProduceOptions) -> WorldState {
    WorldState {
        radio_play_assembled: true,
        quality_verified: opts.verify_quality,
        learnings_applied: opts.verify_quality && !opts.no_learn,
        ..WorldState::default()
    }
}

fn run_dir(opts: &ProduceOptions) -> PathBuf {
    if let Some(resume) = &opts.resume {
        return resume
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .map_or_else(|| PathBuf::from("."), Path::to_path_buf);
    }
    let source = opts.output.as_ref().unwrap_or(&opts.input);
    let parent = source
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .map_or_else(|| PathBuf::from("."), Path::to_path_buf);
    let stem = source.file_stem().and_then(|s| s.to_str()).unwrap_or("out");
    parent.join(format!("produce_{stem}"))
}

fn deliverable_path(opts: &ProduceOptions, run_dir: &Path) -> PathBuf {
    opts.output.clone().unwrap_or_else(|| {
        let stem = opts
            .input
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("movie");
        run_dir.join(format!("{stem}.radio-play.wav"))
    })
}

fn build_voice_config(opts: &ProduceOptions) -> VoiceSynthesisConfig {
    let mut voice = VoiceSynthesisConfig::from_env();
    if let Some(language) = opts.language.as_ref().filter(|l| !l.trim().is_empty()) {
        voice.language = language.clone();
    }
    voice
}

fn build_context(
    opts: &ProduceOptions,
    run_dir: &Path,
    deliverable: PathBuf,
    voice: VoiceSynthesisConfig,
    cfg: &AppConfig,
    analysis: &AnalysisConfig,
    tuning: CueTuning,
    voice_orchestrator: Option<std::sync::Arc<movie_radio_voice::voice::SynthesisOrchestrator>>,
) -> Result<(PipelineContext, CueOrigin)> {
    let mut ctx = PipelineContext::new(opts.input.clone(), deliverable);
    ctx.config = analysis.clone();
    ctx.run_id = Some(movie_radio_goap::fallback_run_id(&ctx.movie_path));
    ctx.voice_config = Some(voice);
    ctx.visual.narrator_config = Some(cfg.narrator.clone());
    ctx.visual.known_characters = known_characters(cfg);
    ctx.voice_orchestrator = voice_orchestrator;
    ctx.gap_confidence = opts.gap_confidence;
    ctx.no_learn = opts.no_learn;
    if let Some(profile) = &opts.mastering_profile {
        if movie_radio_render::mastering::MasteringProfile::from_name(profile).is_none() {
            bail!(
                "unknown mastering profile '{profile}'; available: {}",
                movie_radio_render::mastering::MasteringProfile::available().join(", ")
            );
        }
        ctx.mastering_profile = profile.clone();
    }
    ctx.learning_state_path = Some(run_dir.join(LEARNING_STATE_FILE));
    if let Some(timeline) = &opts.timeline {
        info!(timeline = %timeline.display(), "using provided timeline");
        ctx.timeline = Some(movie_radio_io::json::read_timeline(timeline)?);
    }
    ctx.derived_cue_pad_ms = tuning.pad_ms;
    ctx.derived_cue_evidence_floor = tuning.evidence_floor;
    let cache = run_dir.join("cues.srt");
    let resolved = super::cues::resolve_cues_detailed(
        &ctx.movie_path,
        opts.subtitles.clone(),
        opts.language.as_deref(),
        &cache,
        !opts.no_auto_cues,
        tuning.evidence_floor,
    );
    ctx.subtitles_derived = resolved.cues.as_ref().is_some_and(|c| c.derived);
    ctx.subtitles_path = resolved.cues.map(|c| c.path);
    Ok((ctx, resolved.origin))
}

fn open_checkpoint(
    path: &Path,
    input: InputIdentity,
    fingerprints: BTreeMap<String, String>,
) -> Result<Checkpoint> {
    if !path.exists() {
        return Ok(Checkpoint::fresh(input, fingerprints));
    }
    let checkpoint = match Checkpoint::load(path) {
        Ok(checkpoint) => checkpoint,
        Err(err) => {
            warn!(error = %err, "unreadable checkpoint; starting a fresh run");
            return Ok(Checkpoint::fresh(input, fingerprints));
        }
    };
    if checkpoint.schema_version != movie_radio_goap::production::checkpoint::SCHEMA_VERSION {
        warn!(
            found = checkpoint.schema_version,
            expected = movie_radio_goap::production::checkpoint::SCHEMA_VERSION,
            "incompatible checkpoint schema; starting a fresh run"
        );
        return Ok(Checkpoint::fresh(input, fingerprints));
    }
    if checkpoint.input != input {
        warn!("source media changed since the checkpoint; re-running every stage");
        return Ok(Checkpoint::fresh(input, fingerprints));
    }
    Ok(checkpoint)
}

/// Restores every checkpointed stage that is still valid and returns the world
/// state the run continues from.
fn restore_reusable(
    ctx: &mut PipelineContext,
    checkpoint: &mut Checkpoint,
    fingerprints: &BTreeMap<String, String>,
    goal: &WorldState,
) -> WorldState {
    let required: Vec<&'static str> = production::required_stages(goal)
        .iter()
        .map(|stage| stage.name)
        .collect();
    let mut start = WorldState::default();
    for stage in production::STAGES {
        if !required.contains(&stage.name) {
            if checkpoint.stages.contains_key(stage.name)
                && !checkpoint.is_stage_valid(stage, fingerprints)
            {
                checkpoint.invalidate_from(stage.name);
            }
            checkpoint.record_outcome(stage.name, "skipped: not required by this run");
            continue;
        }
        if checkpoint.is_stage_valid(stage, fingerprints) {
            let usable = checkpoint
                .stages
                .get(stage.name)
                .map(|record| artifacts::restore_stage_artifacts(ctx, stage, &record.artifacts));
            match usable {
                Some(Ok(())) => {
                    checkpoint.record_outcome(stage.name, "reused");
                    stage.flag.set_in(&mut start);
                    continue;
                }
                Some(Err(err)) => {
                    warn!(stage = stage.name, error = %err, "checkpointed artifact unusable; re-running stage");
                }
                None => {}
            }
        }
        checkpoint.invalidate_from(stage.name);
        break;
    }
    checkpoint.fingerprints = fingerprints.clone();
    start
}
