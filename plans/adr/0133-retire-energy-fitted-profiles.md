# ADR-0133: Retire Energy-Fitted Detector Profiles

**Status**: Accepted
**Date**: 2026-11-30
**Issues**: #486

## Context

`config/profiles/` shipped `legacy-optimized.json` and
`modern-optimized.json`, auto-generated from energy/FP threshold sweeps
(`scripts/optimize_radio_play_holdout.py`,
`scripts/generate_optimized_profiles.py`). Two findings make them misleading:

1. They are unused by production: `radio-play` runs the default config with
   the Silero VAD engine, and no Rust code loads `config/profiles/*.json`.
2. The knob they were fitted around is inert. The 2026-10-10 energy sweep
   (`scripts/research/profile_sweep.py`, 16 candidates) showed the energy
   threshold changes nothing from 0.0005 to 0.4 and every energy candidate
   collapses to "everything is a gap" (speech recall <= 0.02), against 0.84
   dev / 0.80 holdout for the shipped detector.

Shipping tuned-looking profiles that are both unused and fitted against a
dead knob implies a quality that does not exist.

## Decision

- Retire the fitted profiles: `legacy-optimized.json` and
  `modern-optimized.json` move to `plans/research/profiles/` as archived
  sweep artifacts, out of the shipped config surface.
- The only supported production configuration is the default config with the
  Silero engine. Hand-authored task profiles (`radio-play`, `all-gaps`,
  `ai-voice-replacement`, `default`) stay available for `--profile` consumers
  and research tooling.
- The sweep/generation scripts keep working, reading and writing the archived
  location (`plans/research/profiles/`) instead of `config/profiles/`.

## Re-fitting criteria

Re-introducing fitted profiles requires re-running
`scripts/research/profile_sweep.py` against the Silero engine and first
establishing that the tuned parameter measurably moves both dev and holdout
scores on the Silero pipeline (the GOAP_STATE note that Silero threshold
results were identical at 0.3/0.5/0.7 on Elephants Dream suggests the
threshold may be likewise inert; that must be ruled out before fitting).
Any quoted figure must name its mode and film split.

## Consequences

- `config/profiles/` no longer implies fitted quality that production does
  not use.
- No runtime behaviour change: nothing consumed the moved files.
- Research sweeps remain reproducible from the archived artifacts.
