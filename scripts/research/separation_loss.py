#!/usr/bin/env python3
"""Per-span loss analysis for the opt-in Demucs vocal-separation veto.

The veto removes every candidate narration window that overlaps a Demucs
vocal-activity span. This tool explains that loss span by span: how much was
true dialogue (useful) versus non-dialogue bleed (lost retention), how it sits
relative to detector non-voice and the Whisper cues, and how loss is
distributed by span duration, level and distance from the nearest cue.

Use dev films for calibration; holdout films are for later confirmation only.
The script does not change the pipeline or the veto policy.

Usage:
  separation_loss.py --truth T.srt --cues C.srt --detector-timeline D.json \
      --separation-track V.json --total-ms N --output OUT.json
"""

import argparse
import math
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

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

DURATION_BINS_MS = [
    (0, 100, "<100ms"),
    (100, 250, "100-250ms"),
    (250, 500, "250-500ms"),
    (500, 1000, "500-1000ms"),
    (1000, 2000, "1-2s"),
    (2000, 5000, "2-5s"),
    (5000, float("inf"), ">=5s"),
]

CUE_GAP_BINS_S = [
    (0.0, 0.001, "overlap"),
    (0.001, 1.0, "<=1s"),
    (1.0, 2.0, "<=2s"),
    (2.0, 5.0, "<=5s"),
    (5.0, float("inf"), ">5s"),
]


def distance_to_nearest(span, spans):
    """Seconds from `span` to the nearest span, 0 when they overlap."""
    nearest = None
    for other in spans:
        if span[1] <= other[0]:
            gap = other[0] - span[1]
        elif other[1] <= span[0]:
            gap = span[0] - other[1]
        else:
            return 0.0
        if nearest is None or gap < nearest:
            nearest = gap
    return nearest


