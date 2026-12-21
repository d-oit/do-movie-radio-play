# Separation Veto: Dev-Only Threshold Calibration

**Date:** 2026-12-20
**Issue:** #531 (follow-up to PR #530 and PR #532)
**Scope:** Dev film only (`elephants_dream_2006_de`). No holdout was
evaluated. The `--separation-track` veto remains opt-in and pipeline defaults
are unchanged.

## Question

Part 2 shortlisted peak-level and cue-gap filters on the dev film. This step
calibrates those thresholds (and an optional edge-trim hysteresis) on dev data
only and records a reproducible selection rule and stability evidence.

Only one dev film is present in `testdata/validation/cue-eval-manifest.json`
(`elephants_dream_2006_de`); no other dev film exists to cross-check, and no
holdout film was read.

## Inputs and commands

Same dev inputs as `plans/research/separation-loss-dev.md`:

- Film: `testdata/raw/elephants_dream_2006.mp4` (653,791 ms)
- Truth: `testdata/raw/elephants_dream_2006.de.srt`
- Detector timeline: `analysis/validation/detector/elephants_dream_2006_de.json`
- Derived Whisper cues: `base` at revision `ebe41f70d5b6dfa9166e2c581c45c9c0cfc57b66`,
  evidence floor 0.1, `>10 s` gate, pad 0.8 s
- Demucs track: `htdemucs`, 20 ms frames, -40 dB, CPU (653 speech spans)

```sh
python3 scripts/research/separation_calibrate.py \
  --truth testdata/raw/elephants_dream_2006.de.srt \
  --cues testdata/raw/elephants_dream_2006_derived_whisper.srt \
  --detector-timeline analysis/validation/detector/elephants_dream_2006_de.json \
  --separation-track testdata/raw/elephants_dream_2006_vocals.json \
  --total-ms 653791 --pad 0.8 --max-leak-ratio 0.05 --min-useful-share 0.9 \
  --folds 5 \
  --output analysis/validation/separation-calibration-elephants-dream-dev.json
```

## Calibration rule

The fine grid has 330 policies:

- `min_peak_db`: -30 to -12 dB in 2 dB steps
- `max_cue_gap_s`: 1, 2, 3, 4, 5, 6, 8, 10, 12, 15, 20 s
- `edge_trim_ms` (hysteresis): 0, 100, 200 ms

A policy is eligible only when:

1. dialogue leak ratio is at most 5%;
2. retained narration is not below the current binary veto's retained time;
3. useful dialogue veto is at least 90% of the binary veto's useful dialogue
   veto.

Among eligible policies, maximize retained narration, then take the median
parameter vector of the tied plateau. This deterministic tie-break keeps the
chosen threshold away from the edge of an equivalent-parameter plateau.

## Selected policy

**`min_peak_db = -18 dB`, `max_cue_gap_s = 10 s`, `edge_trim_ms = 0 ms`**

- Leak: **1.28%** (3,989 ms), down 0.03 pp from the binary veto.
- Retained narration: **308.25 s** (65.71% of 469.08 s narratable), **+29.45 s**
  over the binary veto.
- Vetoed: **10.22 s** = **3.48 s** useful dialogue veto + **6.74 s**
  non-dialogue bleed; efficiency **34.03%** (vs binary 9.43%).
- Eligibility: leak floor yes, retention >= binary yes, useful veto
  3.48 s >= 90% of 3.77 s yes.

### Plateau

The exact same metrics appear for `min_peak_db = -18 dB`, `edge_trim_ms = 0`,
and `max_cue_gap_s` in **{6, 8, 10, 12, 15} s** (5 grid points). The selected
`10 s` is the median of that plateau. The peak-level edge is sharper: `-16 dB`
drops useful veto to 2.26 s while `-14 dB` drops it to 1.10 s, and `-12 dB`
removes every veto; `-20 dB` retains 307.47 s with more bleed.

## Operating points (dev)

All values are from the same dev run; each non-baseline row meets the 5% leak
floor and retains at least as much narration as the binary veto.

| Operating point | Policy | Vetoed s | Useful s | Bleed s | Leak % | Retained s | Retained % | Gain vs binary s | Efficiency |
|---|---|---:|---:|---:|---:|---:|---:|---:|---:|
| no veto | baseline | 0.00 | 0.00 | 0.00 | 2.32 | 314.99 | 67.15 | +36.19 | - |
| binary legacy | -40 dB, no filter | 39.96 | 3.77 | 36.19 | 1.31 | 278.80 | 59.44 | 0.00 | 9.43% |
| **calibrated balanced** | peak -18 dB, gap 10 s, trim 0 | **10.22** | **3.48** | **6.74** | **1.28** | **308.25** | **65.71** | **+29.45** | **34.03%** |
| calibrated medium | peak -18 dB, gap 4 s, trim 200 ms | 6.14 | 2.34 | 3.81 | 1.62 | 311.19 | 66.34 | +32.39 | 38.03% |
| calibrated high retention | peak -14 dB, gap 6 s, trim 200 ms | 1.44 | 1.06 | 0.38 | 1.99 | 314.62 | 67.07 | +35.82 | 73.82% |

The medium and high-retention rows preserve 62% and 28% of the binary veto's
useful dialogue veto respectively; they are recorded as tradeoff choices, not
as replacements for the balanced selection.

## Temporal-fold stability

The dev film was split into five equal contiguous folds (about 130.8 s each).
The selected policy compared with the binary veto on independently clipped
data:

| Fold | Time (s) | Binary leak % | Selected leak % | Binary retained s | Selected retained s |
|---:|---|---:|---:|---:|---:|
| 0 | 0.0–130.8 | 0.00 | 0.00 | 43.32 | 58.30 |
| 1 | 130.8–261.5 | 0.53 | 0.52 | 55.60 | 56.70 |
| 2 | 261.5–392.3 | 5.58 | 4.95 | 50.49 | 62.92 |
| 3 | 392.3–523.0 | 1.40 | 1.36 | 29.42 | 30.34 |
| 4 | 523.0–653.8 | 0.00 | 0.00 | 99.97 | 99.99 |

The selected policy has leak no higher and retention no lower than the binary
veto on **5/5** folds. Fold 2 is the only fold whose binary leak exceeds the
5% floor; the selected policy lowers it to 4.95% while retaining 12.43 s more
narration.

## Limits

- Calibration used a single dev film; there is no second dev film to check
  transfer. Temporal folds test within-film stability only.
- The fine grid has plateaus and sharp peaks because Demucs frame levels are
  sparse; the median-of-plateau rule addresses plateau selection, not
  cross-film transfer.
- These calibrated thresholds are candidates for the later holdout
  confirmation step; they are **not** shipped defaults. `--separation-track`
  stays opt-in with unchanged defaults.

Full grid rows, operating points, plateau and fold metrics:
`analysis/validation/separation-calibration-elephants-dream-dev.json`.

## Holdout confirmation (2026-12-21)

Recorded in `plans/research/separation-holdout-confirmation.md` and
`analysis/validation/separation-confirmation-sprite-holdout.json`. On Sprite
Fright the balanced policy gives 0.39% leak / 66.34 s retained versus binary
0.44% / 54.90 s and no-veto 8.45% / 117.59 s (51.25 s of bleed remains). The
calibrated policy is exposed only through `radio-play --separation-policy calibrated`
(env `MRPLAY_SEPARATION_POLICY`); `--separation-track` stays opt-in and the
default policy remains `binary`.
