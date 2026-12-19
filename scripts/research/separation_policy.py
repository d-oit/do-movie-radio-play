#!/usr/bin/env python3
"""Evaluate non-binary Demucs separation-veto policies on a dev film.

The shipped opt-in veto removes every candidate narration window that overlaps
a Demucs vocal-activity span, including spans that are only bleed (music or
effects routed into the vocals stem). This tool measures retention-preserving
alternatives: minimum span duration, edge trim, peak/mean level floors,
high-level frame fraction, frame-level thresholds, cue-proximity agreement,
pre-merge gap and combinations. The no-veto baseline and the current binary
veto are recorded for comparison.

Use dev films for calibration only; holdout films are for later confirmation.
Nothing here changes the pipeline or the default veto policy.

Usage:
  separation_policy.py --truth T.srt --cues C.srt --detector-timeline D.json \
      --separation-track V.json --total-ms N --pad 0.8 --output OUT.json \
      [--silero-probabilities P.json]
"""

import argparse
import math
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

from demucs_vocals import speech_spans  # noqa: E402
from evaluate_cue_path import (  # noqa: E402
    evaluate,
    intersect,
    load_detector_non_voice,
    load_json,
    load_separation_speech,
    merge,
    pad_spans,
    parse_srt,
    subtract,
    total,
    write_json,
)
from separation_loss import distance_to_nearest, span_level_stats  # noqa: E402


def merge_with_gap(spans, gap_ms):
    """Merge spans separated by at most `gap_ms` milliseconds."""
    out = []
    for start, end in sorted(spans):
        if end <= start:
            continue
        if out and (start - out[-1][1]) * 1000 <= gap_ms + 1e-6:
            out[-1] = (out[-1][0], max(out[-1][1], end))
        else:
            out.append((start, end))
    return out


def expand_spans(spans, margin_s, total_s=None):
    """Grow each span by `margin_s` on both sides, optionally clamped."""
    out = []
    for start, end in spans:
        lo = max(0.0, start - margin_s)
        hi = end + margin_s
        if total_s is not None:
            hi = min(total_s, hi)
        if hi > lo:
            out.append((lo, hi))
    return out


