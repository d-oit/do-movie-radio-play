//! The per-run pipeline context: decoded audio, timeline, narration, and the
//! artifacts later stages read and update.

use anyhow::{Context, Result};
use movie_radio_types::{
    AnalysisConfig, GapAnalysisOutput, SeparationPolicy, SeparationTrack, TimelineOutput,
};
use movie_radio_verification::VerificationReport;
use std::path::PathBuf;

use crate::narration_store::NarrationSource;

/// Default safety margin around speech-to-text derived dialogue cues.
pub const DEFAULT_DERIVED_CUE_PAD_MS: u64 = 800;
/// Default minimum Silero VAD evidence a derived cue must carry to be kept.
pub const DEFAULT_DERIVED_CUE_EVIDENCE_FLOOR: f32 = 0.1;

pub struct PipelineContext {
    pub movie_path: PathBuf,
    pub output_path: PathBuf,
    /// Explicit zero-based source audio ordinal (`0:a:N`); `None` keeps
    /// automatic FFmpeg stream selection.
    pub audio_track: Option<usize>,
    pub subtitles_path: Option<PathBuf>,
    pub config: AnalysisConfig,
    pub timeline: Option<TimelineOutput>,
    pub gap_analysis: Option<GapAnalysisOutput>,
    pub scripts: Option<Vec<crate::narrate::NarrationScript>>,
    /// Narration audio aligned 1:1 with `scripts` (same order/length);
    /// `None` marks a script whose synthesis failed.
    pub narration_audio: Vec<Option<movie_radio_voice::AudioOutput>>,
    /// File-backed samples for `narration_audio` entries. When present, a
    /// clip's samples live in the referenced file instead of `narration_audio`.
    pub(crate) narration_sources: Vec<Option<NarrationSource>>,
    /// Temporary directory holding the raw-f32 narration spools for this run.
    pub(crate) narration_spool: Option<tempfile::TempDir>,
    /// Provider for each `narration_audio` entry; keeps trace attribution honest.
    pub narration_provider: Vec<Option<String>>,
    pub original_audio: Option<crate::OriginalAudio>,
    pub sample_rate: u32,
    /// Optional voice synthesis config (providers, fallback chain, language, voice_id).
    pub voice_config: Option<movie_radio_voice::VoiceSynthesisConfig>,
    /// Adaptive thresholds after the `apply_learnings` action, when run.
    pub learning: Option<movie_radio_learning::adaptive_thresholds::AdaptiveThresholds>,
    /// Verification report produced by the `verify_quality` action.
    pub verification: Option<VerificationReport>,
    /// Adaptive-threshold state path; `None` keeps it in memory only.
    pub learning_state_path: Option<PathBuf>,
    /// Optional libsql database path for threshold history persistence.
    pub learning_db_path: Option<PathBuf>,
    /// Assembled radio play PCM samples after `assemble_radio_play` action.
    pub assembled_audio: Option<Vec<f32>>,
    /// Pre-mastering mix on disk, as raw little-endian mono `f32`.
    ///
    /// Assembly streams the mix here instead of keeping a full-length buffer in
    /// memory, and preservation verification reads windows from it. Owned so
    /// the file is removed when the run ends.
    pub assembled_mix: Option<tempfile::NamedTempFile>,
    /// Track and segment mapping artifact produced during assembly.
    pub track_map: Option<movie_radio_verification::TrackMap>,
    /// Provenance for every SFX asset mixed into this run.
    pub sfx_assets: Vec<movie_radio_types::SfxAssetProvenance>,
    /// Preservation and narration-placement report produced during verification.
    pub preservation_report: Option<movie_radio_verification::PreservationReport>,
    /// Mastering profile name used for normalization and quality validation.
    pub mastering_profile: String,
    /// Mastering quality report produced by assembly and re-checked by verification.
    pub mastering_report: Option<movie_radio_render::mastering::MasteringReport>,
    /// Skip trace recording and learning adaptations when true (`--no-learn`).
    pub no_learn: bool,
    /// Unique identifier for this pipeline run.
    pub run_id: Option<String>,
    /// Optional voice clone reference audio file path.
    pub voice_reference: Option<PathBuf>,
    /// Overrides the gap confidence threshold (lower = more narrated gaps).
    pub gap_confidence: Option<f32>,
    /// Cues came from speech-to-text, so gap clipping uses a wider safety pad.
    pub subtitles_derived: bool,
    /// Safety margin around each derived (speech-to-text) dialogue cue in ms.
    /// A cue-tuning sweep selects this; the default is the shipped value.
    pub derived_cue_pad_ms: u64,
    /// Minimum VAD evidence a derived cue must carry (`--min-vad-evidence`
    /// of `scripts/transcribe_cues.py`). Applied when cues are derived.
    pub derived_cue_evidence_floor: f32,
    /// Opt-in vocal-separation track; vocals it finds veto narration gaps.
    pub separation: Option<SeparationTrack>,
    /// Policy applied when `separation` is set (`binary` by default).
    pub separation_policy: SeparationPolicy,
    /// Prebuilt synthesizer chain for tests and offline runs.
    pub voice_orchestrator: Option<std::sync::Arc<movie_radio_voice::voice::SynthesisOrchestrator>>,
    /// Narrator configuration, known characters and the visual review report.
    pub visual: crate::narrate::visual::VisualPipelineState,
    /// Opt-in diarized speaker turns used as narration evidence (#483).
    pub diarization: Option<movie_radio_types::DiarizationTrack>,
}

impl PipelineContext {
    pub fn new(movie_path: PathBuf, output_path: PathBuf) -> Self {
        let config = AnalysisConfig::default();
        Self {
            movie_path,
            output_path,
            audio_track: None,
            subtitles_path: None,
            sample_rate: config.sample_rate_hz,
            config,
            timeline: None,
            gap_analysis: None,
            scripts: None,
            narration_audio: Vec::new(),
            narration_sources: Vec::new(),
            narration_spool: None,
            narration_provider: Vec::new(),
            original_audio: None,
            voice_config: None,
            verification: None,
            learning: None,
            learning_state_path: None,
            learning_db_path: None,
            assembled_audio: None,
            assembled_mix: None,
            track_map: None,
            sfx_assets: Vec::new(),
            preservation_report: None,
            mastering_profile: movie_radio_render::mastering::DEFAULT_PROFILE.to_string(),
            mastering_report: None,
            no_learn: false,
            run_id: None,
            voice_reference: None,
            gap_confidence: None,
            subtitles_derived: false,
            derived_cue_pad_ms: DEFAULT_DERIVED_CUE_PAD_MS,
            derived_cue_evidence_floor: DEFAULT_DERIVED_CUE_EVIDENCE_FLOOR,
            separation: None,
            separation_policy: SeparationPolicy::Binary,
            voice_orchestrator: None,
            visual: crate::narrate::visual::VisualPipelineState::default(),
            diarization: None,
        }
    }

    /// Returns the directory for this run's raw-f32 narration clips, creating
    /// the temporary directory on first use.
    pub(crate) fn ensure_narration_spool(&mut self) -> Result<PathBuf> {
        if self.narration_spool.is_none() {
            self.narration_spool =
                Some(tempfile::tempdir().context("create narration spool directory")?);
        }
        self.narration_spool
            .as_ref()
            .map(|dir| dir.path().to_path_buf())
            .context("narration spool directory unavailable")
    }
}
