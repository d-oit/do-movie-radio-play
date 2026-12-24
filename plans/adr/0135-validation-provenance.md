# ADR-135: Validation reports record detector settings and truth identity

**Accepted (2026-12-23, issue #538).** `timeline validate` writes an optional
`provenance` object into `ValidationReport` (schema version 1). Reports from
before provenance deserialize with `provenance: null`; scoring values are
unchanged because provenance is attached after scoring.

## Fields

- `schema_version`, `tool_version`.
- `detector`: resolved VAD engine, configured energy threshold, threshold
  delta and effective threshold (`energy_threshold + vad_threshold_delta`),
  sample rate, frame length, speech hangover, merge gap, minimum speech and
  non-voice durations, optional maximum non-voice duration and
  `parallel_features`.
- `calibration`: `not_used`, or the profile's name, id (`unknown` when absent),
  version and energy threshold delta. Local profile paths are omitted.
- `scoring_duration`: scored milliseconds plus whether the duration was an
  explicit `--total-ms` or inferred from the segment timelines.
- `input`: streaming FNV-1a 64-bit digest and byte size of the media file,
  matching the production artifact digest format. Media are read once in
  64 KiB chunks; no audio is embedded.
- `truth`: source branch (`truth_json`, `subtitles` or `dataset_manifest`),
  normalized segment count, speech annotation count and a digest over the
  ordered normalized annotations. The truth file name, manifest name, raw
  subtitle text and parent directories are not hashed, so provenance is
  stable across directories.

## Comparing detectors

Keep `profile`, `tolerance_ms`, `input`, `truth`, `scoring_duration` and the
sample-rate/frame/duration settings in `detector` constant; vary only
`vad_engine`, `energy_threshold`, the threshold delta/effective threshold,
`parallel_features` and `calibration`.
