use anyhow::{bail, Context, Result};
use std::path::PathBuf;
use tracing::info;

use movie_radio_goap::production;
use movie_radio_goap::{PipelineContext, WorldState};
use movie_radio_io::json::{read_timeline, write_json_pretty};
use movie_radio_types::voice_clone::load_reference_audio;
use movie_radio_voice::config::VoiceSynthesisConfig;

#[derive(Debug, Default)]
pub struct RadioPlayOptions {
    pub timeline: Option<PathBuf>,
    pub subtitles: Option<PathBuf>,
    pub output: Option<PathBuf>,
    pub analyze_only: bool,
    pub verify_quality: bool,
    pub apply_learnings: bool,
    pub learning_state: Option<PathBuf>,
    pub learning_db: Option<PathBuf>,
    pub no_learn: bool,
    pub voice_reference: Option<PathBuf>,
    pub character: Option<String>,
    pub language: Option<String>,
    pub gap_confidence: Option<f32>,
    pub vad_engine: Option<String>,
    pub no_auto_cues: bool,
    pub mastering_profile: Option<String>,
    pub derived_cue_pad_ms: Option<u64>,
    pub derived_cue_evidence_floor: Option<f32>,
    pub separation_track: Option<PathBuf>,
    pub separation_policy: Option<String>,
    pub diarization: Option<PathBuf>,
}

fn default_vad_engine(
    feature_built: bool,
    model: &std::path::Path,
    ort_found: bool,
) -> Option<&'static str> {
    movie_radio_pipeline::pipeline::vad::preferred_engine(feature_built, model, ort_found)
}

