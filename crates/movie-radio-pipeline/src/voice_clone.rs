use anyhow::{Context, Result};
use movie_radio_types::{AnalysisConfig, AppConfig, DiarizationTrack, VoiceReference};
use std::collections::HashMap;
use std::path::Path;

/// Historical candidate floor, kept for reference: the effective minimum
/// is the configured `min_sample_seconds`, clamped to the 1s schema floor.
#[allow(dead_code)]
const MIN_CANDIDATE_MS: u64 = 2000;
const MAX_CANDIDATE_MS: u64 = 15000;

/// Reject `..` escapes so persisted sample references stay portable. Reads run
/// with the caller's own privileges and no write path derives from `input`,
/// so absolute paths remain accepted.
fn reject_escape(path: &Path, field: &str) -> Result<()> {
    if path
        .components()
        .any(|c| c == std::path::Component::ParentDir)
    {
        anyhow::bail!("{field} must not contain ..");
    }
    Ok(())
}

/// Validate the character handle: non-empty and filename-safe so it can be
/// used for candidate ids and JSON file names.
fn validate_character(character: &str) -> Result<()> {
    if character.trim().is_empty() {
        anyhow::bail!("character must not be empty");
    }
    if character.contains("..") || character.contains(['/', '\\']) {
        anyhow::bail!("character must not contain path separators or ..");
    }
    Ok(())
}

pub fn extract_candidates(
    input: &Path,
    cfg: &AppConfig,
    character: &str,
) -> Result<Vec<VoiceReference>> {
    extract_candidates_with_diarization(input, cfg, character, None, None)
}

