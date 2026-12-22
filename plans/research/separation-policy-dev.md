# Separation Veto: Non-Binary Policy Sweep (Dev)

**Date:** 2026-12-19
**Issue:** #531 (follow-up to #529 / PR #530 and part 1 PR #532)
**Scope:** Dev film only (`elephants_dream_2006_de`). No holdout was
evaluated, and the `--separation-track` veto and pipeline defaults are
unchanged.

## Question

The binary separation veto removes every candidate narration window that
overlaps a Demucs vocal-activity span. Part 1 showed most of that loss on the
dev film is non-dialogue bleed. Which non-binary policy recovers retention
while keeping the useful dialogue veto?

## Inputs

Same dev inputs as `plans/research/separation-loss-dev.md`:

- Film: `testdata/raw/elephants_dream_2006.mp4` (653,791 ms)
- Truth: `testdata/raw/elephants_dream_2006.de.srt`
- Detector timeline: `analysis/validation/detector/elephants_dream_2006_de.json`
- Derived Whisper cues: `base` at revision `ebe41f70d5b6dfa9166e2c581c45c9c0cfc57b66`,
  evidence floor 0.1, `>10 s` gate, pad 0.8 s (90 cues; 26 padded merged spans)
- Demucs track: `htdemucs`, 20 ms frames, -40 dB, CPU (653 speech spans)
- Silero agreement rows: bundled faster-whisper Silero VAD over 512-sample
  (32 ms) windows on the film's 16 kHz mono audio

Commands:

```sh
python3 scripts/research/separation_policy.py \
  --truth testdata/raw/elephants_dream_2006.de.srt \
  --cues testdata/raw/elephants_dream_2006_derived_whisper.srt \
  --detector-timeline analysis/validation/detector/elephants_dream_2006_de.json \
  --separation-track testdata/raw/elephants_dream_2006_vocals.json \
  --total-ms 653791 --pad 0.8 \
  --silero-probabilities /tmp/dev_silero_probs.json \
  --output analysis/validation/separation-policy-elephants-dream-dev.json
```

The optional Silero probabilities JSON (step 0.032 s) was generated with:

```sh
python3 -c "import json, numpy as np; from faster_whisper.audio import decode_audio; from faster_whisper.vad import get_vad_model; audio=decode_audio('testdata/raw/elephants_dream_2006.mp4', sampling_rate=16000); window=512; probs=np.asarray(get_vad_model()(audio[:len(audio)//window*window], num_samples=window)).reshape(-1); json.dump({'step_s': window/16000, 'probs':[round(float(p),4) for p in probs]}, open('/tmp/dev_silero_probs.json','w'))"
```

## Headline

- No-veto baseline: **2.32%** leak (7,467 ms), **314.99 s** retained (67.15%
  of 469.08 s narratable), narration window 322.46 s.
- Current binary veto (`htdemucs` at -40 dB): **1.31%** leak (3,699 ms),
  **278.80 s** retained (59.44%), 39.96 s vetoed: 3.77 s useful dialogue veto
  and 36.19 s bleed (efficiency 9.4%).
- Best dev efficiency: **`min_peak_-20db + max_cue_gap_10s`** — **1.28%** leak
  (3,989 ms), **307.47 s** retained (65.55%), 11.00 s vetoed: 3.48 s useful
  and 7.52 s bleed (efficiency 31.6%). It gains **+28.67 s** retained over
  the binary veto and remains 7.52 s below the no-veto baseline (that
  difference is the residual bleed).

Every policy below is under the 5% leak floor; the dev film already sits at
2.32% without a veto, so the 5% floor only becomes a real gate on the
holdout. "Retention below the baseline" is read against the current binary
separation-veto baseline (278.80 s retained); the dev candidate improves it
by 28.67 s.

## Representative operating points

Times in seconds; efficiency is useful veto / vetoed time. Full 40-row table
is in the artifact.