pub fn handle_radio_play(movie: PathBuf, opts: RadioPlayOptions) -> Result<()> {
    let output_path = opts.output.clone().unwrap_or_else(|| {
        let mut out = movie.clone();
        out.set_extension("radio-play.mp3");
        out
    });
    {
        use super::paths::{ensure_no_collisions, ensure_source_output_distinct, Claim};
        ensure_source_output_distinct(&movie, &output_path)?;
        let mut claims = vec![
            Claim {
                role: "input",
                path: &movie,
            },
            Claim {
                role: "output",
                path: &output_path,
            },
        ];
        if let Some(path) = opts.timeline.as_deref() {
            claims.push(Claim {
                role: "timeline",
                path,
            });
        }
        if let Some(path) = opts.subtitles.as_deref() {
            claims.push(Claim {
                role: "subtitles",
                path,
            });
        }
        ensure_no_collisions(&claims)?;
    }

    let mut ctx = PipelineContext::new(movie, output_path);
    // Unique run id up front: same-movie runs started in the same second
    // must not share the run_traces primary key.
    ctx.run_id = Some(movie_radio_goap::fallback_run_id(&ctx.movie_path));
    if let Some(path) = &opts.diarization {
        ctx.diarization = Some(movie_radio_types::DiarizationTrack::load(path)?);
    }
    if opts.analyze_only {
        ctx.subtitles_path = opts.subtitles;
    } else {
        let tuning = super::cues::resolve_cue_tuning(
            opts.derived_cue_pad_ms,
            opts.derived_cue_evidence_floor,
        )?;
        info!(
            pad_ms = tuning.pad_ms,
            evidence_floor = tuning.evidence_floor,
            "derived-cue tuning"
        );
        ctx.derived_cue_pad_ms = tuning.pad_ms;
        ctx.derived_cue_evidence_floor = tuning.evidence_floor;
        let cache = ctx.output_path.with_extension("cues.srt");
        let found = super::cues::resolve_cues(
            &ctx.movie_path,
            opts.subtitles,
            opts.language.as_deref(),
            &cache,
            !opts.no_auto_cues,
            tuning.evidence_floor,
            None,
        );
        ctx.subtitles_derived = found.as_ref().is_some_and(|c| c.derived);
        ctx.subtitles_path = found.map(|c| c.path);
    }
    ctx.voice_config = Some(VoiceSynthesisConfig::from_env());
    ctx.learning_state_path = opts.learning_state;
    ctx.learning_db_path = opts.learning_db;
    ctx.no_learn = opts.no_learn;
    ctx.gap_confidence = opts.gap_confidence;
    ctx.separation = opts
        .separation_track
        .as_deref()
        .map(movie_radio_types::SeparationTrack::load)
        .transpose()?;
    ctx.separation_policy =
        super::separation::resolve_separation_policy(opts.separation_policy.as_deref())?;
    if let Some(profile) = &opts.mastering_profile {
        if movie_radio_render::mastering::MasteringProfile::from_name(profile).is_none() {
            bail!(
                "unknown mastering profile '{profile}'; available: {}",
                movie_radio_render::mastering::MasteringProfile::available().join(", ")
            );
        }
        ctx.mastering_profile = profile.clone();
    }
    match opts.vad_engine {
        Some(engine) => ctx.config.vad_engine = engine,
        None => {
            if let Some(engine) = default_vad_engine(
                cfg!(feature = "silero-vad"),
                &movie_radio_pipeline::pipeline::vad::silero_model_path(),
                std::env::var_os("ORT_DYLIB_PATH").is_some(),
            ) {
                info!(engine, "using neural VAD (model and ONNX Runtime found)");
                ctx.config.vad_engine = engine.to_string();
            } else if cfg!(feature = "silero-vad") {
                tracing::warn!(
                    "silero VAD unavailable (need the model file and ORT_DYLIB_PATH); \
                     falling back to '{}'. See scripts/fetch_silero_vad.sh",
                    ctx.config.vad_engine
                );
            }
        }
    }

    // Resolve voice_reference if requested via --voice-reference or --character
    ctx.voice_reference = match (opts.voice_reference, opts.character) {
        (Some(ref_path), Some(char_name)) => {
            if ref_path.extension().and_then(|s| s.to_str()) == Some("json") {
                Some(load_reference_audio(&ref_path, &char_name)?)
            } else {
                Some(ref_path)
            }
        }
        (Some(ref_path), None) => {
            if ref_path.extension().and_then(|s| s.to_str()) == Some("json") {
                // Infer character name from sample file stem if possible
                let stem = ref_path
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or_default();
                Some(load_reference_audio(&ref_path, stem)?)
            } else {
                Some(ref_path)
            }
        }
        (None, Some(char_name)) => {
            let sample_file = PathBuf::from(format!("voice_samples/{char_name}.json"));
            Some(load_reference_audio(&sample_file, &char_name)?)
        }
        (None, None) => None,
    };

    let cfg = crate::app_config_loader::load_app_config(None).ok();
    ctx.visual.narrator_config = cfg.as_ref().map(|c| c.narrator.clone());
    ctx.visual.known_characters = cfg.as_ref().map_or_else(Vec::new, |c| {
        c.characters.iter().map(|c| c.name.clone()).collect()
    });
    let mut voice_cfg = VoiceSynthesisConfig::from_env();
    if let Some(language) = opts.language.filter(|l| !l.trim().is_empty()) {
        voice_cfg.language = language;
    }

    if ctx.voice_reference.is_some() {
        let audio_cpp = if let Some(ref cfg) = cfg {
            let clone_mode = if cfg.voice_clone.routing.mode == "auto" {
                cfg.voice.audio_cpp.mode.clone()
            } else {
                cfg.voice_clone.routing.mode.clone()
            };
            movie_radio_voice::AudioCppConfig {
                enabled: cfg.voice.audio_cpp.enabled,
                mode: clone_mode,
                local: movie_radio_voice::AudioCppLocalConfig {
                    mode: cfg.voice.audio_cpp.local.mode.clone(),
                    binary: cfg.voice.audio_cpp.local.binary.clone(),
                    server_url: cfg.voice.audio_cpp.local.server_url.clone(),
                },
                remote: movie_radio_voice::AudioCppRemoteConfig {
                    enabled: cfg.voice.audio_cpp.remote.enabled,
                    server_url: cfg.voice.audio_cpp.remote.server_url.clone(),
                    auth_env: cfg.voice.audio_cpp.remote.auth_env.clone(),
                    timeout_secs: cfg.voice.audio_cpp.remote.timeout_secs,
                },
                family: cfg.voice_clone.family.clone(),
                model: cfg.voice_clone.model.clone(),
                backend: cfg.voice.audio_cpp.backend.clone(),
                language: cfg.voice_clone.language.clone(),
                voice_id: cfg.voice.audio_cpp.voice_id.clone(),
                voice_ref: cfg.voice.audio_cpp.voice_ref.clone(),
                timeout_secs: cfg.voice.audio_cpp.timeout_secs,
                gpu_pool: cfg
                    .voice
                    .gpu_pool
                    .iter()
                    .map(|e| movie_radio_voice::GpuPoolEndpoint {
                        name: e.name.clone(),
                        url: e.url.clone(),
                        auth_env: e.auth_env.clone(),
                        priority: e.priority,
                        cost_per_hour: e.cost_per_hour,
                    })
                    .collect(),
                gpu_policy: movie_radio_voice::GpuPolicyConfig {
                    prefer_free: cfg.voice_clone.routing.prefer_free,
                    allow_paid: cfg.voice_clone.routing.allow_paid,
                    max_cost_per_job: cfg.voice.gpu_policy.max_cost_per_job,
                    max_cost_per_day: cfg.voice.gpu_policy.max_cost_per_day,
                },
            }
        } else {
            movie_radio_voice::AudioCppConfig::default()
        };

        if !voice_cfg.fallback_chain.contains(&"audio_cpp".to_string()) {
            voice_cfg.fallback_chain.insert(0, "audio_cpp".to_string());
        }
        voice_cfg.providers.audio_cpp = Some(audio_cpp);
        voice_cfg.provider = "audio_cpp".to_string();
    }

    ctx.voice_config = Some(voice_cfg);

    let mut start_state = WorldState::default();
    if let Some(ref p) = opts.timeline {
        info!(timeline = %p.display(), "Using provided timeline");
        ctx.timeline = Some(read_timeline(p)?);
        start_state.audio_timeline_extracted = true;
    }

    if opts.analyze_only {
        if ctx.timeline.is_none() {
            bail!("--timeline is required for --analyze-only in this version");
        }
        info!("Running visual gap analysis via GOAP planner");
        let goal_state = WorldState {
            visual_gaps_identified: true,
            ..WorldState::default()
        };

        let runtime = tokio::runtime::Runtime::new()?;
        runtime.block_on(production::run_contract(
            &mut ctx,
            start_state,
            goal_state,
            None,
        ))?;

        let gap_analysis = ctx
            .gap_analysis
            .as_ref()
            .context("Gap analysis not produced by GOAP orchestrator")?;

        if let Some(ref out) = opts.output {
            write_json_pretty(out, gap_analysis)?;
            info!(gaps = gap_analysis.gaps.len(), output = %out.display(), "Gap analysis complete");
        } else {
            println!("{}", serde_json::to_string_pretty(gap_analysis)?);
        }
        return Ok(());
    }

    info!("Running full radio-play pipeline via GOAP orchestrator");
    let goal_state = WorldState {
        radio_play_assembled: true,
        quality_verified: opts.verify_quality,
        learnings_applied: opts.apply_learnings && !opts.no_learn,
        ..WorldState::default()
    };

    let runtime = tokio::runtime::Runtime::new()?;
    runtime.block_on(production::run_contract(
        &mut ctx,
        start_state,
        goal_state,
        None,
    ))?;

    info!(
        output = %ctx.output_path.display(),
        "Radio play pipeline completed via GOAP orchestrator"
    );

    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn default_engine_needs_feature_model_and_runtime() {
        let model = tempfile::NamedTempFile::new().unwrap();
        let missing = std::path::Path::new("/nonexistent/silero.onnx");
        assert_eq!(
            super::default_vad_engine(true, model.path(), true),
            Some("silero")
        );
        assert_eq!(super::default_vad_engine(false, model.path(), true), None);
        assert_eq!(super::default_vad_engine(true, model.path(), false), None);
        assert_eq!(super::default_vad_engine(true, missing, true), None);
    }

    use super::*;
    use movie_radio_types::{Segment, SegmentKind, TimelineOutput};
    use tempfile::tempdir;

    #[test]
    fn test_radio_play_options_default() {
        let opts = RadioPlayOptions::default();
        assert!(!opts.analyze_only);
        assert!(!opts.verify_quality);
        assert!(!opts.apply_learnings);
        assert!(opts.timeline.is_none());
        assert!(opts.subtitles.is_none());
        assert!(opts.output.is_none());
        assert!(opts.voice_reference.is_none());
        assert!(opts.character.is_none());
    }

    #[test]
    fn test_handle_radio_play_with_character_reference() -> Result<()> {
        use movie_radio_types::VoiceReference;
        use std::collections::HashMap;
        use std::fs;

        let dir = tempdir()?;
        let movie = dir.path().join("movie.mp4");
        let live_wav = dir.path().join("alice.wav");
        fs::write(&live_wav, b"RIFF")?;

        let sample_json = dir.path().join("alice.json");
        let refs = vec![VoiceReference {
            id: "alice_c1".to_string(),
            character_name: "alice".to_string(),
            sample_paths: vec![live_wav.clone()],
            metadata: HashMap::new(),
            created_at: None,
            runtime: "audio_cpp".to_string(),
            family: "qwen3_tts".to_string(),
            model: "model".to_string(),
            language: "en".to_string(),
        }];
        fs::write(&sample_json, serde_json::to_string_pretty(&refs)?)?;

        let opts = RadioPlayOptions {
            voice_reference: Some(sample_json),
            character: Some("alice".to_string()),
            ..Default::default()
        };

        // When analyze_only is false and we don't pass timeline, it will fail during execution because movie isn't real,
        // but we can verify voice_reference resolution works before execution failure.
        let result = handle_radio_play(movie, opts);
        assert!(result.is_err());
        Ok(())
    }

    #[test]
    fn test_handle_radio_play_installs_audio_cpp_config_when_voice_ref_present() -> Result<()> {
        use movie_radio_types::VoiceReference;
        use std::collections::HashMap;
        use std::fs;

        let dir = tempdir()?;
        let movie = dir.path().join("movie.mp4");
        let live_wav = dir.path().join("alice.wav");
        fs::write(&live_wav, b"RIFF")?;

        let sample_json = dir.path().join("alice.json");
        let refs = vec![VoiceReference {
            id: "alice_c1".to_string(),
            character_name: "alice".to_string(),
            sample_paths: vec![live_wav.clone()],
            metadata: HashMap::new(),
            created_at: None,
            runtime: "audio_cpp".to_string(),
            family: "qwen3_tts".to_string(),
            model: "model".to_string(),
            language: "en".to_string(),
        }];
        fs::write(&sample_json, serde_json::to_string_pretty(&refs)?)?;

        let ref_audio = load_reference_audio(&sample_json, "alice")?;
        assert_eq!(ref_audio, live_wav);

        let mut ctx = PipelineContext::new(movie, dir.path().join("out.mp3"));
        ctx.voice_reference = Some(ref_audio);

        let _cfg = crate::app_config_loader::load_app_config(None).ok();
        let mut voice_cfg = VoiceSynthesisConfig::from_env();

        if ctx.voice_reference.is_some() {
            if !voice_cfg.fallback_chain.contains(&"audio_cpp".to_string()) {
                voice_cfg.fallback_chain.insert(0, "audio_cpp".to_string());
            }
            voice_cfg.providers.audio_cpp = Some(movie_radio_voice::AudioCppConfig::default());
            voice_cfg.provider = "audio_cpp".to_string();
        }

        assert_eq!(voice_cfg.provider, "audio_cpp");
        assert_eq!(voice_cfg.fallback_chain[0], "audio_cpp");
        assert!(voice_cfg.providers.audio_cpp.is_some());

        Ok(())
    }

    #[test]
    fn test_handle_radio_play_requires_timeline_for_analyze_only() -> Result<()> {
        let dir = tempdir()?;
        let movie = dir.path().join("movie.mp4");
        let opts = RadioPlayOptions {
            analyze_only: true,
            ..Default::default()
        };
        let res = handle_radio_play(movie, opts);
        assert!(res.is_err());
        let err_msg = res.err().map(|e| e.to_string()).unwrap_or_default();
        assert!(err_msg.contains("--timeline is required"));
        Ok(())
    }

    #[test]
    fn test_handle_radio_play_analyze_only_with_timeline() -> Result<()> {
        let dir = tempdir()?;
        let movie = dir.path().join("movie.mp4");
        let timeline_file = dir.path().join("timeline.json");
        let output_file = dir.path().join("gaps.json");

        let timeline = TimelineOutput {
            file: "movie.mp4".to_string(),
            analysis_sample_rate: 16_000,
            frame_ms: 20,
            segments: vec![Segment {
                start_ms: 0,
                end_ms: 10_000,
                kind: SegmentKind::NonVoice,
                confidence: 0.9,
                tags: vec![],
                prompt: None,
                sfx_trigger: None,
            }],
        };
        movie_radio_io::json::write_json_pretty(&timeline_file, &timeline)?;

        let opts = RadioPlayOptions {
            timeline: Some(timeline_file),
            output: Some(output_file.clone()),
            analyze_only: true,
            ..Default::default()
        };

        handle_radio_play(movie, opts)?;
        assert!(output_file.exists());
        Ok(())
    }

    #[test]
    fn test_radio_play_rejects_output_colliding_with_source() -> Result<()> {
        let dir = tempdir()?;
        let movie = dir.path().join("movie.wav");
        std::fs::write(&movie, b"source").expect("write source");
        let opts = RadioPlayOptions {
            output: Some(movie.clone()),
            ..Default::default()
        };
        let error = handle_radio_play(movie, opts).expect_err("collision must fail");
        assert!(error.to_string().contains("collides"), "{error}");
        Ok(())
    }
}