/// Extract candidates with optional speaker turns from
/// `scripts/research/diarize_cues.py`.
///
/// With a track, clips come from single-speaker runs of one speaker per
/// dialogue gap; a gap whose turns are all shorter than the configured
/// minimum falls back to whole-gap tiling with per-clip purity metadata.
/// `speaker` pins extraction to one diarization label (identity-safe: clips
/// never mix that speaker with another).
pub fn extract_candidates_with_diarization(
    input: &Path,
    cfg: &AppConfig,
    character: &str,
    diarization: Option<&DiarizationTrack>,
    speaker: Option<&str>,
) -> Result<Vec<VoiceReference>> {
    validate_character(character)?;
    reject_escape(input, "input path")?;

    if let Some(requested) = speaker {
        let Some(track) = diarization else {
            anyhow::bail!("speaker selection requires a diarization track");
        };
        let speakers = track.speakers();
        if !speakers.iter().any(|s| s == requested) {
            anyhow::bail!(
                "diarization track has no speaker '{requested}' — available: {}",
                if speakers.is_empty() {
                    "(none)".to_string()
                } else {
                    speakers.join(", ")
                }
            );
        }
    }

    let supports_clone = matches!(
        cfg.voice_clone.family.as_str(),
        "qwen3_tts" | "chatterbox" | "pocket_tts"
    );
    if !supports_clone && cfg.voice_clone.enabled {
        anyhow::bail!(
            "selected family {} does not support voice cloning",
            cfg.voice_clone.family
        );
    }
    if !cfg.voice.audio_cpp.remote.server_url.is_empty() && cfg.voice_clone.routing.mode == "auto" {
        tracing::info!(
            "reference audio would be sent to remote endpoint (explicit consent required)"
        );
    }

    let max_candidates = usize::try_from(cfg.voice_clone.max_samples_per_character).unwrap_or(1);
    let mut candidates = Vec::new();
    // Decoded once for trailing-gap math; clip slicing decodes per
    // candidate (cheap relative to extraction, keeps the helper pure).
    let decoded =
        crate::pipeline::decode::decode_audio(input, AnalysisConfig::default().sample_rate_hz).ok();

    // Configured minimum wins: the schema admits values from 1s up, so
    // only clamp to that valid range instead of the historical 2s floor.
    let min_ms =
        ((f64::from(cfg.voice_clone.min_sample_seconds) * 1000.0).round() as u64).max(1000);
    // Reference clips must contain speech: the default energy engine finds none
    // on some films (Sintel), which cloned music and ambience instead of a voice.
    let mut analysis = AnalysisConfig::default();
    if let Some(engine) = crate::pipeline::vad::preferred_engine_from_env() {
        analysis.vad_engine = engine.to_string();
    }
    let timeline = crate::pipeline::extract_timeline(input, &analysis).ok();
    if let Some(timeline) = timeline.as_ref() {
        // The timeline carries non-voice segments; the gaps between them are
        // the speech/dialogue regions eligible as clone candidates.
        let mut gaps: Vec<(u64, u64)> = Vec::new();
        let mut last_end_ms: u64 = 0;
        for seg in &timeline.segments {
            if seg.start_ms > last_end_ms {
                gaps.push((last_end_ms, seg.start_ms));
            }
            last_end_ms = seg.end_ms.max(last_end_ms);
        }
        // Trailing speech after the final non-voice segment is a candidate
        // too; total duration comes from the decoded audio, not the last
        // segment end.
        if let Some((mono, rate)) = decoded.as_ref() {
            let total_ms = mono.len() as u64 * 1000 / u64::from((*rate).max(1));
            if total_ms > last_end_ms {
                gaps.push((last_end_ms, total_ms));
            }
        }
        // Long, uninterrupted dialogue spans are common in real movies (a
        // single scene can run well past MAX_CANDIDATE_MS). Slice each span
        // into consecutive MAX_CANDIDATE_MS windows instead of discarding it
        // outright, so `voice samples` still yields usable references for
        // every speaking character rather than only ones with frequent
        // music/SFX interruptions. A trailing remainder under `min_ms` is
        // dropped rather than padded, keeping every clip's own duration
        // honest.
        let mut candidate_no: usize = 0;
        'gaps: for (start, end) in &gaps {
            // Without a track this is the whole gap, preserving the previous
            // behavior exactly; with one it is the chosen speaker's runs.
            for (span_start, span_end) in plan_gap_spans(diarization, *start, *end, speaker, min_ms)
            {
                let mut chunk_start = span_start;
                while chunk_start < span_end {
                    let chunk_len = span_end.saturating_sub(chunk_start).min(MAX_CANDIDATE_MS);
                    if chunk_len < min_ms {
                        break;
                    }
                    let chunk_end = chunk_start + chunk_len;
                    candidate_no += 1;

                    let mut meta = HashMap::default();
                    meta.insert("start_ms".to_string(), serde_json::json!(chunk_start));
                    meta.insert("end_ms".to_string(), serde_json::json!(chunk_end));
                    meta.insert("duration_ms".to_string(), serde_json::json!(chunk_len));
                    if let Some(track) = diarization {
                        if let Some(attribution) = track.attribution(chunk_start, chunk_end) {
                            attribution.insert_metadata(
                                &mut meta,
                                &track.overlapping_turns(chunk_start, chunk_end),
                            );
                        }
                    }

                    // Persist the interval as its own clip: consumers feed
                    // `sample_paths` straight to synthesis, so the whole movie
                    // here would clone non-voice regions the filter excluded.
                    let sample_path = match write_candidate_clip(
                        input,
                        character,
                        candidate_no,
                        chunk_start,
                        chunk_end,
                    ) {
                        Ok(path) => path,
                        Err(err) => {
                            tracing::warn!(error = %err, "skipping candidate: clip write failed");
                            chunk_start = chunk_end;
                            continue;
                        }
                    };

                    let cand = VoiceReference {
                        id: format!("{character}_candidate_{candidate_no}"),
                        character_name: character.to_string(),
                        sample_paths: vec![sample_path],
                        metadata: meta,
                        created_at: None,
                        runtime: cfg.voice_clone.runtime.clone(),
                        family: cfg.voice_clone.family.clone(),
                        model: cfg.voice_clone.model.clone(),
                        language: cfg.voice_clone.language.clone(),
                    };
                    if cand.validate().is_ok() {
                        candidates.push(cand);
                        if candidates.len() >= max_candidates.max(1) {
                            break 'gaps;
                        }
                    }
                    chunk_start = chunk_end;
                }
            }
        }
    }

    // Fallback for undecodable inputs only: keep one reviewable candidate so
    // the workflow stays deterministic instead of erroring out. When
    // extraction succeeded but every gap fell outside the duration window,
    // an empty set is the honest answer (no duration metadata to report).
    if candidates.is_empty() && timeline.is_none() {
        let mut meta = HashMap::default();
        meta.insert("fallback".to_string(), serde_json::json!(true));
        let candidate = VoiceReference {
            id: format!("{character}_candidate_1"),
            character_name: character.to_string(),
            sample_paths: vec![input.to_path_buf()],
            metadata: meta,
            created_at: None,
            runtime: cfg.voice_clone.runtime.clone(),
            family: cfg.voice_clone.family.clone(),
            model: cfg.voice_clone.model.clone(),
            language: cfg.voice_clone.language.clone(),
        };
        candidate.validate().map_err(|e| anyhow::anyhow!(e))?;
        candidates.push(candidate);
    }

    Ok(candidates)
}

