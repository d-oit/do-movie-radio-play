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

const TRANSCRIBE_SCRIPT: &str = "scripts/transcribe_cues.py";
const ENV_PYTHON: &str = "MRPLAY_PYTHON";
const ENV_PAD_MS: &str = "MRPLAY_DERIVED_CUE_PAD_MS";
const ENV_EVIDENCE_FLOOR: &str = "MRPLAY_DERIVED_CUE_EVIDENCE_FLOOR";
const MAX_DERIVED_CUE_PAD_MS: u64 = 4_000;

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
fn transcribe(movie: &Path, out: &Path, evidence_floor: f32) -> bool {
    let python = std::env::var(ENV_PYTHON).unwrap_or_else(|_| "python3".to_string());
    let mut cmd = Command::new(python);
    cmd.arg(TRANSCRIBE_SCRIPT).arg(movie).arg(out);
    cmd.arg("--min-vad-evidence")
        .arg(evidence_floor.to_string());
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
/// to-text cues go to the sibling `.stt.srt` so exact and derived never mix.
pub(crate) fn resolve_cues(
    movie: &Path,
    explicit: Option<PathBuf>,
    language: Option<&str>,
    cache: &Path,
    auto: bool,
    evidence_floor: f32,
) -> Option<Cues> {
    if let Some(path) = explicit {
        return exact(path);
    }
    if let Some(found) = sidecar_candidates(movie, language)
        .into_iter()
        .find(|p| has_cues(p))
    {
        info!(path = %found.display(), "using sidecar subtitles as dialogue cues");
        return exact(found);
    }
    if !auto {
        return None;
    }
    if has_cues(cache) {
        info!(path = %cache.display(), "reusing embedded-track dialogue cues");
        return exact(cache.to_path_buf());
    }
    if extract_embedded(movie, cache) {
        info!("using embedded subtitle track as dialogue cues");
        return exact(cache.to_path_buf());
    }
    // Key the derived-cue cache on the evidence floor so reruns with a
    // different floor re-derive instead of silently reusing stale cues.
    let stt = cache.with_extension(format!("stt-{evidence_floor}.srt"));
    if has_cues(&stt) {
        info!(path = %stt.display(), "reusing speech-to-text dialogue cues");
        return Some(Cues {
            path: stt,
            derived: true,
        });
    }
    if transcribe(movie, &stt, evidence_floor) {
        info!(path = %stt.display(), "derived dialogue cues by speech-to-text");
        return Some(Cues {
            path: stt,
            derived: true,
        });
    }
    warn!("no dialogue cues available: narration relies on the VAD alone and may overlap speech");
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sidecar_prefers_language_specific_file() {
        let c = sidecar_candidates(Path::new("/m/film.mkv"), Some("de"));
        assert_eq!(
            c,
            vec![
                PathBuf::from("/m/film.de.srt"),
                PathBuf::from("/m/film.srt")
            ]
        );
        assert_eq!(
            sidecar_candidates(Path::new("/m/film.mkv"), None),
            vec![PathBuf::from("/m/film.srt")]
        );
    }

    const CUE: &str = "1\n00:00:01,000 --> 00:00:02,000\n[speech]\n";

    fn exact_cues(path: PathBuf) -> Option<Cues> {
        Some(Cues {
            path,
            derived: false,
        })
    }

    #[test]
    fn explicit_wins_and_sidecar_is_found() {
        let dir = tempfile::tempdir().unwrap();
        let movie = dir.path().join("film.mp4");
        std::fs::write(dir.path().join("film.srt"), CUE).unwrap();
        let cache = dir.path().join("cache.srt");
        let explicit = PathBuf::from("/x.srt");
        assert_eq!(
            resolve_cues(&movie, Some(explicit.clone()), None, &cache, true, 0.1),
            exact_cues(explicit)
        );
        assert_eq!(
            resolve_cues(&movie, None, None, &cache, false, 0.1),
            exact_cues(dir.path().join("film.srt"))
        );
    }

    #[test]
    fn caches_are_reused_and_speech_to_text_is_marked_derived() {
        let dir = tempfile::tempdir().unwrap();
        let movie = dir.path().join("film.mp4");
        let cache = dir.path().join("film.cues.srt");
        assert_eq!(resolve_cues(&movie, None, None, &cache, false, 0.1), None);
        std::fs::write(&cache, CUE).unwrap();
        assert_eq!(
            resolve_cues(&movie, None, None, &cache, true, 0.1),
            exact_cues(cache.clone())
        );
        std::fs::remove_file(&cache).unwrap();
        let stt = dir.path().join("film.cues.stt-0.1.srt");
        std::fs::write(&stt, CUE).unwrap();
        assert_eq!(
            resolve_cues(&movie, None, None, &cache, true, 0.1),
            Some(Cues {
                path: stt,
                derived: true
            })
        );
        assert!(!has_cues(&dir.path().join("missing.srt")));
    }

    static ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    #[test]
    fn cue_tuning_defaults_match_the_shipped_values() {
        let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let t = resolve_cue_tuning(None, None).unwrap();
        assert_eq!(t, CueTuning::default());
        assert_eq!(t.pad_ms, movie_radio_goap::DEFAULT_DERIVED_CUE_PAD_MS);
        assert_eq!(
            t.evidence_floor,
            movie_radio_goap::DEFAULT_DERIVED_CUE_EVIDENCE_FLOOR
        );
    }

    #[test]
    fn cue_tuning_flags_win_and_ranges_are_enforced() {
        let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        std::env::set_var("MRPLAY_DERIVED_CUE_PAD_MS", "nope");
        assert_eq!(
            resolve_cue_tuning(Some(1_500), Some(0.3)).unwrap(),
            CueTuning {
                pad_ms: 1_500,
                evidence_floor: 0.3
            }
        );
        assert!(resolve_cue_tuning(Some(4_001), None).is_err());
        assert!(resolve_cue_tuning(None, Some(1.5)).is_err());
        assert!(resolve_cue_tuning(None, Some(-0.1)).is_err());
        std::env::remove_var("MRPLAY_DERIVED_CUE_PAD_MS");
    }

    #[test]
    fn cue_tuning_env_empty_values_fall_back_to_defaults() {
        let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        std::env::set_var("MRPLAY_DERIVED_CUE_PAD_MS", "");
        std::env::set_var("MRPLAY_DERIVED_CUE_EVIDENCE_FLOOR", "   ");
        assert_eq!(
            resolve_cue_tuning(None, None).unwrap(),
            CueTuning::default()
        );
        std::env::remove_var("MRPLAY_DERIVED_CUE_PAD_MS");
        std::env::remove_var("MRPLAY_DERIVED_CUE_EVIDENCE_FLOOR");
    }

    #[test]
    fn cue_tuning_env_overrides_are_parsed_and_validated() {
        let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        std::env::set_var("MRPLAY_DERIVED_CUE_PAD_MS", "1200");
        std::env::set_var("MRPLAY_DERIVED_CUE_EVIDENCE_FLOOR", "0.2");
        let t = resolve_cue_tuning(None, None).unwrap();
        assert_eq!(t.pad_ms, 1_200);
        assert!((t.evidence_floor - 0.2).abs() < f32::EPSILON);
        assert_eq!(resolve_cue_tuning(Some(100), None).unwrap().pad_ms, 100);
        std::env::set_var("MRPLAY_DERIVED_CUE_PAD_MS", "nope");
        assert!(resolve_cue_tuning(None, None).is_err());
        std::env::set_var("MRPLAY_DERIVED_CUE_PAD_MS", "9999");
        assert!(resolve_cue_tuning(None, None).is_err());
        std::env::remove_var("MRPLAY_DERIVED_CUE_PAD_MS");
        std::env::remove_var("MRPLAY_DERIVED_CUE_EVIDENCE_FLOOR");
    }
}
