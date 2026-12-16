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

const TRANSCRIBE_SCRIPT: &str = "scripts/transcribe_cues.py";
const ENV_PYTHON: &str = "MRPLAY_PYTHON";
const ENV_PAD_MS: &str = "MRPLAY_DERIVED_CUE_PAD_MS";
const ENV_EVIDENCE_FLOOR: &str = "MRPLAY_DERIVED_CUE_EVIDENCE_FLOOR";
const MAX_DERIVED_CUE_PAD_MS: u64 = 4_000;
const CUE_CACHE_SCHEMA_VERSION: u32 = 1;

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

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct CueCacheMeta {
    schema_version: u32,
    origin: String,
    media: InputIdentity,
    #[serde(default)]
    media_modified_unix_ns: u64,
    language: Option<String>,
    evidence_floor_bits: u32,
}

fn media_modified_unix_ns(path: &Path) -> u64 {
    std::fs::metadata(path)
        .ok()
        .and_then(|meta| meta.modified().ok())
        .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |duration| {
            duration.as_nanos().min(u64::MAX as u128) as u64
        })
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

fn transcribe(movie: &Path, out: &Path, evidence_floor: f32, language: Option<&str>) -> bool {
    let python = std::env::var(ENV_PYTHON).unwrap_or_else(|_| "python3".to_string());
    let mut cmd = Command::new(python);
    cmd.arg(TRANSCRIBE_SCRIPT).arg(movie).arg(out);
    cmd.arg("--min-vad-evidence")
        .arg(evidence_floor.to_string());
    if let Some(language) = normalized_language(language) {
        cmd.arg("--language").arg(language);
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

fn cache_meta_path(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_os_string();
    name.push(".origin.json");
    PathBuf::from(name)
}

fn write_cache_meta(
    path: &Path,
    origin: &str,
    movie: &Path,
    language: Option<&str>,
    evidence_floor: f32,
) {
    let media = match InputIdentity::capture(movie) {
        Ok(media) => media,
        Err(error) => {
            warn!(error = %error, cache = %path.display(), "cannot bind dialogue cue cache to media");
            return;
        }
    };
    let meta = CueCacheMeta {
        schema_version: CUE_CACHE_SCHEMA_VERSION,
        origin: origin.to_string(),
        media,
        media_modified_unix_ns: media_modified_unix_ns(movie),
        language: normalized_language(language),
        evidence_floor_bits: evidence_floor.to_bits(),
    };
    let meta_path = cache_meta_path(path);
    let bytes = match serde_json::to_vec_pretty(&meta) {
        Ok(bytes) => bytes,
        Err(error) => {
            warn!(error = %error, cache = %path.display(), "cannot encode dialogue cue cache metadata");
            return;
        }
    };
    if let Err(error) = std::fs::write(&meta_path, bytes) {
        warn!(error = %error, cache = %path.display(), "cannot write dialogue cue cache metadata");
    }
}

fn cache_meta_matches(
    path: &Path,
    origin: &str,
    movie: &Path,
    language: Option<&str>,
    evidence_floor: f32,
) -> bool {
    if !has_cues(path) {
        return false;
    }
    let meta_path = cache_meta_path(path);
    let bytes = match std::fs::read(&meta_path) {
        Ok(bytes) => bytes,
        Err(_) => {
            warn!(
                cache = %path.display(),
                "ignoring dialogue cue cache with unknown origin (missing metadata)"
            );
            return false;
        }
    };
    let meta: CueCacheMeta = match serde_json::from_slice(&bytes) {
        Ok(meta) => meta,
        Err(_) => {
            warn!(
                cache = %path.display(),
                "ignoring dialogue cue cache with unreadable origin metadata"
            );
            return false;
        }
    };
    let Ok(media) = InputIdentity::capture(movie) else {
        return false;
    };
    if meta.schema_version != CUE_CACHE_SCHEMA_VERSION
        || meta.origin != origin
        || meta.media != media
        || meta.media_modified_unix_ns != media_modified_unix_ns(movie)
    {
        return false;
    }
    if origin == "stt" {
        return meta.language == normalized_language(language)
            && meta.evidence_floor_bits == evidence_floor.to_bits();
    }
    true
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
    if cache_meta_matches(cache, "embedded", movie, language, evidence_floor) {
        info!(path = %cache.display(), "reusing embedded-track dialogue cues");
        return ResolvedCues {
            cues: exact(cache.to_path_buf()),
            origin: CueOrigin::Embedded,
        };
    }
    if extract_embedded(movie, cache) {
        write_cache_meta(cache, "embedded", movie, language, evidence_floor);
        info!("using embedded subtitle track as dialogue cues");
        return ResolvedCues {
            cues: exact(cache.to_path_buf()),
            origin: CueOrigin::Embedded,
        };
    }
    // Key the derived-cue cache on the evidence floor so reruns with a
    // different floor re-derive instead of silently reusing stale cues.
    let stt = cache.with_extension(format!("stt-{evidence_floor}.srt"));
    if cache_meta_matches(&stt, "stt", movie, language, evidence_floor) {
        info!(path = %stt.display(), "reusing speech-to-text dialogue cues");
        return ResolvedCues {
            cues: Some(Cues {
                path: stt,
                derived: true,
            }),
            origin: CueOrigin::Derived,
        };
    }
    if transcribe(movie, &stt, evidence_floor, language) {
        write_cache_meta(&stt, "stt", movie, language, evidence_floor);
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
) -> Option<Cues> {
    resolve_cues_detailed(movie, explicit, language, cache, auto, evidence_floor).cues
}

/// Dry-run counterpart of [`resolve_cues_detailed`]: never invokes ffmpeg or
/// the transcriber and never writes cache files. An auto-derived lookup with
/// no reusable cache is reported as `PendingAuto`.
pub(crate) fn preview_cues(
    movie: &Path,
    explicit: Option<&Path>,
    language: Option<&str>,
    cache: &Path,
    auto: bool,
    evidence_floor: f32,
) -> ResolvedCues {
    if let Some(path) = explicit {
        return ResolvedCues {
            cues: Some(Cues {
                path: path.to_path_buf(),
                derived: false,
            }),
            origin: CueOrigin::Explicit,
        };
    }
    if let Some(found) = sidecar_candidates(movie, language)
        .into_iter()
        .find(|p| has_cues(p))
    {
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
    if cache_meta_matches(cache, "embedded", movie, language, evidence_floor) {
        return ResolvedCues {
            cues: exact(cache.to_path_buf()),
            origin: CueOrigin::Embedded,
        };
    }
    let stt = cache.with_extension(format!("stt-{evidence_floor}.srt"));
    if cache_meta_matches(&stt, "stt", movie, language, evidence_floor) {
        return ResolvedCues {
            cues: Some(Cues {
                path: stt,
                derived: true,
            }),
            origin: CueOrigin::Derived,
        };
    }
    ResolvedCues {
        cues: None,
        origin: CueOrigin::PendingAuto,
    }
}

#[cfg(test)]
#[path = "cues_tests.rs"]
mod tests;
