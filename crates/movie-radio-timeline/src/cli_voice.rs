use clap::Subcommand;
use std::path::PathBuf;

#[derive(Debug, Subcommand)]
pub enum VoiceCommands {
    /// Extract voice candidates for a character into voice_samples/{character}.json.
    Samples {
        #[arg(long)]
        character: String,
        #[arg(long)]
        input: PathBuf,
        #[arg(long)]
        output: Option<PathBuf>,
        /// Speaker turns from `scripts/research/diarize_cues.py`; restricts
        /// clips to single-speaker runs and records purity metadata.
        #[arg(long)]
        diarization: Option<PathBuf>,
        /// Pin extraction to one diarization speaker label (requires
        /// `--diarization`).
        #[arg(long)]
        speaker: Option<String>,
    },
    /// List stored voice references.
    List,
    /// Synthesize text with a stored voice reference.
    Test {
        #[arg(long)]
        character: String,
        #[arg(long)]
        text: String,
        /// Sample file written by `voice samples --output`; defaults to
        /// `voice_samples/{character}.json`.
        #[arg(long)]
        samples_from: Option<PathBuf>,
    },
}