/// Spans of one dialogue gap that candidate clips may be sliced from.
///
/// Without a track, or when every diarized turn in the gap is shorter than
/// `min_ms`, the whole gap is returned and purity is recorded per clip. With
/// a track, the gap is split into single-speaker runs long enough to sample:
/// all speakers' runs, or only the requested label when pinned.
fn plan_gap_spans(
    diarization: Option<&DiarizationTrack>,
    start_ms: u64,
    end_ms: u64,
    speaker: Option<&str>,
    min_ms: u64,
) -> Vec<(u64, u64)> {
    let Some(track) = diarization else {
        return vec![(start_ms, end_ms)];
    };
    if let Some(requested) = speaker {
        return track
            .speaker_runs(requested, start_ms, end_ms)
            .into_iter()
            .filter(|(start, end)| end - start >= min_ms)
            .collect();
    }

    let mut runs: Vec<(u64, u64)> = Vec::new();
    for name in track.speakers() {
        runs.extend(
            track
                .speaker_runs(&name, start_ms, end_ms)
                .into_iter()
                .filter(|(start, end)| end - start >= min_ms),
        );
    }
    if runs.is_empty() {
        tracing::info!(
            start_ms,
            end_ms,
            "no single-speaker run covers the minimum sample; tiling the multi-speaker gap"
        );
        return vec![(start_ms, end_ms)];
    }
    runs.sort_unstable();
    runs
}

/// Slice `[start_ms, end_ms)` from the decoded input and persist it as a
/// mono 16-bit WAV next to the source file.
fn write_candidate_clip(
    input: &Path,
    character: &str,
    idx: usize,
    start_ms: u64,
    end_ms: u64,
) -> Result<std::path::PathBuf> {
    let (mono, rate) =
        crate::pipeline::decode::decode_audio(input, AnalysisConfig::default().sample_rate_hz)
            .with_context(|| format!("failed to decode {} for clip slicing", input.display()))?;
    let rate = rate.max(1);
    let start = (start_ms * u64::from(rate) / 1000).min(mono.len() as u64) as usize;
    let end = (end_ms * u64::from(rate) / 1000).min(mono.len() as u64) as usize;
    if end <= start {
        anyhow::bail!("empty candidate interval {start_ms}..{end_ms}");
    }
    let stem = input
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("movie");
    let ext = input
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("audio");
    let clip_name = format!("{stem}.{ext}.{character}.candidate{idx}.wav");
    let clip_path = input.with_file_name(clip_name);
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: rate,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut writer = hound::WavWriter::create(&clip_path, spec)
        .with_context(|| format!("failed to create candidate clip {}", clip_path.display()))?;
    for sample in &mono[start..end] {
        writer
            .write_sample((sample.clamp(-1.0, 1.0) * f32::from(i16::MAX)) as i16)
            .with_context(|| format!("failed to write candidate clip {}", clip_path.display()))?;
    }
    writer
        .finalize()
        .with_context(|| format!("failed to finalize candidate clip {}", clip_path.display()))?;
    Ok(clip_path)
}

#[cfg(test)]
#[path = "voice_clone_tests.rs"]
mod tests;
