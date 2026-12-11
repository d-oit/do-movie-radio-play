//! Narration stage selection: visual, LLM-backed or deterministic acoustic.
//!
//! Kept out of `actions.rs` so the action stays a thin GOAP step and every
//! path returns the same report shape for the caller to persist.

use std::path::Path;
use std::sync::Arc;

use anyhow::Result;
use movie_radio_pipeline::narrator::build_narrator_backend;
use movie_radio_types::{
    parse_narrator_style, DiarizationTrack, NarratorConfig, NarratorParams, TimelineOutput,
    VisualGap,
};

use super::llm::{self, LlmNarrationReport, LlmNarrator, ProviderBackend, PROMPT_VERSION};
use super::speakers::attach_speaker_context;
use super::visual::{VisualNarrationReport, VisualNarrator};
use super::{NarrationEvidence, NarrationGenerator, NarrationScript};

pub struct NarrationStageOutcome {
    pub scripts: Vec<NarrationScript>,
    pub visual_report: Option<VisualNarrationReport>,
    pub llm_report: Option<LlmNarrationReport>,
}

pub async fn generate(
    generator: &NarrationGenerator,
    config: &NarratorConfig,
    known_characters: &[String],
    movie_path: &Path,
    timeline: &TimelineOutput,
    gaps: &[VisualGap],
    diarization: Option<&DiarizationTrack>,
) -> Result<NarrationStageOutcome> {
    let mut outcome = select_and_generate(
        generator,
        config,
        known_characters,
        movie_path,
        timeline,
        gaps,
        diarization,
    )
    .await?;
    if let Some(track) = diarization {
        attach_speaker_context(&mut outcome.scripts, track);
    }
    Ok(outcome)
}

async fn select_and_generate(
    generator: &NarrationGenerator,
    config: &NarratorConfig,
    known_characters: &[String],
    movie_path: &Path,
    timeline: &TimelineOutput,
    gaps: &[VisualGap],
    diarization: Option<&DiarizationTrack>,
) -> Result<NarrationStageOutcome> {
    if config.visual.provider != "none" {
        return generate_visual(
            generator,
            config,
            known_characters,
            movie_path,
            timeline,
            gaps,
        )
        .await;
    }
    if config.llm.enabled || llm_credential_present(config) {
        return generate_llm(generator, config, timeline, gaps, diarization).await;
    }
    Ok(NarrationStageOutcome {
        scripts: generator.generate(timeline, gaps)?,
        visual_report: None,
        llm_report: None,
    })
}

/// ADR-130 addendum: a run with a configured provider credential (ADR-131
/// allowlist) opts into the structured LLM narration without a separate
/// `narrator.llm.enabled` flag. Without a credential the deterministic
/// template path stays the default, unchanged; on provider failure the
/// labelled acoustic fallback still produces a complete deliverable.
fn llm_credential_present(config: &NarratorConfig) -> bool {
    match config.backend.as_str() {
        "openrouter" => std::env::var(&config.openrouter.api_key_env)
            .map(|key| !key.trim().is_empty())
            .unwrap_or(false),
        "ollama_local" => true,
        _ => false,
    }
}

async fn generate_visual(
    generator: &NarrationGenerator,
    config: &NarratorConfig,
    known_characters: &[String],
    movie_path: &Path,
    timeline: &TimelineOutput,
    gaps: &[VisualGap],
) -> Result<NarrationStageOutcome> {
    let narrator = VisualNarrator::new(config.visual.clone(), &generator.language)
        .with_known_characters(known_characters.to_vec());
    match narrator.generate(movie_path, timeline, gaps).await {
        Ok(outcome) => Ok(NarrationStageOutcome {
            scripts: outcome.scripts,
            visual_report: Some(outcome.report),
            llm_report: None,
        }),
        Err(error) => {
            tracing::warn!(
                error = %error,
                "visual narration stage failed; using labelled acoustic fallback"
            );
            let reason = format!("visual stage failed: {error}");
            Ok(NarrationStageOutcome {
                scripts: labelled_fallback(generator, timeline, gaps, &reason)?,
                visual_report: None,
                llm_report: None,
            })
        }
    }
}

async fn generate_llm(
    generator: &NarrationGenerator,
    config: &NarratorConfig,
    timeline: &TimelineOutput,
    gaps: &[VisualGap],
    diarization: Option<&DiarizationTrack>,
) -> Result<NarrationStageOutcome> {
    let model = configured_model(config);
    let backend = match build_narrator_backend(config) {
        Ok(backend) => backend,
        Err(error) => {
            tracing::warn!(
                error = %error,
                "LLM narration backend unavailable; using labelled acoustic fallback"
            );
            let reason = format!("llm backend unavailable: {error}");
            let scripts = labelled_fallback(generator, timeline, gaps, &reason)?;
            return Ok(NarrationStageOutcome {
                llm_report: Some(LlmNarrationReport {
                    prompt_version: PROMPT_VERSION.to_string(),
                    provider: config.backend.clone(),
                    model,
                    accepted: 0,
                    rejected: 0,
                    fallback: scripts.len(),
                    windows: Vec::new(),
                }),
                scripts,
                visual_report: None,
            });
        }
    };
    let params = narrator_params(config, &generator.language);
    let provider = Arc::new(ProviderBackend::new(backend, &config.backend, &model));
    let narrator = LlmNarrator::new(provider, config.llm.max_attempts);
    let outcome = llm::generate_scripts(
        generator,
        &narrator,
        &config.style,
        &params,
        timeline,
        gaps,
        diarization,
    )
    .await?;
    Ok(NarrationStageOutcome {
        scripts: outcome.scripts,
        visual_report: None,
        llm_report: Some(outcome.report),
    })
}

