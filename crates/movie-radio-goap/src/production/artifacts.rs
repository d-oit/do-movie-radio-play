//! Commits and restores the artifacts a production stage produces, so a
//! checkpointed stage can be reused without re-running its work.
//!
//! Every artifact is written to a sibling temp path and renamed into place:
//! an interrupted stage never leaves a truncated artifact that a later resume
//! would accept.

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use crate::narrate::NarrationScript;
use crate::narration_store::{read_wav_mono_f32, wav_info, NarrationSource, NarrationSourceKind};
use crate::PipelineContext;
use movie_radio_pipeline::pipeline::decode::decode_audio_to_raw_f32;
use movie_radio_types::GapAnalysisOutput;
use movie_radio_verification::VerificationReport;

use super::checkpoint::part_sibling;
use super::ProductionStage;

const DECODED_AUDIO: &str = "decoded.wav";
const TIMELINE_JSON: &str = "timeline.json";
const GAPS_JSON: &str = "gaps.json";
const SCRIPTS_JSON: &str = "scripts.json";
const VISUAL_REVIEW_JSON: &str = "visual-review.json";
const NARRATION_INDEX_JSON: &str = "narration.json";
const VERIFICATION_JSON: &str = "verification.json";
const MASTERING_JSON: &str = "mastering-report.json";
const ASSEMBLED_MIX_WAV: &str = "assembled-mix.wav";
const TRACK_MAP_JSON: &str = "track-map.json";
const SFX_ASSETS_JSON: &str = "sfx-assets.json";

/// Persists the stage's artifacts and returns their keys mapped to paths.
pub fn persist_stage_artifacts(
    ctx: &PipelineContext,
    stage: &ProductionStage,
    dir: &Path,
) -> Result<BTreeMap<String, String>> {
    fs::create_dir_all(dir).with_context(|| format!("cannot create {}", dir.display()))?;
    let mut artifacts = BTreeMap::new();
    match stage.name {
        "decode_audio" => {
            let samples = ctx
                .original_audio
                .as_ref()
                .context("cannot commit decoded audio: no samples in context")?;
            let path = dir.join(DECODED_AUDIO);
            commit_raw_mix_wav(&path, samples.path(), ctx.sample_rate)?;
            artifacts.insert("decoded_audio".to_string(), path_string(&path));
        }
        "analyze_speech" => {
            let timeline = ctx.timeline.as_ref().context("no timeline to commit")?;
            let path = dir.join(TIMELINE_JSON);
            commit_json(&path, timeline)?;
            artifacts.insert("timeline".to_string(), path_string(&path));
        }
        "identify_gaps" => {
            let gaps: &GapAnalysisOutput = ctx
                .gap_analysis
                .as_ref()
                .context("no gap analysis to commit")?;
            let path = dir.join(GAPS_JSON);
            commit_json(&path, gaps)?;
            artifacts.insert("gaps".to_string(), path_string(&path));
        }
        "plan_narration" => {
            let scripts: &Vec<NarrationScript> = ctx
                .scripts
                .as_ref()
                .context("no narration scripts to commit")?;
            let path = dir.join(SCRIPTS_JSON);
            commit_json(&path, scripts)?;
            artifacts.insert("scripts".to_string(), path_string(&path));
            if let Some(report) = ctx.visual.report.as_ref() {
                let report_path = dir.join(VISUAL_REVIEW_JSON);
                commit_json(&report_path, report)?;
                artifacts.insert("visual_review".to_string(), path_string(&report_path));
            }
        }
        "synthesize_narration" => {
            persist_narration(ctx, dir, &mut artifacts)?;
        }
        "assemble_radio_play" => {
            let deliverable = &ctx.output_path;
            if !deliverable.exists() {
                bail!("assembled deliverable missing: {}", deliverable.display());
            }
            artifacts.insert("deliverable".to_string(), path_string(deliverable));
            // Keep the pre-mastering mix so a resumed run compares preservation
            // against the same signal, not the gain-adjusted deliverable.
            let path = dir.join(ASSEMBLED_MIX_WAV);
            if let Some(mix) = ctx.assembled_mix.as_ref() {
                commit_raw_mix_wav(&path, mix.path(), ctx.sample_rate)?;
            } else {
                let mix = ctx
                    .assembled_audio
                    .as_ref()
                    .context("cannot commit assembled mix: no samples in context")?;
                commit_wav(&path, mix, ctx.sample_rate)?;
            }
            artifacts.insert("assembled_mix".to_string(), path_string(&path));
            // Source/output intervals for narration and SFX, used by the run
            // manifest to link every item to where it landed.
            if let Some(track_map) = ctx.track_map.as_ref() {
                let map_path = dir.join(TRACK_MAP_JSON);
                commit_json(&map_path, track_map)?;
                artifacts.insert("track_map".to_string(), path_string(&map_path));
            }
            if !ctx.sfx_assets.is_empty() {
                let assets_path = dir.join(SFX_ASSETS_JSON);
                commit_json(&assets_path, &ctx.sfx_assets)?;
                artifacts.insert("sfx_assets".to_string(), path_string(&assets_path));
            }
        }
        "verify_quality" => {
            let report: &VerificationReport = ctx
                .verification
                .as_ref()
                .context("no verification report to commit")?;
            let path = dir.join(VERIFICATION_JSON);
            commit_json(&path, report)?;
            artifacts.insert("verification".to_string(), path_string(&path));
            if let Some(mastering) = ctx.mastering_report.as_ref() {
                let path = dir.join(MASTERING_JSON);
                commit_json(&path, mastering)?;
                artifacts.insert("mastering_report".to_string(), path_string(&path));
            }
        }
        "apply_learnings" => {
            let path = ctx
                .learning_state_path
                .as_ref()
                .filter(|p| p.exists())
                .context("learning state was not persisted; set a writable learning state path")?;
            artifacts.insert("learning_state".to_string(), path_string(path));
        }
        other => bail!("no artifact persistence for production stage '{other}'"),
    }
    Ok(artifacts)
}

