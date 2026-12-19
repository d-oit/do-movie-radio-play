# Separation Veto: Dev Per-Span Loss Analysis

**Date:** 2026-12-18
**Issue:** #531 (follow-up to #529 / PR #530)
**Scope:** Dev film only (`elephants_dream_2006_de`); no holdout was evaluated.

## Question

The opt-in Demucs separation veto closes the dialogue-leak gap but loses
narration retention. Where is that retention lost, and can true dialogue be
separated from non-dialogue bleed using the detector, cues, span duration,
level, or cue proximity?

## Inputs

- Film: `testdata/raw/elephants_dream_2006.mp4` (653,791 ms)
- Truth: `testdata/raw/elephants_dream_2006.de.srt`
- Detector timeline: `analysis/validation/detector/elephants_dream_2006_de.json`
- Derived Whisper cues: `base` at revision `ebe41f70d5b6dfa9166e2c581c45c9c0cfc57b66`,
  evidence floor 0.1, `>10 s` gate, pad 0.8 s (90 cues; 26 padded merged spans)
- Demucs track: `htdemucs`, 20 ms frames, -40 dB, CPU (653 speech spans)

Commands:

```sh
python3 scripts/transcribe_cues.py testdata/raw/elephants_dream_2006.mp4 \
  testdata/raw/elephants_dream_2006_derived_whisper.srt \
  --model base --model-revision ebe41f70d5b6dfa9166e2c581c45c9c0cfc57b66 \
  --min-vad-evidence 0.1
python3 scripts/research/demucs_vocals.py testdata/raw/elephants_dream_2006.mp4 \
  testdata/raw/elephants_dream_2006_vocals.json \
  --model htdemucs --frame-ms 20 --threshold-db -40 --device cpu
python3 scripts/research/separation_loss.py \
  --truth testdata/raw/elephants_dream_2006.de.srt \
  --cues testdata/raw/elephants_dream_2006_derived_whisper.srt \
  --detector-timeline analysis/validation/detector/elephants_dream_2006_de.json \
  --separation-track testdata/raw/elephants_dream_2006_vocals.json \
  --total-ms 653791 --pad 0.8 \
  --output analysis/validation/separation-loss-elephants-dream-dev.json
```

## Headline

- Candidate narration: **322.46 s**.
- Vetoed by separation: **39.96 s** (12.39% of candidate narration).
- Useful dialogue veto: **3.77 s**; leak fell from **7.47 s (2.32%)** to
  **3.70 s (1.31%)**.
- Non-dialogue bleed (lost retention): **36.19 s** (90.57% of vetoed time).
  Retained narration fell from **314.99 s** to **278.80 s**; the loss is
  **11.49%** of baseline retained time.
- Of 229.64 s of Demucs vocal activity, only **39.96 s** overlaps candidate
  narration; **70.80 s** is already inside cue-excluded windows and **118.88 s**
  overlaps detector speech.

## Where the bleed sits

143 Demucs spans overlap candidate narration (one loss region each).

### By span duration

| Span duration | Spans | Vetoed ms | Useful ms | Bleed ms |
|---|---:|---:|---:|---:|
| <100 ms | 86 | 3,140 | 60 | 3,080 |
| 100–250 ms | 28 | 4,360 | 230 | 4,130 |
| 250–500 ms | 5 | 1,800 | 0 | 1,800 |
| 500–1000 ms | 8 | 5,340 | 0 | 5,340 |
| 1–2 s | 7 | 8,580 | 1,921 | 6,659 |
| 2–5 s | 7 | 15,220 | 1,490 | 13,730 |
| ≥5 s | 2 | 1,520 | 67 | 1,453 |

Short fragments (<1 s) account for 14.35 s of bleed across 127 spans; longer
spans (≥1 s) account for 21.84 s across 16 spans. Duration alone does not
separate useful vetoes: the ≥1 s group still contains 3.48 s of useful veto.

### By distance from the nearest raw cue

Loss regions are outside padded cues by construction, so none overlap a raw
cue. Most lie far from any cue:

| Raw-cue gap | Regions | Vetoed ms | Useful ms | Bleed ms |
|---|---:|---:|---:|---:|
| ≤1 s | 13 | 5,000 | 1,170 | 3,830 |
| ≤2 s | 29 | 5,340 | 387 | 4,953 |
| ≤5 s | 21 | 10,920 | 1,318 | 9,602 |
| >5 s | 80 | 18,700 | 893 | 17,807 |

### By peak level inside the loss region

| Peak dB | Regions | Vetoed ms | Useful ms | Bleed ms |
|---|---:|---:|---:|---:|
| -40..-35 | 82 | 3,920 | 160 | 3,760 |
| -35..-30 | 23 | 6,120 | 477 | 5,643 |
| -30..-25 | 23 | 11,700 | 130 | 11,570 |
| -25..-20 | 8 | 3,060 | 693 | 2,367 |
| ≥-20 | 7 | 15,160 | 2,308 | 12,852 |

High-level Demucs regions are not automatically true dialogue: the ≥-20 dB
bin contains 12.85 s of bleed alongside 2.31 s of useful veto.

## Implication for #531

On the dev film, most retention loss is non-dialogue bleed, but no single
simple feature isolates it: bleed appears in short fragments and long spans,
far from cues, and at both low and high levels. A retention-preserving policy
needs span-level agreement or a non-binary veto rather than a single global
threshold. Any policy or threshold must be calibrated on dev data only and
then confirmed on the untouched holdout.

The non-binary policy sweep is recorded in
`plans/research/separation-policy-dev.md`.

Full per-span rows: `analysis/validation/separation-loss-elephants-dream-dev.json`.