| Policy | Vetoed s | Useful s | Bleed s | Leak % | Retained s | Retained % | Gain vs binary s | Efficiency |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| binary (-40 dB) | 39.96 | 3.77 | 36.19 | 1.31 | 278.80 | 59.44 | 0.00 | 9.43% |
| min_duration 1000 ms | 25.32 | 3.48 | 21.84 | 1.34 | 293.15 | 62.49 | 14.35 | 13.74% |
| edge_trim 200 ms | 22.94 | 2.84 | 20.10 | 1.55 | 294.89 | 62.87 | 16.09 | 12.37% |
| min_peak -20 dB | 17.90 | 3.48 | 14.42 | 1.31 | 300.57 | 64.08 | 21.77 | 19.43% |
| min_mean -30 dB | 17.34 | 3.07 | 14.27 | 1.44 | 300.72 | 64.11 | 21.92 | 17.69% |
| min_high_fraction 0.2 | 21.26 | 3.61 | 17.65 | 1.28 | 297.34 | 63.39 | 18.54 | 16.97% |
| frame_threshold -30 dB | 14.44 | 1.73 | 12.71 | 1.86 | 302.29 | 64.44 | 23.49 | 12.00% |
| max_cue_gap 1 s | 7.58 | 1.56 | 6.02 | 1.88 | 308.97 | 65.87 | 30.17 | 20.54% |
| max_cue_gap 10 s | 28.86 | 3.77 | 25.09 | 1.26 | 289.90 | 61.80 | 11.10 | 13.06% |
| cue_core_margin 5 s | 17.46 | 2.88 | 14.59 | 1.51 | 300.41 | 64.04 | 21.61 | 16.47% |
| merge_gap 200 ms | 45.52 | 4.05 | 41.47 | 1.23 | 273.52 | 58.31 | -5.28 | 8.89% |
| silero_peak 0.1 | 12.10 | 1.87 | 10.23 | 1.80 | 304.77 | 64.97 | 25.97 | 15.48% |
| **min_peak -20 dB + max_cue_gap 10 s** | **11.00** | **3.48** | **7.52** | **1.28** | **307.47** | **65.55** | **28.67** | **31.62%** |

## Family findings

- **Duration floor:** 1 s removes 14.35 s of bleed while losing only 0.29 s of
  useful veto (efficiency 13.7%). 2 s drops useful veto too far (leak 1.93%).
- **Level floors:** peak -20 dB is the strongest single feature (efficiency
  19.4%, +21.77 s retained); mean -30 dB keeps slightly more retention with
  slightly less useful veto. Mean -25 dB loses almost all useful veto.
- **High-level fraction:** 0.2 reaches 3.61 s useful with 17.65 s bleed; higher
  fractions lose useful veto quickly.
- **Frame threshold:** raising the global Demucs threshold alone is
  inefficient (e.g. -30 dB: 1.73 s useful for 12.71 s bleed).
- **Cue agreement:** `max_cue_gap 1 s` keeps the most retention (308.97 s) but
  vetoes only 1.56 s useful; 10 s reaches 3.77 s useful but is less efficient.
  `cue_core_margin 5 s` is intermediate.
- **Silero agreement:** negative; a second Silero pass filters useful veto
  disproportionately (0.1 floor: 1.87 s useful for 10.23 s bleed, efficiency
  15.5%).
- **Pre-merge:** negative; joining gaps increases veto but reduces retention
  (merge_gap 200 ms is 5.28 s below the binary baseline for +0.28 s useful).
- **Combinations:** peak -20 dB + cue gap 10 s dominates on dev; adding
  min_duration 500 ms or 1000 ms leaves the result unchanged.
- **Edge trim:** smooth tradeoff; does not beat the level/cue combination.

## Dev shortlist for holdout confirmation (next step)

1. `min_peak_-20db + max_cue_gap_10s` — best dev efficiency and retention
   among policies with at least 3 s useful veto.
2. `min_peak_-20db` — single-feature policy with the same 3.48 s useful veto
   and 300.57 s retained.
3. `max_cue_gap_1s` — highest retention (308.97 s) with 1.56 s useful veto;
   lower leak reduction but a distinct tradeoff.

These were candidates for holdout confirmation. The combination thresholds were
selected after inspecting one dev film, so they must not be shipped as defaults
before holdout evaluation. `--separation-track` remains opt-in and unchanged.

The next dev-only calibration step is recorded in
`plans/research/separation-calibration-dev.md`.

Holdout confirmation of the calibrated policy was recorded on 2026-12-21 in
`plans/research/separation-holdout-confirmation.md`; the policy is available
only through `--separation-policy calibrated`, and the default remains `binary`.

Full rows and metadata:
`analysis/validation/separation-policy-elephants-dream-dev.json`.