/// Restores a checkpointed stage's artifacts into the pipeline context.
pub fn restore_stage_artifacts(
    ctx: &mut PipelineContext,
    stage: &ProductionStage,
    artifacts: &BTreeMap<String, String>,
) -> Result<()> {
    match stage.name {
        "decode_audio" => {
            let path = artifact_path(artifacts, "decoded_audio")?;
            let (audio, sample_rate) = crate::OriginalAudio::from_wav(path)?;
            ctx.sample_rate = sample_rate;
            ctx.original_audio = Some(audio);
        }
        "analyze_speech" => {
            ctx.timeline = Some(read_json(artifact_path(artifacts, "timeline")?)?);
        }
        "identify_gaps" => {
            ctx.gap_analysis = Some(read_json(artifact_path(artifacts, "gaps")?)?);
        }
        "plan_narration" => {
            ctx.scripts = Some(read_json(artifact_path(artifacts, "scripts")?)?);
            if let Some(path) = artifacts.get("visual_review") {
                ctx.visual.report = serde_json::from_str(&std::fs::read_to_string(path)?).ok();
            }
        }
        "synthesize_narration" => {
            restore_narration(ctx, artifacts)?;
        }
        "assemble_radio_play" => {
            // Restored mixes live in a raw spool file, like a fresh run's.
            let mix_samples = match artifacts.get("assembled_mix") {
                Some(path) => {
                    let (file, sample_rate) = crate::original_audio::spool_wav(Path::new(path))?;
                    ctx.sample_rate = sample_rate;
                    let samples = fs::metadata(file.path())
                        .map(|meta| meta.len() as usize / 4)
                        .unwrap_or(0);
                    ctx.assembled_mix = Some(file);
                    samples
                }
                None => {
                    let path = artifact_path(artifacts, "deliverable")?;
                    let file = tempfile::NamedTempFile::new().context("create mix spool")?;
                    let samples = decode_audio_to_raw_f32(path, ctx.sample_rate, file.path())?;
                    ctx.assembled_mix = Some(file);
                    samples
                }
            };
            if let Some(path) = artifacts.get("sfx_assets") {
                ctx.sfx_assets = read_json(Path::new(path)).context("cannot restore SFX assets")?;
            } else {
                ctx.sfx_assets.clear();
            }
            let map_path = artifact_path(artifacts, "track_map")
                .context("checkpoint is missing the assembly track map")?;
            let track_map: movie_radio_verification::TrackMap =
                read_json(map_path).context("cannot restore assembly track map")?;
            validate_track_map_bounds(&track_map, mix_samples, ctx.sample_rate)
                .context("assembly track map is incompatible with the restored mix")?;
            ctx.track_map = Some(track_map);
        }
        "verify_quality" => {
            ctx.verification = Some(read_json(artifact_path(artifacts, "verification")?)?);
            if let Some(path) = artifacts.get("mastering_report") {
                ctx.mastering_report =
                    Some(read_json(Path::new(path)).context("cannot restore mastering report")?);
            }
        }
        "apply_learnings" => {
            // The action already wrote the learning state to the recorded path.
        }
        other => bail!("no artifact restore for production stage '{other}'"),
    }
    Ok(())
}

