# do-movie-radio-play

`do-movie-radio-play` extracts non-voice timeline segments from movie audio and produces radio play audio adaptations.

## What It Does

The tool processes movie audio to detect non-voice gaps (music, sound effects, ambience), generates scene descriptions
for audio description, synthesizes narrator voice tracks, and mixes final radio play master audio files.

## Prerequisites

- Rust 1.88 or higher (`rustc`, `cargo`, `rustfmt`, `clippy`)
- FFmpeg (required when processing non-WAV media containers)
- ALSA development libraries (`libasound2-dev` on Linux) when built with system playback support
- Optional speaker diarization for `voice samples --diarization`: `pip install pyannote.audio`.
  The `pyannote/speaker-diarization-3.1` weights are gated on Hugging Face — accept the
  conditions on the model page, then export an access token as `DIAZ_HF_TOKEN`.
- Optional speech-separation veto for `radio-play --separation-track`: `pip install demucs`.
  CPU-only is enough (`--device cpu`, the default; slow on feature-length audio). Demucs
  downloads the `htdemucs` weights on first use from Meta's public weight host (not
  Hugging Face) and caches them. Build the track with
  `python3 scripts/research/demucs_vocals.py <movie> vocals.json`.
  The default `binary` policy vetoes every vocal span; `--separation-policy calibrated`
  applies the dev-calibrated, holdout-confirmed policy (peak >= -18 dB and within 10 s
  of a dialogue cue; env `MRPLAY_SEPARATION_POLICY`).

Development setup script:

```bash
bash scripts/setup-dev-env.sh
```

## Build

```bash
cargo build --workspace --release
```

The compiled binary is placed at `target/release/timeline`.

## Commands

- `extract <INPUT> --output <JSON>`: Extract non-voice timeline segments from media file.
- `tag <INPUT_MEDIA> --input <JSON> --output <JSON>`: Assign acoustic classification tags (music, ambience) to segments.
- `prompt <INPUT_JSON> --output <JSON>`: Generate AI narration prompts for tagged non-voice segments.
- `review <INPUT_MEDIA> --input <JSON> [--output <HTML>]`: Generate interactive HTML review player.
- `calibrate <CORRECTIONS_DIR> [--profile <NAME>]`: Generate calibration report from manual correction files.
- `apply-calibration [--report <JSON>]`: Apply calibration parameters to active profile.
- `bench <INPUT_MEDIA> [--output <JSON>]`: Benchmark processing speed and stage timing metrics.
- `gen-fixtures [--output-dir <DIR>]`: Generate synthetic test WAV files for validation.
- `validate` (alias `eval`) `<INPUT_MEDIA> [--output <JSON>]`: Evaluate accuracy against ground truth annotations.
- `ai-voice-extract <INPUT_JSON> --output <JSON>`: Extract speech segments for voice replacement workflows.
- `verify-timeline <MEDIA> --timeline <JSON> [--output <JSON>]`: Validate segment spectral statistics against bounds.
- `update-thresholds`: Recalculate adaptive VAD thresholds using stored learning database runs.
- `learning-stats [--radio-play]`: Display summary statistics from local SQLite learning database.
- `learning-log [--last N]`: Show recent learning database records.
- `reset-learnings --confirm`: Reset learned threshold adaptations (run history is preserved).
- `export-learnings [--output <JSON>]`: Export learning database to JSON file.
- `learning-experiments`: List calibration runs, applied profile versions, and experiment records.
- `merge-timeline <INPUT> --output <JSON>`: Merge adjacent non-voice segments using gap duration thresholds.
- `export <INPUT> --output <FILE> --format <json|edl|vtt>`: Export timeline to JSON, EDL, or VTT format.
- `radio-play <MOVIE>`: Execute GOAP-driven radio play production (gap identification, narration, TTS, assembly). Derived-cue tuning: `--derived-cue-pad-ms` (default 800) and `--derived-cue-evidence-floor` (default 0.1), overridable via `MRPLAY_DERIVED_CUE_PAD_MS` / `MRPLAY_DERIVED_CUE_EVIDENCE_FLOOR`. Optional vocal-separation veto: `--separation-track <JSON>` with `--separation-policy binary|calibrated` (default `binary`; `MRPLAY_SEPARATION_POLICY`). Optional `--diarization <TURNS_JSON>` (same sidecar output as `voice samples --diarization`) attaches the diarized speaker turns within ±5 s of each narrated gap to its narration script (`speaker_context`) and, with LLM narration, to the evidence the model may cite; labels are anonymous diarization ids, not character names, and without the flag nothing changes.
- `preview --input <WAV>`: Stream audio file playback to system speakers (requires `playback` feature).
- `config validate [--config <TOML>]`: Validate application configuration format and values.
- `voice samples --character <NAME> --input <MOVIE> [--diarization <TURNS_JSON>] [--speaker <LABEL>]`: Extract per-character voice sample candidates. With `--diarization` (from `python3 scripts/research/diarize_cues.py <movie> turns.json`), clips come from single-speaker turns and carry speaker/purity metadata; `--speaker` pins extraction to one diarization label.
- `voice list`: Display inventory of stored voice references.
- `voice test --character <NAME> --text <TEXT>`: Synthesize speech using a stored character voice reference.
- `narrate [--scene <N>] [--dry-run]`: Render narrator prompt template or request narration text from LLM backend.
- `produce --input <MEDIA> [--output <FILE>] [--resume <CHECKPOINT>] [--dry-run]`: Produce the complete radio-play deliverable (decode → speech analysis → gap identification → narration planning → voice synthesis → assembly, plus `--verify-quality` when requested). Every stage commits its artifacts before its checkpoint entry, so `--resume` re-runs only the stages whose inputs, configuration or artifacts changed. `--dry-run` prints the real stage graph, input fingerprints, voice chain and the provider credentials each stage needs.

