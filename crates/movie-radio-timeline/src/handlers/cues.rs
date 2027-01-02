//! Finds timed dialogue cues for a film, so narration can be vetoed against
//! real speech even when the user supplies no subtitles.
//!
//! Exact sources (subtitles, embedded track) and derived speech-to-text cues are
//! distinguished because derived timings are rougher and need a wider pad.
//!
//! Order: explicit `--subtitles`, sidecar `.srt`, embedded subtitle track,
//! speech-to-text (`scripts/transcribe_cues.py`). Each fallback is best-effort:
//! a failure logs why and the run continues on the detector alone.

use std::path::{Path, PathBuf};
use std::process::Command;
use tracing::{info, warn};

use movie_radio_goap::production::InputIdentity;

use super::cues_cache::{cache_check, write_cache_meta, CacheCheck};

const TRANSCRIBE_SCRIPT: &str = "scripts/transcribe_cues.py";
const ENV_PYTHON: &str = "MRPLAY_PYTHON";
const ENV_PAD_MS: &str = "MRPLAY_DERIVED_CUE_PAD_MS";
const ENV_EVIDENCE_FLOOR: &str = "MRPLAY_DERIVED_CUE_EVIDENCE_FLOOR";
const MAX_DERIVED_CUE_PAD_MS: u64 = 4_000;

/// Where the dialogue cues for a run came from, so fingerprints can tell an
/// authored subtitle edit apart from a re-derived speech-to-text cache.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CueOrigin {
    Explicit,
    Sidecar,
    Embedded,
    Derived,
    PendingAuto,
    None,
}

impl CueOrigin {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Explicit => "explicit",
            Self::Sidecar => "sidecar",
            Self::Embedded => "embedded",
            Self::Derived => "derived",
            Self::PendingAuto => "pending-auto",
            Self::None => "none",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ResolvedCues {
    pub cues: Option<Cues>,
    pub origin: CueOrigin,
}

/// Derived-cue tuning: pad applied around each speech-to-text cue when clipping
/// narration gaps, and the minimum Silero VAD evidence a derived cue must
/// carry. Both default to the shipped values so a run without overrides is
/// byte-identical to the pre-config era; `radio-play`/`produce` flags win over
/// the `MRPLAY_*` environment variables.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct CueTuning {
    pub pad_ms: u64,
    pub evidence_floor: f32,
}

impl Default for CueTuning {
    fn default() -> Self {
        Self {
            pad_ms: movie_radio_goap::DEFAULT_DERIVED_CUE_PAD_MS,
            evidence_floor: movie_radio_goap::DEFAULT_DERIVED_CUE_EVIDENCE_FLOOR,
        }
    }
}

pub(crate) fn resolve_cue_tuning(
    flag_pad_ms: Option<u64>,
    flag_evidence_floor: Option<f32>,
) -> anyhow::Result<CueTuning> {
    let defaults = CueTuning::default();
    let pad_ms = match flag_pad_ms {
        Some(v) => v,
        None => env_parse::<u64>(ENV_PAD_MS)?.unwrap_or(defaults.pad_ms),
    };
    if pad_ms > MAX_DERIVED_CUE_PAD_MS {
        anyhow::bail!("derived cue pad {pad_ms} ms is out of range 0..={MAX_DERIVED_CUE_PAD_MS}");
    }
    let evidence_floor = match flag_evidence_floor {
        Some(v) => v,
        None => env_parse::<f32>(ENV_EVIDENCE_FLOOR)?.unwrap_or(defaults.evidence_floor),
    };
    if !(0.0..=1.0).contains(&evidence_floor) {
        anyhow::bail!("derived cue evidence floor {evidence_floor} is out of range 0.0..=1.0");
    }
    Ok(CueTuning {
        pad_ms,
        evidence_floor,
    })
}

fn env_parse<T>(name: &str) -> anyhow::Result<Option<T>>
where
    T: std::str::FromStr,
    T::Err: std::fmt::Display,
{
    std::env::var(name)
        .ok()
        .filter(|raw| !raw.trim().is_empty())
        .map(|raw| {
            raw.parse::<T>()
                .map_err(|e| anyhow::anyhow!("{name}: not a valid value: {e}"))
        })
        .transpose()
}