#[derive(Debug, Serialize, Deserialize)]
struct NarrationIndex {
    entries: Vec<NarrationEntry>,
}

#[derive(Debug, Serialize, Deserialize)]
struct NarrationEntry {
    index: usize,
    file: Option<String>,
    provider: Option<String>,
    sample_rate_hz: u32,
}

fn persist_narration(
    ctx: &PipelineContext,
    dir: &Path,
    artifacts: &mut BTreeMap<String, String>,
) -> Result<()> {
    let mut entries = Vec::with_capacity(ctx.narration_audio.len());
    for (i, audio) in ctx.narration_audio.iter().enumerate() {
        let provider = ctx.narration_provider.get(i).cloned().flatten();
        let file = match audio {
            Some(audio) => {
                let path = dir.join(format!("narration_{i:04}.wav"));
                match ctx.narration_sources.get(i).and_then(Option::as_ref) {
                    Some(source) => match source.kind {
                        NarrationSourceKind::RawF32 => {
                            commit_raw_mix_wav(&path, &source.path, audio.sample_rate_hz)?;
                        }
                        NarrationSourceKind::Wav => {
                            let (samples, sample_rate_hz) = read_wav_mono_f32(&source.path)?;
                            commit_wav(&path, &samples, sample_rate_hz)?;
                        }
                    },
                    None => commit_wav(&path, &audio.samples, audio.sample_rate_hz)?,
                }
                artifacts.insert(format!("narration_{i:04}"), path_string(&path));
                Some(path_string(&path))
            }
            None => None,
        };
        entries.push(NarrationEntry {
            index: i,
            file,
            provider,
            sample_rate_hz: audio.as_ref().map_or(ctx.sample_rate, |a| a.sample_rate_hz),
        });
    }
    let index_path = dir.join(NARRATION_INDEX_JSON);
    commit_json(&index_path, &NarrationIndex { entries })?;
    artifacts.insert("narration_index".to_string(), path_string(&index_path));
    Ok(())
}

fn restore_narration(
    ctx: &mut PipelineContext,
    artifacts: &BTreeMap<String, String>,
) -> Result<()> {
    let index: NarrationIndex = read_json(artifact_path(artifacts, "narration_index")?)?;
    ctx.narration_audio.clear();
    ctx.narration_sources.clear();
    ctx.narration_provider.clear();
    for entry in index.entries {
        match entry.file {
            Some(file) => {
                let path = std::path::PathBuf::from(&file);
                let (len_samples, sample_rate_hz) = wav_info(&path)?;
                ctx.narration_audio
                    .push(Some(movie_radio_voice::AudioOutput {
                        samples: Vec::new(),
                        sample_rate_hz,
                    }));
                ctx.narration_sources.push(Some(NarrationSource {
                    path,
                    kind: NarrationSourceKind::Wav,
                    len_samples,
                }));
            }
            None => {
                ctx.narration_audio.push(None);
                ctx.narration_sources.push(None);
            }
        }
        ctx.narration_provider.push(entry.provider);
    }
    Ok(())
}

fn artifact_path<'a>(artifacts: &'a BTreeMap<String, String>, key: &str) -> Result<&'a Path> {
    artifacts
        .get(key)
        .map(Path::new)
        .with_context(|| format!("checkpoint is missing artifact '{key}'"))
}

fn validate_track_map_bounds(
    track_map: &movie_radio_verification::TrackMap,
    mix_samples: usize,
    sample_rate: u32,
) -> Result<()> {
    let rate = sample_rate.max(1) as u64;
    let duration_ms = (mix_samples as u64).saturating_mul(1000) / rate;
    for entry in &track_map.entries {
        if entry.source_end_ms < entry.source_start_ms {
            bail!(
                "track map entry '{}' has inverted source bounds {}..{}ms",
                entry.id,
                entry.source_start_ms,
                entry.source_end_ms
            );
        }
        if entry.output_end_ms < entry.output_start_ms {
            bail!(
                "track map entry '{}' has inverted output bounds {}..{}ms",
                entry.id,
                entry.output_start_ms,
                entry.output_end_ms
            );
        }
        if entry.output_end_ms > duration_ms.saturating_add(2) {
            bail!(
                "track map entry '{}' ends at {}ms beyond the restored mix duration {}ms",
                entry.id,
                entry.output_end_ms,
                duration_ms
            );
        }
    }
    Ok(())
}

fn path_string(path: &Path) -> String {
    path.to_string_lossy().to_string()
}