Each production keeps its checkpoint, stage artifacts, manifests and reports in a distinct work directory: `<output parent>/produce_<output stem>/` when `--output` is given, or `<input parent>/produce_<input stem>/` otherwise. The deliverable stays at the requested `--output` path, so `--resume` continues with `<work dir>/checkpoint.json`. Embedded and speech-to-text cue caches record the media identity, language and evidence floor beside the cue file; stale or metadata-less legacy caches are ignored and re-derived rather than reused.

`produce` and `radio-play` execute the same production-stage contract. Use `radio-play --timeline <JSON> --analyze-only` for analysis only (gap analysis output); use `produce` when you want a checkpointed, resumable run whose deliverable is the assembled radio play rather than the source audio.

## Configuration

Production runs use the default analysis configuration with the Silero VAD
engine; `config/profiles/` holds only hand-authored task profiles
(`radio-play`, `all-gaps`, `ai-voice-replacement`) for `--profile` consumers.
The retired energy-fitted sweep profiles live under `plans/research/profiles/`
as archived research artifacts (ADR-0133).

### AnalysisConfig Fields

- `sample_rate_hz`: Audio sample rate in Hz (default: 16000).
- `frame_ms`: Analysis window duration in milliseconds (default: 20).
- `speech_hangover_ms`: Post-speech hangover duration in milliseconds (default: 300).
- `merge_gap_ms`: Gap threshold for merging adjacent segments in milliseconds (default: 250).
- `min_speech_ms`: Minimum speech segment duration in milliseconds (default: 120).
- `min_non_voice_ms`: Minimum non-voice segment duration in milliseconds (default: 10000).
- `max_non_voice_ms`: Optional maximum non-voice segment duration in milliseconds (default: null).
- `energy_threshold`: Baseline RMS threshold for speech classification (default: 0.015).
- `vad_threshold_delta`: Delta added to baseline energy threshold (default: 0.0).
- `prompt_min_duration_ms`: Minimum segment duration for prompt generation in milliseconds (default: 2500).
- `prompt_min_confidence`: Minimum confidence threshold for prompt generation (default: 0.65).
- `vad_engine`: Classification engine ("energy", "spectral", "hybrid", "webrtc", "silero", default: "energy").
- `parallel_features`: Enable multi-threaded feature extraction (default: true).
- `merge_options`: Optional merge strategy configuration object (`min_gap_to_merge`, `merge_strategy`, etc.).
- `spectral_flatness_max`: Upper bound threshold for spectral flatness (default: null).
- `spectral_entropy_min`: Lower bound threshold for spectral entropy (default: null).
- `spectral_centroid_min`: Lower bound threshold for spectral centroid in Hz (default: null).
- `spectral_centroid_max`: Upper bound threshold for spectral centroid in Hz (default: null).
- `voice_synthesis`: Configuration object for TTS providers and fallback chains (default: null).
- `chunk_duration_sec`: Duration in seconds for chunked parallel processing (default: null).
- `profile_id`: Profile identifier string (default: null).
- `version`: Integer profile version number (default: null).
- `experiment_tags`: Array of string tags for tracking experiment parameters.
- `sound_effects`: Configuration object for SFX indexing, local paths, and API backends (default: null).