def span_level_stats(frames_db, frame_ms, span):
    """Peak and mean frame level in dB for a span, or (None, None)."""
    if not frames_db or frame_ms <= 0:
        return None, None
    start_ms = int(round(span[0] * 1000))
    end_ms = int(round(span[1] * 1000))
    lo = min(len(frames_db), max(0, start_ms // frame_ms))
    hi = min(len(frames_db), max(lo, math.ceil(end_ms / frame_ms)))
    levels = frames_db[lo:hi]
    if not levels:
        return None, None
    return round(max(levels), 2), round(sum(levels) / len(levels), 2)


def _aggregate(rows, key_fn, bins):
    out = []
    for lo, hi, label in bins:
        group = []
        for row in rows:
            value = key_fn(row)
            if value is None:
                continue
            if lo <= value < hi:
                group.append(row)
        out.append(
            {
                "bin": label,
                "count": len(group),
                "vetoed_ms": round(sum(r["vetoed_ms"] for r in group), 1),
                "useful_ms": round(sum(r["useful_ms"] for r in group), 1),
                "bleed_ms": round(sum(r["bleed_ms"] for r in group), 1),
            }
        )
    return out


def _level_bins(threshold_db):
    edges = [threshold_db + 5 * i for i in range(5)]
    bins = [
        (edges[i], edges[i + 1], f"{edges[i]:g}..{edges[i + 1]:g} dB")
        for i in range(len(edges) - 1)
    ]
    bins.append((edges[-1], float("inf"), f">={edges[-1]:g} dB"))
    return bins


def analyze_loss(
    truth,
    cues,
    detector_non_voice,
    separation_spans,
    total_s,
    pad_s,
    short_utterance_ms=1000,
    frames_db=None,
    frame_ms=20,
    threshold_db=-40.0,
):
    truth_merged = merge(truth)
    raw_cues = merge(cues)
    padded_cues = merge(pad_spans(cues, pad_s))
    detector_nv = merge(detector_non_voice)
    separation = merge(separation_spans)
    detector_speech = subtract([(0.0, total_s)], detector_nv)
    candidate = subtract(detector_nv, padded_cues)
    loss = intersect(candidate, separation)
    useful_spans = intersect(loss, truth_merged)
    bleed_spans = subtract(loss, truth_merged)

    baseline = evaluate(
        truth_merged,
        cues,
        total_s,
        pad_s,
        short_utterance_ms,
        detector_non_voice=detector_nv,
    )
    with_separation = evaluate(
        truth_merged,
        cues,
        total_s,
        pad_s,
        short_utterance_ms,
        detector_non_voice=detector_nv,
        separation_speech=separation,
    )

    loss_regions = []
    for start, end in loss:
        duration_ms = (end - start) * 1000
        useful_ms = total(intersect([(start, end)], truth_merged)) * 1000
        raw_gap = distance_to_nearest((start, end), raw_cues)
        padded_gap = distance_to_nearest((start, end), padded_cues)
        peak_db, mean_db = span_level_stats(frames_db, frame_ms, (start, end))
        loss_regions.append(
            {
                "start_s": round(start, 3),
                "end_s": round(end, 3),
                "duration_ms": round(duration_ms, 1),
                "vetoed_ms": round(duration_ms, 1),
                "useful_ms": round(useful_ms, 1),
                "bleed_ms": round(max(0.0, duration_ms - useful_ms), 1),
                "nearest_raw_cue_gap_s": None
                if raw_gap is None
                else round(raw_gap, 3),
                "nearest_padded_cue_gap_s": None
                if padded_gap is None
                else round(padded_gap, 3),
                "peak_db": peak_db,
                "mean_db": mean_db,
            }
        )

    loss_spans = []
    for start, end in separation:
        duration_ms = (end - start) * 1000
        vetoed_ms = total(intersect([(start, end)], candidate)) * 1000
        if vetoed_ms <= 0:
            continue
        useful_ms = total(intersect([(start, end)], useful_spans)) * 1000
        truth_ms = total(intersect([(start, end)], truth_merged)) * 1000
        det_nv_ms = total(intersect([(start, end)], detector_nv)) * 1000
        det_speech_ms = total(intersect([(start, end)], detector_speech)) * 1000
        raw_cue_ms = total(intersect([(start, end)], raw_cues)) * 1000
        padded_cue_ms = total(intersect([(start, end)], padded_cues)) * 1000
        raw_gap = distance_to_nearest((start, end), raw_cues)
        peak_db, mean_db = span_level_stats(frames_db, frame_ms, (start, end))
        loss_spans.append(
            {
                "start_s": round(start, 3),
                "end_s": round(end, 3),
                "duration_ms": round(duration_ms, 1),
                "vetoed_ms": round(vetoed_ms, 1),
                "useful_ms": round(useful_ms, 1),
                "bleed_ms": round(max(0.0, vetoed_ms - useful_ms), 1),
                "truth_overlap_ms": round(truth_ms, 1),
                "detector_non_voice_ms": round(det_nv_ms, 1),
                "detector_speech_ms": round(det_speech_ms, 1),
                "raw_cue_overlap_ms": round(raw_cue_ms, 1),
                "padded_cue_overlap_ms": round(padded_cue_ms, 1),
                "nearest_raw_cue_gap_s": None
                if raw_gap is None
                else round(raw_gap, 3),
                "peak_db": peak_db,
                "mean_db": mean_db,
            }
        )

    vetoed_ms = total(loss) * 1000
    useful_ms = total(useful_spans) * 1000
    bleed_ms = total(bleed_spans) * 1000
    sep_total_ms = total(separation) * 1000
    sep_in_det_nv_ms = total(intersect(separation, detector_nv)) * 1000
    sep_in_candidate_ms = total(intersect(separation, candidate)) * 1000
    sep_in_cue_excluded_ms = max(0.0, sep_in_det_nv_ms - sep_in_candidate_ms)
    sep_in_det_speech_ms = total(intersect(separation, detector_speech)) * 1000
    candidate_ms = total(candidate) * 1000
    baseline_retained_ms = baseline["narratable_retained_ms"]
    with_sep_retained_ms = with_separation["narratable_retained_ms"]
    retention_loss_ms = max(0.0, baseline_retained_ms - with_sep_retained_ms)
    leak_reduction_ms = (
        baseline["narration_on_dialogue_ms"]
        - with_separation["narration_on_dialogue_ms"]
    )

    summary = {
        "truth_ms": round(total(truth_merged) * 1000, 1),
        "raw_cue_count": len(cues),
        "padded_cue_count": len(padded_cues),
        "detector_non_voice_ms": round(total(detector_nv) * 1000, 1),
        "candidate_narration_ms": round(candidate_ms, 1),
        "separation_span_count": len(separation),
        "separation_total_ms": round(sep_total_ms, 1),
        "separation_in_candidate_ms": round(sep_in_candidate_ms, 1),
        "separation_outside_candidate_ms": round(
            max(0.0, sep_total_ms - sep_in_candidate_ms), 1
        ),
        "separation_in_cue_excluded_ms": round(sep_in_cue_excluded_ms, 1),
        "separation_in_detector_speech_ms": round(sep_in_det_speech_ms, 1),
        "vetoed_ms": round(vetoed_ms, 1),
        "vetoed_ratio_of_candidate": round(vetoed_ms / candidate_ms, 4)
        if candidate_ms
        else 0.0,
        "useful_veto_ms": round(useful_ms, 1),
        "bleed_ms": round(bleed_ms, 1),
        "bleed_share_of_vetoed": round(bleed_ms / vetoed_ms, 4)
        if vetoed_ms
        else 0.0,
        "loss_region_count": len(loss),
        "loss_span_count": len(loss_spans),
        "baseline_retained_ms": baseline_retained_ms,
        "with_separation_retained_ms": with_sep_retained_ms,
        "retention_loss_ms": round(retention_loss_ms, 1),
        "retention_loss_share_of_baseline": round(
            retention_loss_ms / baseline_retained_ms, 4
        )
        if baseline_retained_ms
        else 0.0,
        "leak_reduction_ms": round(leak_reduction_ms, 1),
        "baseline_metrics": baseline,
        "with_separation_metrics": with_separation,
    }

    return {
        "summary": summary,
        "loss_by_span_duration": _aggregate(
            loss_spans, lambda row: row["duration_ms"], DURATION_BINS_MS
        ),
        "loss_by_cue_gap": _aggregate(
            loss_regions,
            lambda row: row["nearest_raw_cue_gap_s"],
            CUE_GAP_BINS_S,
        ),
        "loss_by_peak_db": _aggregate(
            loss_regions, lambda row: row["peak_db"], _level_bins(threshold_db)
        ),
        "loss_regions": loss_regions,
        "loss_spans": loss_spans,
    }


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--truth", required=True)
    parser.add_argument("--cues", required=True)
    parser.add_argument("--detector-timeline", required=True)
    parser.add_argument("--separation-track", required=True)
    parser.add_argument("--total-ms", type=int, required=True)
    parser.add_argument("--pad", type=float, default=0.8)
    parser.add_argument("--short-utterance-ms", type=int, default=1000)
    parser.add_argument("--output", required=True)
    args = parser.parse_args()

    track = load_json(Path(args.separation_track))
    analysis = analyze_loss(
        parse_srt(Path(args.truth)),
        parse_srt(Path(args.cues)),
        load_detector_non_voice(Path(args.detector_timeline)),
        load_separation_speech(Path(args.separation_track)),
        args.total_ms / 1000,
        args.pad,
        args.short_utterance_ms,
        frames_db=track.get("frames_db"),
        frame_ms=track.get("frame_ms", 20),
        threshold_db=track.get("threshold_db", -40.0),
    )
    payload = {
        "inputs": {
            "truth": args.truth,
            "cues": args.cues,
            "detector_timeline": args.detector_timeline,
            "separation_track": args.separation_track,
            "total_ms": args.total_ms,
        },
        "params": {
            "pad_s": args.pad,
            "short_utterance_ms": args.short_utterance_ms,
            "threshold_db": track.get("threshold_db"),
            "frame_ms": track.get("frame_ms"),
        },
        **analysis,
    }
    write_json(Path(args.output), payload)
    summary = analysis["summary"]
    print(
        f"vetoed={summary['vetoed_ms']}ms useful={summary['useful_veto_ms']}ms "
        f"bleed={summary['bleed_ms']}ms "
        f"retention_loss={summary['retention_loss_ms']}ms "
        f"spans={summary['loss_span_count']}"
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