fn commit_json<T: Serialize>(path: &Path, value: &T) -> Result<()> {
    let tmp = part_sibling(path);
    let bytes = serde_json::to_vec_pretty(value)?;
    fs::write(&tmp, bytes).with_context(|| format!("cannot write {}", tmp.display()))?;
    commit(&tmp, path)
}

/// Commits a raw little-endian `f32` mono mix as a 16-bit WAV artifact,
/// streaming so the mix is never loaded whole.
fn commit_raw_mix_wav(path: &Path, raw_path: &Path, sample_rate_hz: u32) -> Result<()> {
    use std::io::Read;

    let tmp = part_sibling(path);
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: sample_rate_hz,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    {
        let mut writer = hound::WavWriter::create(&tmp, spec)
            .with_context(|| format!("cannot write {}", tmp.display()))?;
        let mut reader = std::io::BufReader::new(
            fs::File::open(raw_path)
                .with_context(|| format!("cannot open {}", raw_path.display()))?,
        );
        let mut bytes = vec![0u8; 1 << 22];
        loop {
            let read = reader.read(&mut bytes)?;
            if read == 0 {
                break;
            }
            for chunk in bytes[..read].as_chunks::<4>().0 {
                let sample = f32::from_le_bytes(*chunk);
                writer.write_sample((sample.clamp(-1.0, 1.0) * i16::MAX as f32) as i16)?;
            }
        }
        writer.finalize()?;
    }
    commit(&tmp, path)
}

fn commit_wav(path: &Path, samples: &[f32], sample_rate_hz: u32) -> Result<()> {
    let tmp = part_sibling(path);
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: sample_rate_hz,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    {
        let mut writer = hound::WavWriter::create(&tmp, spec)
            .with_context(|| format!("cannot write {}", tmp.display()))?;
        for &sample in samples {
            writer.write_sample((sample.clamp(-1.0, 1.0) * i16::MAX as f32) as i16)?;
        }
        writer.finalize()?;
    }
    commit(&tmp, path)
}

fn commit(tmp: &Path, path: &Path) -> Result<()> {
    fs::rename(tmp, path).with_context(|| {
        format!(
            "cannot commit artifact {} -> {}",
            tmp.display(),
            path.display()
        )
    })?;
    Ok(())
}

fn read_json<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T> {
    let bytes = fs::read(path).with_context(|| format!("cannot read {}", path.display()))?;
    serde_json::from_slice(&bytes).with_context(|| format!("cannot parse {}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::narration_store::{read_wav_mono_f32, write_raw_f32};
    use std::path::PathBuf;

    #[test]
    fn persist_and_restore_narration_via_file_sources() {
        let dir = tempfile::tempdir().expect("tempdir");
        let spool = dir.path().join("clip.f32");
        write_raw_f32(&spool, &[0.25, -0.5, 1.0, -1.0]).expect("write spool");
        let mut ctx = PipelineContext::new(PathBuf::from("movie.wav"), dir.path().join("out.wav"));
        ctx.narration_audio
            .push(Some(movie_radio_voice::AudioOutput {
                samples: Vec::new(),
                sample_rate_hz: 16_000,
            }));
        ctx.narration_sources.push(Some(NarrationSource {
            path: spool,
            kind: NarrationSourceKind::RawF32,
            len_samples: 4,
        }));
        ctx.narration_provider.push(Some("test".to_string()));
        let stage = crate::production::stage_by_name("synthesize_narration").expect("stage");
        let run_dir = dir.path().join("run");
        let artifacts = persist_stage_artifacts(&ctx, stage, &run_dir).expect("persist");
        assert!(artifacts.contains_key("narration_0000"));
        let wav_path = PathBuf::from(&artifacts["narration_0000"]);
        let (samples, rate) = read_wav_mono_f32(&wav_path).expect("read wav");
        assert_eq!(rate, 16_000);
        assert_eq!(samples.len(), 4);
        assert!((samples[0] - 0.25).abs() < 0.001);

        let mut restored =
            PipelineContext::new(PathBuf::from("movie.wav"), dir.path().join("out.wav"));
        restore_stage_artifacts(&mut restored, stage, &artifacts).expect("restore");
        assert_eq!(restored.narration_audio.len(), 1);
        let audio = restored.narration_audio[0].as_ref().expect("entry");
        assert!(audio.samples.is_empty(), "restore must not load samples");
        assert_eq!(audio.sample_rate_hz, 16_000);
        let source = restored.narration_sources[0].as_ref().expect("source");
        assert_eq!(source.kind, NarrationSourceKind::Wav);
        assert_eq!(source.len_samples, 4);
        assert_eq!(source.path, wav_path);
    }
}