### Sound Effects

Non-voice segments can layer extra clips under the assembled radio play. Clips
come from a local library laid out as `assets/sfx/<tag>/<clip>.{wav,mp3,flac,ogg}`.
Tags are derived from the folder names and the clip's file-name parts
(`rain/soft_rain.wav` carries `rain`, `soft`, `soft_rain`).

- **Triggers** (`sfx_trigger` per segment): `none` adds nothing; `auto_select`
  picks the best clip for the segment's tags and optional mood (non-voice
  segments of 3 s or more with no trigger are filled this way); `specific`
  looks a clip up by id; `ai_generate` renders a clip from a prompt and needs
  the `ai_generate` backend enabled.
- **Deterministic**: the library index is sorted by path and candidates are
  ordered by provider, then clip id (file name without extension), then path,
  so the same library and trigger always select the same clip.
- **Offline by default**: the local backend reads only `assets/sfx` and makes
  no network calls. Freesound and `ai_generate` are off unless enabled.
- **No library, no change**: without `assets/sfx` (or when nothing matches) no
  effect is mixed and the output is byte-identical to the pass-through
  assembly; the film's own effects stay in the original track. Set
  `on_missing = "fail"` to abort instead of warning when a required clip is
  missing.

```toml
[sound_effects]
enabled = true            # false skips every backend
cache_dir = ".movie-radio/sfx-cache"
offline = false           # true serves cached assets only
on_missing = "warn"       # or "fail"

[sound_effects.local]
root = "./assets/sfx"
recursive = true
max_file_bytes = 50000000

[sound_effects.freesound]
enabled = false

[sound_effects.ai_generate]
enabled = false
```

### Narration Providers (LLM)

Gap narration prefers the structured LLM path whenever a provider credential
is configured (ADR-130 addendum, ADR-131); without one, the deterministic
template path is used and output is unchanged. Two supported backends:

- **OpenRouter (cloud)**: set the key environment variable named by
  `narrator.openrouter.api_key_env` (default `OPENROUTER_API_KEY`).
- **Ollama (local, no key)**: set `narrator.backend = "ollama_local"` and the
  model via `narrator.ollama_local.model` (default `llama3.1:8b`).

End-to-end local example with no cloud key:

```bash
# 1. Start Ollama and pull the narration model
ollama serve &
ollama pull llama3.1:8b

# 2. Point the narrator at it (config TOML)
#    [narrator]
#    backend = "ollama_local"
#    [narrator.ollama_local]
#    base_url = "http://localhost:11434"
#    model = "llama3.1:8b"

# 3. Produce — structured narration runs, per-window provenance lands in
#    <output>.llm-narration.json and the review player shows it
./target/release/timeline produce --input movie.mkv --output out/deliverable.wav
```

On provider failure the labelled acoustic fallback still produces a complete
deliverable; the failure is recorded per window in the report. Banned-filler
rejection (ADR-128) applies to every path including the LLM one.

### Segment Output Schema

- `start_ms`: Segment start timestamp in milliseconds.
- `end_ms`: Segment end timestamp in milliseconds.
- `kind`: Segment classification ("speech" or "non_voice").
- `confidence`: Classification confidence score between 0.0 and 1.0.
- `tags`: Array of acoustic tags (e.g., ["music"], ["ambience"]).
- `prompt`: Optional generated narration prompt string.
- `sfx_trigger`: Optional SFX trigger (`none`, `auto_select`, `specific`, `ai_generate`).

## Validation Workflow

Run validation scripts and quality checks:

```bash
python3 scripts/run_validation_manifest.py
python3 scripts/build_radio_play_readiness_report.py
RUSTUP_TOOLCHAIN=stable-x86_64-unknown-linux-gnu bash scripts/quality_gate.sh
```

For agent/contributor workflow instructions, see [AGENTS.md](AGENTS.md).

## Export

Supported export formats:

- `json`: Native timeline structure containing timestamps, confidence scores, tags, and prompts.
- `edl`: CMX 3600 Edit Decision List for video and audio editing applications.
- `vtt`: WebVTT format for subtitle timing.

## Known Limitations

- Direct audio decoding without FFmpeg is limited to 16-bit, 24-bit PCM, and 32-bit float WAV containers.
- Local neural TTS providers (Kokoro, Orpheus, Qwen3) require optional feature flags and model weights. Orpheus synthesis strictly requires a valid SNAC ONNX vocoder model configured via `vocoder_path` (e.g. `snac_24khz.onnx`); missing or invalid vocoder models trigger provider fallback.