/// Sidecar candidates, most specific first: `film.<lang>.srt`, then `film.srt`.
pub(crate) fn sidecar_candidates(movie: &Path, language: Option<&str>) -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Some(lang) = language.filter(|l| !l.trim().is_empty()) {
        out.push(movie.with_extension(format!("{lang}.srt")));
    }
    out.push(movie.with_extension("srt"));
    out
}

/// True when the file holds at least one timed cue.
pub(crate) fn has_cues(path: &Path) -> bool {
    std::fs::read_to_string(path).is_ok_and(|s| s.contains("-->"))
}

fn extract_embedded(movie: &Path, out: &Path) -> bool {
    let status = Command::new("ffmpeg")
        .args(["-v", "error", "-y", "-i"])
        .arg(movie)
        .args(["-map", "0:s:0", "-f", "srt"])
        .arg(out)
        .stderr(std::process::Stdio::null())
        .status();
    matches!(status, Ok(s) if s.success()) && has_cues(out)
}

/// The film's spoken language is unknown (`--language` is the narration
/// language), so the transcriber auto-detects it; only timings are used.
/// `evidence_floor` forwards to the script's `--min-vad-evidence`.
fn normalized_language(language: Option<&str>) -> Option<String> {
    language
        .filter(|value| !value.trim().is_empty())
        .map(|value| value.trim().to_string())
}