fn narrator_params(config: &NarratorConfig, language: &str) -> NarratorParams {
    NarratorParams {
        language: language.to_string(),
        style: parse_narrator_style(&config.style),
        max_tokens: config.max_tokens,
        temperature: config.temperature,
        model: None,
        system_prompt_override: None,
    }
}

fn configured_model(config: &NarratorConfig) -> String {
    match config.backend.as_str() {
        "openrouter" => config.openrouter.model.clone(),
        "ollama_local" => config.ollama_local.model.clone(),
        _ => String::new(),
    }
}

fn labelled_fallback(
    generator: &NarrationGenerator,
    timeline: &TimelineOutput,
    gaps: &[VisualGap],
    reason: &str,
) -> Result<Vec<NarrationScript>> {
    let mut scripts = generator.generate(timeline, gaps)?;
    for script in &mut scripts {
        script.evidence = NarrationEvidence::AudioOnly {
            reason: reason.to_string(),
        };
    }
    Ok(scripts)
}

#[cfg(test)]
mod stage_tests {
    use super::*;
    use movie_radio_types::{
        GapTrend, NarratorLlmConfig, NarratorOpenRouterConfig, Segment, SegmentKind,
    };

    fn timeline() -> TimelineOutput {
        TimelineOutput {
            file: "movie.mkv".to_string(),
            analysis_sample_rate: 16_000,
            frame_ms: 20,
            segments: vec![Segment {
                start_ms: 0,
                end_ms: 6_000,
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
            start_ms: 0,
            end_ms: 6_000,
            confidence: 0.9,
            reason: "long pause".to_string(),
            priority: 1,
            tags: vec!["ambience".to_string()],
            trend: Some(GapTrend::Rising),
        }
    }

    #[test]
    fn openrouter_credential_presence_follows_env_var() {
        let config = NarratorConfig {
            backend: "openrouter".to_string(),
            openrouter: NarratorOpenRouterConfig {
                api_key_env: "STAGE_TEST_OPENROUTER_KEY".to_string(),
                ..NarratorOpenRouterConfig::default()
            },
            ..NarratorConfig::default()
        };

        std::env::remove_var("STAGE_TEST_OPENROUTER_KEY");
        assert!(!llm_credential_present(&config));

        std::env::set_var("STAGE_TEST_OPENROUTER_KEY", "  ");
        assert!(!llm_credential_present(&config));

        std::env::set_var("STAGE_TEST_OPENROUTER_KEY", "sk-or-test");
        assert!(llm_credential_present(&config));
        std::env::remove_var("STAGE_TEST_OPENROUTER_KEY");
    }

    #[test]
    fn ollama_local_needs_no_key_and_unknown_backend_is_never_auto_enabled() {
        let config = NarratorConfig {
            backend: "ollama_local".to_string(),
            ..NarratorConfig::default()
        };
        assert!(llm_credential_present(&config));

        let unknown = NarratorConfig {
            backend: "mystery".to_string(),
            ..NarratorConfig::default()
        };
        assert!(!llm_credential_present(&unknown));
    }

    #[tokio::test]
    async fn credential_auto_enables_llm_path_and_provider_failure_still_delivers() {
        let config = NarratorConfig {
            backend: "openrouter".to_string(),
            openrouter: NarratorOpenRouterConfig {
                api_key_env: "LLM_TESTS_OPENROUTER_KEY".to_string(),
                base_url: "http://127.0.0.1:9/v1".to_string(),
                ..NarratorOpenRouterConfig::default()
            },
            llm: NarratorLlmConfig {
                enabled: false,
                ..NarratorLlmConfig::default()
            },
            ..NarratorConfig::default()
        };
        std::env::set_var("LLM_TESTS_OPENROUTER_KEY", "sk-or-test");

        let generator = NarrationGenerator::default();
        let outcome = generate(
            &generator,
            &config,
            &[],
            Path::new("unused.mkv"),
            &timeline(),
            &[gap()],
            None,
        )
        .await
        .expect("stage outcome");

        assert_eq!(
            outcome.scripts.len(),
            1,
            "fallback must still narrate every gap"
        );
        assert!(matches!(
            &outcome.scripts[0].evidence,
            NarrationEvidence::AudioOnly { .. }
        ));
        let report = outcome
            .llm_report
            .as_ref()
            .expect("llm report records the fallback provenance");
        assert_eq!(report.fallback, 1);
        assert_eq!(report.accepted, 0);
        std::env::remove_var("LLM_TESTS_OPENROUTER_KEY");
    }
}
