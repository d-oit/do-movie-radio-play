//! Audio-stream inspection and explicit source-track resolution.
//!
//! FFmpeg maps `0:a:N` by audio ordinal, not by global stream index, so the
//! probe sorts audio streams into their ordinal order and reports the language,
//! channel count and codec shown in diagnostics.

use anyhow::{bail, Context, Result};
use serde::Deserialize;
use std::path::Path;
use std::process::Command;
use tracing::{info, warn};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AudioStreamInfo {
    pub ordinal: usize,
    pub codec: Option<String>,
    pub language: Option<String>,
    pub channels: Option<u32>,
}

impl AudioStreamInfo {
    pub fn describe(&self) -> String {
        format!(
            "{ordinal}: lang={lang} channels={channels} codec={codec}",
            ordinal = self.ordinal,
            lang = self.language.as_deref().unwrap_or("unknown"),
            channels = self
                .channels
                .map_or_else(|| "unknown".to_string(), |c| c.to_string()),
            codec = self.codec.as_deref().unwrap_or("unknown"),
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AudioTrackSelection {
    pub ordinal: Option<usize>,
    pub streams: Vec<AudioStreamInfo>,
    pub probe_error: Option<String>,
}

impl AudioTrackSelection {
    pub fn describe(&self) -> String {
        match self.ordinal {
            Some(ordinal) => {
                let info = self
                    .streams
                    .iter()
                    .find(|s| s.ordinal == ordinal)
                    .map_or_else(|| format!("{ordinal}"), AudioStreamInfo::describe);
                format!("audio ordinal {info} (mapped as 0:a:{ordinal})")
            }
            None => {
                if let Some(error) = &self.probe_error {
                    format!("automatic ffmpeg selection (stream probe unavailable: {error})")
                } else if self.streams.is_empty() {
                    "automatic ffmpeg selection (no audio streams reported)".to_string()
                } else {
                    format!(
                        "automatic ffmpeg selection; available: {}",
                        format_audio_streams(&self.streams)
                    )
                }
            }
        }
    }
}

#[derive(Debug, Deserialize)]
struct ProbeOutput {
    #[serde(default)]
    streams: Vec<ProbeStream>,
}

#[derive(Debug, Deserialize)]
struct ProbeStream {
    #[serde(default)]
    index: Option<u32>,
    #[serde(default)]
    codec_name: Option<String>,
    #[serde(default)]
    channels: Option<u32>,
    #[serde(default)]
    tags: Option<ProbeTags>,
}

#[derive(Debug, Deserialize)]
struct ProbeTags {
    #[serde(default)]
    language: Option<String>,
}

pub fn format_audio_streams(streams: &[AudioStreamInfo]) -> String {
    if streams.is_empty() {
        return "none".to_string();
    }
    streams
        .iter()
        .map(AudioStreamInfo::describe)
        .collect::<Vec<_>>()
        .join("; ")
}

/// Probes audio streams with ffprobe, assigning zero-based audio ordinals in
/// stream order (independent of any video stream's global index).
pub fn probe_audio_streams(path: &Path) -> Result<Vec<AudioStreamInfo>> {
    let output = Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-select_streams",
            "a",
            "-show_entries",
            "stream=index,codec_name,channels:stream_tags=language",
            "-of",
            "json",
        ])
        .arg(path)
        .output()
        .with_context(|| format!("failed to execute ffprobe for {}", path.display()))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        bail!(
            "ffprobe failed to inspect audio streams of {}: {}",
            path.display(),
            stderr.trim()
        );
    }
    let probe: ProbeOutput = serde_json::from_slice(&output.stdout)
        .with_context(|| format!("cannot parse ffprobe output for {}", path.display()))?;
    let mut streams = probe.streams;
    streams.sort_by_key(|stream| stream.index.unwrap_or(u32::MAX));
    Ok(streams
        .into_iter()
        .enumerate()
        .map(|(ordinal, stream)| AudioStreamInfo {
            ordinal,
            codec: stream.codec_name,
            language: stream.tags.and_then(|tags| tags.language),
            channels: stream.channels,
        })
        .collect())
}

/// Resolves the requested zero-based audio ordinal once for the whole run.
///
/// Omitting `requested` keeps FFmpeg's automatic stream selection. Requesting
/// an ordinal validates it against the probed streams so the run fails clearly
/// before any stage decodes the wrong track.
pub fn resolve_audio_track(
    path: &Path,
    requested: Option<usize>,
) -> Result<AudioTrackSelection> {
    let probed = probe_audio_streams(path);
    let streams = match probed {
        Ok(streams) => streams,
        Err(err) => {
            if requested.is_some() {
                return Err(err).context("cannot inspect audio tracks to resolve --audio-track");
            }
            warn!(error = %err, "cannot inspect audio tracks; using ffmpeg automatic selection");
            return Ok(AudioTrackSelection {
                ordinal: None,
                streams: Vec::new(),
                probe_error: Some(err.to_string()),
            });
        }
    };
    match requested {
        None => {
            info!(
                tracks = %format_audio_streams(&streams),
                "available audio tracks; using ffmpeg automatic selection"
            );
            Ok(AudioTrackSelection {
                ordinal: None,
                streams,
                probe_error: None,
            })
        }
        Some(ordinal) => {
            if ordinal >= streams.len() {
                bail!(
                    "audio track {ordinal} is unavailable; available audio tracks: {}",
                    format_audio_streams(&streams)
                );
            }
            let selection = AudioTrackSelection {
                ordinal: Some(ordinal),
                streams,
                probe_error: None,
            };
            info!(selection = %selection.describe(), "selected source audio track");
            Ok(selection)
        }
    }
}
