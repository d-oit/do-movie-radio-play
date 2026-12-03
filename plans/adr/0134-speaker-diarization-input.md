## ADR-134: Speaker diarization as an optional voice-sample input

**Accepted (2026-12-03, issue #483).** `voice samples` gains an optional
diarization track. It stays opt-in at every layer: the track is a CLI argument,
the heavy tooling is a Python sidecar, and the Rust pipeline has no new
dependency.

- `scripts/research/diarize_cues.py` runs pyannote
  `speaker-diarization-3.1` on 16 kHz mono audio and emits sorted turns as
  JSON (plus optional RTTM). The gated weights need an explicit
  `DIAZ_HF_TOKEN`; the sidecar fails with a recovery hint when it is missing.
- `DiarizationTrack` (`movie-radio-types`) validates, sorts and deduplicates
  turns, and reports contiguous runs per speaker. Sub-frame gaps (≤ 250 ms)
  inside one speaker are merged; they are resegmentation artifacts.
- With a track, `voice samples` slices clips only from single-speaker runs at
  least `min_sample_seconds` long, splitting long runs at the existing 15 s
  cap. A gap with no long enough single-speaker run falls back to whole-gap
  tiling, so extraction still yields references on sparse diarization.
- Each candidate records `speaker`, `speaker_purity` and `speaker_turn_count`
  (plus the overlapping turns) in its metadata; `voice list` surfaces purity
  and turn count. `--speaker` pins identity and never mixes two labels.
- Without `--diarization`, behavior is byte-for-byte the previous gap tiling.
  Character attribution in production still uses the existing configured
  characters; a dedicated character-assignment stage that consumes turns does
  not exist in this tree and remains a follow-up.

Voice consistency still depends on selecting a clean reference; diarization
removes cross-speaker contamination inside a clip but cannot name a speaker.
