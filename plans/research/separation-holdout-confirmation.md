# Separation veto holdout confirmation (Sprite Fright)

- **Date:** 2026-12-21
- **Issue:** #531 (follow-up to #529 / PR #530 and the dev calibration in PR #532)
- **Scope:** Untouched holdout film `sprite_fright_2021_en`; thresholds were fixed by the dev calibration (`plans/research/separation-calibration-dev.md`) and not re-selected here. `--separation-track` stays opt-in; the calibrated policy is available only via `--separation-policy calibrated`, and the default policy remains `binary`.
- **Artifact:** `analysis/validation/separation-confirmation-sprite-holdout.json`

## Question

Does the dev-selected separation-veto policy (`min_peak_db = -18`, `max_cue_gap_s = 10`, `edge_trim_ms = 0`) keep the dialogue-leak reduction and recover retention on the holdout compared with the binary veto?

## Inputs

- Film: `testdata/raw/sprite_fright_2021.webm` (629,861 ms)
- Truth: `testdata/raw/sprite_fright_2021.en.srt` (80 cues)
- Detector timeline: `analysis/validation/detector/sprite_fright_2021_en.json`
- Derived Whisper cues: `base` at revision `ebe41f70d5b6dfa9166e2c581c45c9c0cfc57b66`, evidence floor 0.1, `>10 s` gate, pad 0.8 s (127 cues; 31 padded segments)
- Demucs track: `htdemucs`, 20 ms frames, -40 dB, CPU (626 speech spans)

Commands:

```sh
pip install faster-whisper "av==13.1.0" demucs
python3 scripts/transcribe_cues.py testdata/raw/sprite_fright_2021.webm \
  testdata/raw/sprite_fright_2021_derived_whisper.srt --model base \
  --model-revision ebe41f70d5b6dfa9166e2c581c45c9c0cfc57b66 --min-vad-evidence 0.1
python3 scripts/research/demucs_vocals.py testdata/raw/sprite_fright_2021.webm \
  testdata/raw/sprite_fright_2021_vocals.json --model htdemucs --frame-ms 20 \
  --threshold-db -40 --device cpu
python3 scripts/research/separation_confirm.py \
  --truth testdata/raw/sprite_fright_2021.en.srt \
  --cues testdata/raw/sprite_fright_2021_derived_whisper.srt \
  --detector-timeline analysis/validation/detector/sprite_fright_2021_en.json \
  --separation-track testdata/raw/sprite_fright_2021_vocals.json \
  --total-ms 629861 --pad 0.8 --film sprite_fright_2021_en \
  --output analysis/validation/separation-confirmation-sprite-holdout.json
```

## Headline

| Policy | Leak | Retained | Vetoed | Useful veto | Bleed | Efficiency |
|---|---:|---:|---:|---:|---:|---:|
| No veto | 8.45% (10,850 ms) | 117.59 s (40.75%) | 0 | 0 | 0 | - |
| Binary veto (-40 dB, no filter) | 0.44% (240 ms) | 54.90 s (19.03%) | 73.30 s | 10.61 s | 62.69 s | 14.47% |
| **Calibrated balanced** (-18 dB, gap 10 s, trim 0) | **0.39% (260 ms)** | **66.34 s (22.99%)** | 61.84 s | 10.59 s | 51.25 s | 17.12% |
| Calibrated medium (-18 dB, gap 4 s, trim 200 ms) | 2.83% | 75.11 s | 51.14 s | 8.66 s | 42.48 s | 16.94% |
| Calibrated high retention (-14 dB, gap 6 s, trim 200 ms) | 2.92% | 72.87 s | 53.38 s | 8.66 s | 44.72 s | 16.23% |
| Shortlist: peak -20 dB + gap 10 s | 0.40% | 64.14 s | 64.04 s | 10.59 s | 53.45 s | 16.54% |
| Shortlist: peak -20 dB | 0.40% | 64.14 s | 64.04 s | 10.59 s | 53.45 s | 16.54% |
| Shortlist: cue gap 1 s | 3.43% | 77.35 s | 48.34 s | 8.10 s | 40.24 s | 16.76% |

- The balanced policy meets the 5% leak floor, has lower leak than binary (0.39% vs 0.44%), and retains +11.44 s more narration; it dominates binary on both metrics.
- Retention recovery is partial: the calibrated policy still gives up 51.25 s of the no-veto 117.59 s to Demucs bleed (82.9% of its 61.84 s veto).
- The medium policy retains 75.11 s at 2.83% leak; the high-retention point is dominated by medium here (lower retention and slightly higher leak).

## Baseline note

The current `transcribe_cues.py` derivation yields 127 cues and reproduces the committed `cue-path-sweep-real.json` shipped baseline (8.45% leak, 117.59 s retained) exactly. The earlier #529 report recorded 136 cues and a 7.99% / 156.07 s baseline; absolute values therefore differ from that report, while policy comparisons on this cue set are direct.

## Outcome

- The calibrated policy is exposed as an explicit opt-in: `radio-play --separation-track <track.json> --separation-policy calibrated` (or `MRPLAY_SEPARATION_POLICY=calibrated`).
- `--separation-track` stays opt-in and the default policy remains `binary`.
- The remaining gap is the 51.25 s of Demucs bleed; no further policy change is made here.