def _frame_levels(frames_db, frame_ms, span):
    if not frames_db or frame_ms <= 0:
        return []
    start_ms = int(round(span[0] * 1000))
    end_ms = int(round(span[1] * 1000))
    lo = min(len(frames_db), max(0, start_ms // frame_ms))
    hi = min(len(frames_db), max(lo, math.ceil(end_ms / frame_ms)))
    return frames_db[lo:hi]


def high_level_fraction(frames_db, frame_ms, span, high_db):
    """Fraction of frames in `span` at or above `high_db`."""
    levels = _frame_levels(frames_db, frame_ms, span)
    if not levels:
        return 0.0
    return sum(1 for level in levels if level >= high_db) / len(levels)


def silero_peak_prob(probs, step_s, span):
    """Peak speech probability over windows overlapping `span`."""
    if not probs or step_s <= 0:
        return 0.0
    lo = max(0, int(span[0] / step_s))
    hi = min(len(probs), max(lo + 1, math.ceil(span[1] / step_s)))
    window = probs[lo:hi]
    return max(window) if window else 0.0


def build_veto_spans(
    separation_spans,
    *,
    frames_db=None,
    frame_ms=20,
    raw_cues=None,
    silero_probs=None,
    silero_step_s=0.032,
    total_s=None,
    frame_threshold_db=None,
    merge_gap_ms=0.0,
    min_duration_ms=0.0,
    min_peak_db=None,
    min_mean_db=None,
    min_high_fraction=None,
    high_db=-30.0,
    max_cue_gap_s=None,
    cue_core_margin_s=None,
    edge_trim_ms=0.0,
    min_silero_peak=None,
):
    """Apply a policy to separation spans, returning the spans to veto.

    Filters run in a fixed order: optional frame-threshold recomputation,
    merge gap, cue-gap filter, minimum duration, level filters, Silero
    agreement, edge trim, then cue-proximal core clipping.
    """
    if frame_threshold_db is not None:
        if frames_db is None:
            raise ValueError("frame_threshold_db needs frames_db")
        spans = [
            (start / 1000, end / 1000)
            for start, end in speech_spans(frames_db, frame_ms, frame_threshold_db)
        ]
    else:
        spans = merge(separation_spans)
    if merge_gap_ms > 0:
        spans = merge_with_gap(spans, merge_gap_ms)
    if max_cue_gap_s is not None:
        if raw_cues is None:
            raise ValueError("max_cue_gap_s needs raw_cues")
        spans = [
            span for span in spans if distance_to_nearest(span, raw_cues) <= max_cue_gap_s
        ]
    if min_duration_ms > 0:
        spans = [
            span for span in spans if (span[1] - span[0]) * 1000 >= min_duration_ms
        ]
    if min_peak_db is not None or min_mean_db is not None or min_high_fraction is not None:
        if frames_db is None:
            raise ValueError("level filters need frames_db")
        kept = []
        for span in spans:
            peak, mean = span_level_stats(frames_db, frame_ms, span)
            if peak is None:
                continue
            if min_peak_db is not None and peak < min_peak_db:
                continue
            if min_mean_db is not None and mean < min_mean_db:
                continue
            if min_high_fraction is not None and high_level_fraction(
                frames_db, frame_ms, span, high_db
            ) < min_high_fraction:
                continue
            kept.append(span)
        spans = kept
    if min_silero_peak is not None:
        if silero_probs is None:
            raise ValueError("min_silero_peak needs silero_probs")
        spans = [
            span
            for span in spans
            if silero_peak_prob(silero_probs, silero_step_s, span) >= min_silero_peak
        ]
    if edge_trim_ms > 0:
        trim_s = edge_trim_ms / 1000
        spans = [
            (start + trim_s, end - trim_s)
            for start, end in spans
            if end - start > 2 * trim_s
        ]
    if cue_core_margin_s is not None:
        if raw_cues is None:
            raise ValueError("cue_core_margin_s needs raw_cues")
        core = expand_spans(raw_cues, cue_core_margin_s, total_s)
        spans = intersect(spans, core)
    return merge(spans)


def score_baseline(
    truth, cues, detector_non_voice, total_s, pad_s, short_ms=1000
):
    return evaluate(
        truth,
        cues,
        total_s,
        pad_s,
        short_ms,
        detector_non_voice=detector_non_voice,
    )


def score_veto(
    truth, cues, detector_non_voice, veto_spans, total_s, pad_s, short_ms=1000
):
    truth_merged = merge(truth)
    detector_nv = merge(detector_non_voice)
    veto = merge(veto_spans)
    candidate = subtract(detector_nv, merge(pad_spans(cues, pad_s)))
    vetoed = intersect(candidate, veto)
    useful = intersect(vetoed, truth_merged)
    bleed = subtract(vetoed, truth_merged)
    metrics = evaluate(
        truth_merged,
        cues,
        total_s,
        pad_s,
        short_ms,
        detector_non_voice=detector_nv,
        separation_speech=veto,
    )
    vetoed_ms = total(vetoed) * 1000
    useful_ms = total(useful) * 1000
    bleed_ms = total(bleed) * 1000
    return {
        "scoring_mode": metrics["scoring_mode"],
        "dialogue_leak_ratio": metrics["dialogue_leak_ratio"],
        "narration_on_dialogue_ms": metrics["narration_on_dialogue_ms"],
        "narratable_retained_ms": metrics["narratable_retained_ms"],
        "narratable_retained_ratio": metrics["narratable_retained_ratio"],
        "narration_window_ms": metrics["narration_window_ms"],
        "separation_vetoed_ms": metrics["separation_vetoed_ms"],
        "useful_veto_ms": round(useful_ms, 1),
        "bleed_ms": round(bleed_ms, 1),
        "bleed_share_of_vetoed": round(bleed_ms / vetoed_ms, 4) if vetoed_ms else 0.0,
        "veto_efficiency": round(useful_ms / vetoed_ms, 4) if vetoed_ms else 0.0,
        "veto_span_count": len(veto),
    }


def policy_grid(silero_available=False):
    """Ordered (id, params) pairs for the dev policy sweep."""
    grid = [("binary", {})]
    for ms in (250, 500, 750, 1000, 1500, 2000):
        grid.append((f"min_duration_{ms}ms", {"min_duration_ms": ms}))
    for ms in (100, 200, 300, 500):
        grid.append((f"edge_trim_{ms}ms", {"edge_trim_ms": ms}))
    for db in (-35, -30, -25, -20):
        grid.append((f"min_peak_{db}db", {"min_peak_db": db}))
    for db in (-35, -30, -25):
        grid.append((f"min_mean_{db}db", {"min_mean_db": db}))
    for frac in (0.2, 0.3, 0.5, 0.7):
        grid.append(
            (f"min_high_fraction_{frac}", {"min_high_fraction": frac, "high_db": -30.0})
        )
    for db in (-35, -30, -25, -20):
        grid.append((f"frame_threshold_{db}db", {"frame_threshold_db": db}))
    for gap in (1, 2, 5, 10):
        grid.append((f"max_cue_gap_{gap}s", {"max_cue_gap_s": float(gap)}))
    for margin in (1, 2, 5, 10):
        grid.append((f"cue_core_margin_{margin}s", {"cue_core_margin_s": float(margin)}))
    for gap in (100, 200, 500):
        grid.append((f"merge_gap_{gap}ms", {"merge_gap_ms": gap}))
    grid.extend(
        [
            ("merge_gap_200ms+min_duration_1000ms", {"merge_gap_ms": 200, "min_duration_ms": 1000}),
            ("min_duration_1000ms+min_peak_-20db", {"min_duration_ms": 1000, "min_peak_db": -20}),
            ("min_peak_-20db+max_cue_gap_10s", {"min_peak_db": -20, "max_cue_gap_s": 10.0}),
            ("min_duration_1000ms+max_cue_gap_10s", {"min_duration_ms": 1000, "max_cue_gap_s": 10.0}),
            ("min_duration_500ms+min_peak_-25db", {"min_duration_ms": 500, "min_peak_db": -25}),
            (
                "min_duration_1000ms+min_peak_-20db+max_cue_gap_10s",
                {"min_duration_ms": 1000, "min_peak_db": -20, "max_cue_gap_s": 10.0},
            ),
            (
                "min_duration_500ms+min_peak_-20db+max_cue_gap_10s",
                {"min_duration_ms": 500, "min_peak_db": -20, "max_cue_gap_s": 10.0},
            ),
        ]
    )
    if silero_available:
        for prob in (0.05, 0.1, 0.2):
            grid.append((f"silero_peak_{prob}", {"min_silero_peak": prob}))
    return grid


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--truth", required=True)
    parser.add_argument("--cues", required=True)
    parser.add_argument("--detector-timeline", required=True)
    parser.add_argument("--separation-track", required=True)
    parser.add_argument("--total-ms", type=int, required=True)
    parser.add_argument("--pad", type=float, default=0.8)
    parser.add_argument("--short-utterance-ms", type=int, default=1000)
    parser.add_argument("--silero-probabilities", default=None)
    parser.add_argument("--output", required=True)
    args = parser.parse_args()

    track = load_json(Path(args.separation_track))
    frames_db = track.get("frames_db")
    frame_ms = track.get("frame_ms", 20)
    truth = parse_srt(Path(args.truth))
    cues = parse_srt(Path(args.cues))
    detector_nv = load_detector_non_voice(Path(args.detector_timeline))
    separation = load_separation_speech(Path(args.separation_track))
    raw_cues = merge(cues)
    total_s = args.total_ms / 1000

    silero_probs = None
    silero_step_s = 0.032
    if args.silero_probabilities:
        silero_payload = load_json(Path(args.silero_probabilities))
        silero_probs = silero_payload.get("probs")
        silero_step_s = silero_payload.get("step_s", silero_step_s)

    baseline = score_baseline(
        truth, cues, detector_nv, total_s, args.pad, args.short_utterance_ms
    )
    rows = []
    for policy_id, params in policy_grid(silero_available=silero_probs is not None):
        spans = build_veto_spans(
            separation,
            frames_db=frames_db,
            frame_ms=frame_ms,
            raw_cues=raw_cues,
            silero_probs=silero_probs,
            silero_step_s=silero_step_s,
            total_s=total_s,
            **params,
        )
        scored = score_veto(
            truth,
            cues,
            detector_nv,
            spans,
            total_s,
            args.pad,
            args.short_utterance_ms,
        )
        rows.append({"id": policy_id, "policy": params, **scored})

    binary = next(row for row in rows if row["id"] == "binary")
    for row in rows:
        row["retention_gain_vs_binary_ms"] = round(
            row["narratable_retained_ms"] - binary["narratable_retained_ms"], 1
        )
        row["leak_delta_vs_binary_pp"] = round(
            (row["dialogue_leak_ratio"] - binary["dialogue_leak_ratio"]) * 100, 2
        )
        row["retention_loss_vs_no_veto_ms"] = round(
            baseline["narratable_retained_ms"] - row["narratable_retained_ms"], 1
        )
        row["leak_reduction_vs_no_veto_ms"] = round(
            baseline["narration_on_dialogue_ms"] - row["narration_on_dialogue_ms"], 1
        )
        row["meets_5pct_leak_floor"] = row["dialogue_leak_ratio"] <= 0.05

    payload = {
        "inputs": {
            "truth": args.truth,
            "cues": args.cues,
            "detector_timeline": args.detector_timeline,
            "separation_track": args.separation_track,
            "silero_probabilities": args.silero_probabilities,
            "total_ms": args.total_ms,
        },
        "params": {
            "pad_s": args.pad,
            "short_utterance_ms": args.short_utterance_ms,
            "frame_ms": frame_ms,
            "threshold_db": track.get("threshold_db"),
            "silero_step_s": silero_step_s if silero_probs is not None else None,
        },
        "baseline_no_veto": baseline,
        "policies": rows,
    }
    write_json(Path(args.output), payload)
    print(
        f"baseline leak={baseline['dialogue_leak_ratio']*100:5.2f}% "
        f"retained={baseline['narratable_retained_ms']:7.0f}ms"
    )
    for row in rows:
        print(
            f"{row['id']:52s} leak={row['dialogue_leak_ratio']*100:5.2f}% "
            f"retained={row['narratable_retained_ms']:7.0f}ms "
            f"vetoed={row['separation_vetoed_ms']:6.0f}ms "
            f"useful={row['useful_veto_ms']:5.0f}ms "
            f"bleed={row['bleed_ms']:6.0f}ms"
        )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
