//! Run-path validation and effective configuration helpers for `produce`.

use anyhow::{bail, Context, Result};
use std::path::{Path, PathBuf};

use super::super::cues::CueTuning;
use super::super::paths::{self, Claim};
use super::{ProduceOptions, LEARNING_STATE_FILE};
use movie_radio_pipeline::pipeline::decode::{resolve_audio_track, AudioTrackSelection};
use movie_radio_types::{AnalysisConfig, AppConfig};

pub(super) fn resolve_source_audio_track(
    path: &Path,
    requested: Option<usize>,
) -> Result<AudioTrackSelection> {
    resolve_audio_track(path, requested)
        .with_context(|| format!("cannot resolve source audio track for {}", path.display()))
}

pub(super) fn validate_paths(opts: &ProduceOptions) -> Result<()> {
    let candidates = [
        ("input", Some(&opts.input)),
        ("output", opts.output.as_ref()),
        ("resume", opts.resume.as_ref()),
        ("timeline", opts.timeline.as_ref()),
        ("subtitles", opts.subtitles.as_ref()),
    ];
    for (field, path) in candidates {
        if let Some(path) = path {
            if path.to_string_lossy().contains("..") {
                bail!("{field} path must not contain ..");
            }
        }
    }
    Ok(())
}

const RESERVED_RUN_ARTIFACTS: &[&str] = &[
    LEARNING_STATE_FILE,
    "decoded.wav",
    "timeline.json",
    "gaps.json",
    "scripts.json",
    "visual-review.json",
    "narration.json",
    "assembled-mix.wav",
    "track-map.json",
    "sfx-assets.json",
    "verification.json",
    "mastering-report.json",
    "mastering-report.html",
    "manifest.json",
    "report.html",
    "credits.md",
    "cues.srt",
    "cues.srt.origin.json",
];

fn append_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_os_string();
    name.push(suffix);
    PathBuf::from(name)
}

pub(super) fn validate_write_set(
    opts: &ProduceOptions,
    run_dir: &Path,
    checkpoint_path: &Path,
    deliverable: &Path,
    tuning: CueTuning,
) -> Result<()> {
    let mut claims = vec![
        Claim {
            role: "input",
            path: &opts.input,
        },
        Claim {
            role: "output",
            path: deliverable,
        },
        Claim {
            role: "checkpoint",
            path: checkpoint_path,
        },
        Claim {
            role: "run directory",
            path: run_dir,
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

    let mut reserved: Vec<PathBuf> = RESERVED_RUN_ARTIFACTS
        .iter()
        .map(|name| run_dir.join(name))
        .collect();
    reserved.push(run_dir.join(format!("cues.stt-{}.srt", tuning.evidence_floor)));
    reserved.push(run_dir.join(format!(
        "cues.stt-{}.srt.origin.json",
        tuning.evidence_floor
    )));
    reserved.push(append_suffix(deliverable, ".visual-review.json"));
    reserved.push(append_suffix(deliverable, ".llm-narration.json"));
    reserved.push(deliverable.with_extension("mastering.json"));
    reserved.push(deliverable.with_extension("mastering.html"));
    reserved.push(deliverable.with_extension("preservation-report.json"));
    for path in &reserved {
        claims.push(Claim {
            role: "reserved artifact",
            path,
        });
    }
    paths::ensure_no_collisions(&claims)?;

    let work_dir = paths::normalize_path(run_dir);
    let candidates: Vec<&Path> = [
        Some(opts.input.as_path()),
        opts.timeline.as_deref(),
        opts.subtitles.as_deref(),
        Some(opts.output.as_deref().unwrap_or(deliverable)),
        Some(checkpoint_path),
    ]
    .into_iter()
    .flatten()
    .collect();
    for path in candidates {
        if path.parent().map(paths::normalize_path).as_ref() != Some(&work_dir) {
            continue;
        }
        let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        let is_reserved_pattern =
            (name.starts_with("narration_") && name.ends_with(".wav")) || name.ends_with(".part");
        if is_reserved_pattern {
            bail!(
                "path '{}' collides with a reserved run artifact in {}",
                path.display(),
                run_dir.display()
            );
        }
    }
    Ok(())
}

pub(super) fn effective_analysis_config(cfg: &AppConfig) -> AnalysisConfig {
    AnalysisConfig {
        sound_effects: Some(cfg.sound_effects.clone()),
        ..AnalysisConfig::default()
    }
}

pub(super) fn known_characters(cfg: &AppConfig) -> Vec<String> {
    cfg.characters.iter().map(|c| c.name.clone()).collect()
}