fn transcribe(
    movie: &Path,
    out: &Path,
    evidence_floor: f32,
    language: Option<&str>,
    audio_track: Option<usize>,
) -> bool {
    let python = std::env::var(ENV_PYTHON).unwrap_or_else(|_| "python3".to_string());
    let mut cmd = Command::new(python);
    cmd.arg(TRANSCRIBE_SCRIPT).arg(movie).arg(out);
    cmd.arg("--min-vad-evidence")
        .arg(evidence_floor.to_string());
    if let Some(language) = normalized_language(language) {
        cmd.arg("--language").arg(language);
    }
    if let Some(track) = audio_track {
        cmd.arg("--audio-track").arg(track.to_string());
    }
    match cmd.output() {
        Ok(o) if o.status.success() && has_cues(out) => true,
        Ok(o) => {
            let tail: String = String::from_utf8_lossy(&o.stderr)
                .lines()
                .last()
                .unwrap_or("")
                .to_string();
            warn!(%tail, "speech-to-text cue extraction failed (pip install faster-whisper)");
            false
        }
        Err(e) => {
            warn!(error = %e, "cannot run {TRANSCRIBE_SCRIPT}");
            false
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Cues {
    pub path: PathBuf,
    /// True when timings come from speech-to-text rather than authored subtitles.
    pub derived: bool,
}

fn exact(path: PathBuf) -> Option<Cues> {
    Some(Cues {
        path,
        derived: false,
    })
}

/// Returns the cue file to use, or `None` when the film has none and none
/// could be derived. `cache` is where embedded-track cues are written; speech-
/// to-text cues go to the sibling `.stt-<floor>.srt` so exact and derived never
/// mix. Cached files are reused only when their recorded media identity and
/// extraction settings still match; legacy caches without metadata are ignored.
pub(crate) fn resolve_cues_detailed(
    movie: &Path,
    explicit: Option<PathBuf>,
    language: Option<&str>,
    cache: &Path,
    auto: bool,
    evidence_floor: f32,
    audio_track: Option<usize>,
) -> ResolvedCues {
    let media = InputIdentity::capture(movie).ok();
    resolve_cues_with_media(
        movie,
        media.as_ref(),
        explicit,
        language,
        cache,
        auto,
        evidence_floor,
        audio_track,
    )
}

pub(crate) fn resolve_cues_with_media(
    movie: &Path,
    media: Option<&InputIdentity>,
    explicit: Option<PathBuf>,
    language: Option<&str>,
    cache: &Path,
    auto: bool,
    evidence_floor: f32,
    audio_track: Option<usize>,
) -> ResolvedCues {
    if let Some(path) = explicit {
        return ResolvedCues {
            cues: exact(path),
            origin: CueOrigin::Explicit,
        };
    }
    if let Some(found) = sidecar_candidates(movie, language)
        .into_iter()
        .find(|p| has_cues(p))
    {
        info!(path = %found.display(), "using sidecar subtitles as dialogue cues");
        return ResolvedCues {
            cues: exact(found),
            origin: CueOrigin::Sidecar,
        };
    }
    if !auto {
        return ResolvedCues {
            cues: None,
            origin: CueOrigin::None,
        };
    }
    let embedded = cache_check(
        cache,
        "embedded",
        movie,
        media,
        language,
        evidence_floor,
        audio_track,
    );
    log_cache_miss(cache, embedded);
    if embedded.is_hit() {
        info!(path = %cache.display(), "reusing embedded-track dialogue cues");
        return ResolvedCues {
            cues: exact(cache.to_path_buf()),
            origin: CueOrigin::Embedded,
        };
    }
    if extract_embedded(movie, cache) {
        write_cache_meta(
            cache,
            "embedded",
            movie,
            media,
            language,
            evidence_floor,
            None,
        );
        info!("using embedded subtitle track as dialogue cues");
        return ResolvedCues {
            cues: exact(cache.to_path_buf()),
            origin: CueOrigin::Embedded,
        };
    }
    // Key the derived-cue cache on the evidence floor so reruns with a
    // different floor re-derive instead of silently reusing stale cues.
    let stt = stt_cache_path(cache, evidence_floor, audio_track);
    let derived = cache_check(
        &stt,
        "stt",
        movie,
        media,
        language,
        evidence_floor,
        audio_track,
    );
    log_cache_miss(&stt, derived);
    if derived.is_hit() {
        info!(path = %stt.display(), "reusing speech-to-text dialogue cues");
        return ResolvedCues {
            cues: Some(Cues {
                path: stt,
                derived: true,
            }),
            origin: CueOrigin::Derived,
        };
    }
    if transcribe(movie, &stt, evidence_floor, language, audio_track) {
        write_cache_meta(
            &stt,
            "stt",
            movie,
            media,
            language,
            evidence_floor,
            audio_track,
        );
        info!(path = %stt.display(), "derived dialogue cues by speech-to-text");
        return ResolvedCues {
            cues: Some(Cues {
                path: stt,
                derived: true,
            }),
            origin: CueOrigin::Derived,
        };
    }
    warn!("no dialogue cues available: narration relies on the VAD alone and may overlap speech");
    ResolvedCues {
        cues: None,
        origin: CueOrigin::None,
    }
}

pub(crate) fn resolve_cues(
    movie: &Path,
    explicit: Option<PathBuf>,
    language: Option<&str>,
    cache: &Path,
    auto: bool,
    evidence_floor: f32,
    audio_track: Option<usize>,
) -> Option<Cues> {
    resolve_cues_detailed(
        movie,
        explicit,
        language,
        cache,
        auto,
        evidence_floor,
        audio_track,
    )
    .cues
}

/// Audio-derived speech-to-text cues are keyed by the selected source track so
/// switching tracks re-derives while retaining each track's own cache file.
fn stt_cache_path(cache: &Path, evidence_floor: f32, audio_track: Option<usize>) -> PathBuf {
    match audio_track {
        Some(track) => cache.with_extension(format!("stt-{evidence_floor}.a{track}.srt")),
        None => cache.with_extension(format!("stt-{evidence_floor}.srt")),
    }
}

fn log_cache_miss(path: &Path, check: CacheCheck) {
    match check {
        CacheCheck::MissingMetadata => warn!(
            cache = %path.display(),
            "ignoring dialogue cue cache with unknown origin (missing metadata)"
        ),
        CacheCheck::UnreadableMetadata => warn!(
            cache = %path.display(),
            "ignoring dialogue cue cache with unreadable origin metadata"
        ),
        CacheCheck::MetadataOnly => warn!(
            cache = %path.display(),
            "dialogue cue cache is bound to source metadata only; rebuilding it once under --verify-input-content"
        ),
        CacheCheck::ContentChanged => warn!(
            cache = %path.display(),
            "dialogue cue cache was built from different source content; rebuilding it"
        ),
        _ => {}
    }
}

/// Dry-run counterpart of [`resolve_cues_detailed`]: never invokes ffmpeg or
/// the transcriber and never writes cache files. An auto-derived lookup with
/// no reusable cache is reported as `PendingAuto`.
#[cfg(test)]
pub(crate) fn preview_cues(
    movie: &Path,
    explicit: Option<&Path>,
    language: Option<&str>,
    cache: &Path,
    auto: bool,
    evidence_floor: f32,
    audio_track: Option<usize>,
) -> ResolvedCues {
    preview_cues_with_media(
        movie,
        None,
        explicit,
        language,
        cache,
        auto,
        evidence_floor,
        audio_track,
    )
    .0
}

pub(crate) fn preview_cues_with_media(
    movie: &Path,
    media: Option<&InputIdentity>,
    explicit: Option<&Path>,
    language: Option<&str>,
    cache: &Path,
    auto: bool,
    evidence_floor: f32,
    audio_track: Option<usize>,
) -> (ResolvedCues, String) {
    if let Some(path) = explicit {
        return (
            ResolvedCues {
                cues: Some(Cues {
                    path: path.to_path_buf(),
                    derived: false,
                }),
                origin: CueOrigin::Explicit,
            },
            "explicit cue file; validated by its own content, not the source".to_string(),
        );
    }
    if let Some(found) = sidecar_candidates(movie, language)
        .into_iter()
        .find(|p| has_cues(p))
    {
        return (
            ResolvedCues {
                cues: exact(found),
                origin: CueOrigin::Sidecar,
            },
            "sidecar subtitle file; validated by its own content, not the source".to_string(),
        );
    }
    if !auto {
        return (
            ResolvedCues {
                cues: None,
                origin: CueOrigin::None,
            },
            "auto cue derivation disabled (--no-auto-cues); no cue cache is consulted".to_string(),
        );
    }
    let embedded = cache_check(
        cache,
        "embedded",
        movie,
        media,
        language,
        evidence_floor,
        audio_track,
    );
    if embedded.is_hit() {
        return (
            ResolvedCues {
                cues: exact(cache.to_path_buf()),
                origin: CueOrigin::Embedded,
            },
            "reuse embedded-track cue cache".to_string(),
        );
    }
    let stt = stt_cache_path(cache, evidence_floor, audio_track);
    let derived = cache_check(
        &stt,
        "stt",
        movie,
        media,
        language,
        evidence_floor,
        audio_track,
    );
    if derived.is_hit() {
        return (
            ResolvedCues {
                cues: Some(Cues {
                    path: stt,
                    derived: true,
                }),
                origin: CueOrigin::Derived,
            },
            "reuse speech-to-text cue cache".to_string(),
        );
    }
    let decision = match (embedded, derived) {
        (CacheCheck::MetadataOnly, _) | (_, CacheCheck::MetadataOnly) => {
            "rebuild cached dialogue cues once: the cache is bound to source metadata only \
             and verified mode requires a content digest"
                .to_string()
        }
        (CacheCheck::ContentChanged, _) | (_, CacheCheck::ContentChanged) => {
            "rebuild cached dialogue cues: cached media content no longer matches the source"
                .to_string()
        }
        (CacheCheck::MissingMetadata | CacheCheck::UnreadableMetadata, _)
        | (_, CacheCheck::MissingMetadata | CacheCheck::UnreadableMetadata) => {
            "rebuild dialogue cue cache: existing cache metadata is missing or unreadable"
                .to_string()
        }
        _ => "derive dialogue cues on run when no reusable cache exists".to_string(),
    };
    (
        ResolvedCues {
            cues: None,
            origin: CueOrigin::PendingAuto,
        },
        decision,
    )
}

#[cfg(test)]
#[path = "cues_tests.rs"]
mod tests;
