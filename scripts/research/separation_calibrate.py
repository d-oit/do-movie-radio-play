#!/usr/bin/env python3
"""Dev-only calibration for the opt-in Demucs separation veto.

Fits a non-binary veto policy on one dev film: a peak-level threshold, a
maximum distance from the nearest raw cue, and an optional edge trim
(hysteresis). The selection rule is explicit:

  1. leak <= max_leak_ratio (default 5%),
  2. retention >= the binary veto's retained narration,
  3. useful dialogue veto >= min_useful_share of the binary veto's useful
     dialogue veto,
  4. among the rest, maximize retained narration and pick the median parameter
     vector of the tied plateau.

It also reports medium/high-retention operating points and a temporal-fold
stability check. Holdout films must not be passed here; the pipeline
`--separation-track` flag and defaults remain unchanged and opt-in.

Usage:
  separation_calibrate.py --truth T.srt --cues C.srt --detector-timeline D.json \
      --separation-track V.json --total-ms N --pad 0.8 --output OUT.json
"""

import argparse
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
sys.path.insert(0, str(Path(__file__).resolve().parent))

from evaluate_cue_path import (  # noqa: E402
    evaluate,
    intersect,
    load_detector_non_voice,
    load_json,
    load_separation_speech,
    merge,
    parse_srt,
    write_json,
)
from separation_policy import (  # noqa: E402
    build_veto_spans,
    score_baseline,
    score_veto,
)

DEFAULT_PEAKS = [-30 + 2 * i for i in range(10)]  # -30 .. -12 dB
DEFAULT_GAPS = [1, 2, 3, 4, 5, 6, 8, 10, 12, 15, 20]
DEFAULT_TRIMS = [0, 100, 200]
DEFAULT_FOLDS = 5


def policy_id(params):
    parts = []
    if params.get("min_peak_db") is not None:
        parts.append(f"peak_{params['min_peak_db']:g}db")
    if params.get("max_cue_gap_s") is not None:
        parts.append(f"gap_{params['max_cue_gap_s']:g}s")
    if params.get("edge_trim_ms"):
        parts.append(f"trim_{params['edge_trim_ms']:g}ms")
    return "_".join(parts) or "binary"


def calibration_grid(
    peaks=None, gaps=None, trims=None
):
    """Return fine-grid policy parameter dictionaries with stable IDs."""
    peaks = DEFAULT_PEAKS if peaks is None else peaks
    gaps = DEFAULT_GAPS if gaps is None else gaps
    trims = DEFAULT_TRIMS if trims is None else trims
    grid = []
    for peak in peaks:
        for gap in gaps:
            for trim in trims:
                params = {
                    "min_peak_db": float(peak),
                    "max_cue_gap_s": float(gap),
                    "edge_trim_ms": float(trim),
                }
                grid.append({"id": policy_id(params), "policy": params})
    return grid


def evaluate_policy(
    truth,
    cues,
    detector_nv,
    separation,
    frames_db,
    frame_ms,
    total_s,
    pad_s,
    short_ms,
    params,
    policy_tag="",
):
    spans = build_veto_spans(
        separation,
        frames_db=frames_db,
        frame_ms=frame_ms,
        raw_cues=merge(cues),
        total_s=total_s,
        **params,
    )
    row = score_veto(truth, cues, detector_nv, spans, total_s, pad_s, short_ms)
    row["id"] = policy_tag or policy_id(params)
    row["policy"] = dict(params)
    return row


def eligible_for_selection(row, binary, max_leak_ratio, min_useful_share):
    if row["dialogue_leak_ratio"] > max_leak_ratio:
        return False
    if row["narratable_retained_ms"] < binary["narratable_retained_ms"]:
        return False
    return row["useful_veto_ms"] >= min_useful_share * binary["useful_veto_ms"]


def _param_key(row):
    policy = row["policy"]
    return (
        policy.get("min_peak_db") if policy.get("min_peak_db") is not None else 0.0,
        policy.get("max_cue_gap_s")
        if policy.get("max_cue_gap_s") is not None
        else float("inf"),
        policy.get("edge_trim_ms", 0.0),
    )


def select_operating_point(
    rows, binary, max_leak_ratio=0.05, min_useful_share=0.9
):
    """Pick the highest-retention eligible row whose parameter is median."""
    eligible = [
        row
        for row in rows
        if eligible_for_selection(row, binary, max_leak_ratio, min_useful_share)
    ]
    if not eligible:
        return None
    best_retained = max(row["narratable_retained_ms"] for row in eligible)
    tied = [
        row for row in eligible if row["narratable_retained_ms"] == best_retained
    ]
    best_useful = max(row["useful_veto_ms"] for row in tied)
    tied = [row for row in tied if row["useful_veto_ms"] == best_useful]
    best_bleed = min(row["bleed_ms"] for row in tied)
    tied = [row for row in tied if row["bleed_ms"] == best_bleed]
    ordered = sorted(tied, key=_param_key)
    return ordered[len(ordered) // 2]


def plateau_summary(rows, selected):
    """Describe all grid rows with exactly the selected row's metric tuple."""
    fields = (
        "useful_veto_ms",
        "bleed_ms",
        "separation_vetoed_ms",
        "narratable_retained_ms",
        "dialogue_leak_ratio",
    )
    target = tuple(selected.get(field) for field in fields)
    matched = [
        row for row in rows if tuple(row.get(field) for field in fields) == target
    ]
    if not matched:
        return {"count": 1, "members": [selected["id"]]}
    peaks = [
        row["policy"].get("min_peak_db")
        for row in matched
        if row["policy"].get("min_peak_db") is not None
    ]
    gaps = [
        row["policy"].get("max_cue_gap_s")
        for row in matched
        if row["policy"].get("max_cue_gap_s") is not None
    ]
    trims = [
        row["policy"].get("edge_trim_ms", 0.0)
        for row in matched
    ]
    return {
        "count": len(matched),
        "peak_db_range": [min(peaks), max(peaks)] if peaks else [],
        "cue_gap_s_range": [min(gaps), max(gaps)] if gaps else [],
        "edge_trim_ms_range": [min(trims), max(trims)] if trims else [],
        "members": [row["id"] for row in matched],
    }


def fold_bounds(total_s, folds=DEFAULT_FOLDS):
    """Equal contiguous time-fold boundaries in seconds."""
    if folds <= 0:
        raise ValueError("folds must be positive")
    if total_s <= 0:
        return []
    width = total_s / folds
    bounds = []
    for index in range(folds):
        start = index * width
        end = total_s if index == folds - 1 else (index + 1) * width
        if end > start:
            bounds.append((start, end))
    return bounds


def clip_spans(spans, low, high):
    return intersect(merge(spans), [(low, high)])


def fold_stability(
    truth,
    cues,
    detector_nv,
    separation,
    frames_db,
    frame_ms,
    total_s,
    pad_s,
    short_ms,
    selected,
    folds=DEFAULT_FOLDS,
):
    """Compare binary and selected policy independently on each time fold."""
    truth_m, cues_m = merge(truth), merge(cues)
    det_m, sep_m = merge(detector_nv), merge(separation)
    binary_spans = build_veto_spans(sep_m)
    selected_spans = build_veto_spans(
        sep_m,
        frames_db=frames_db,
        frame_ms=frame_ms,
        raw_cues=cues_m,
        total_s=total_s,
        **selected["policy"],
    )
    out = []
    for index, (start, end) in enumerate(fold_bounds(total_s, folds)):
        total_fold = end - start
        truth_fold = clip_spans(truth_m, start, end)
        cues_fold = clip_spans(cues_m, start, end)
        det_fold = clip_spans(det_m, start, end)
        binary_fold = clip_spans(binary_spans, start, end)
        selected_fold = clip_spans(selected_spans, start, end)
        binary_metrics = score_veto(
            truth_fold,
            cues_fold,
            det_fold,
            binary_fold,
            total_fold,
            pad_s,
            short_ms,
        )
        selected_metrics = score_veto(
            truth_fold,
            cues_fold,
            det_fold,
            selected_fold,
            total_fold,
            pad_s,
            short_ms,
        )
        out.append(
            {
                "fold": index,
                "start_s": round(start, 3),
                "end_s": round(end, 3),
                "binary": {
                    key: binary_metrics[key]
                    for key in (
                        "dialogue_leak_ratio",
                        "narratable_retained_ms",
                        "useful_veto_ms",
                        "bleed_ms",
                    )
                },
                "selected": {
                    key: selected_metrics[key]
                    for key in (
                        "dialogue_leak_ratio",
                        "narratable_retained_ms",
                        "useful_veto_ms",
                        "bleed_ms",
                    )
                },
                "dominates_binary": (
                    selected_metrics["dialogue_leak_ratio"]
                    <= binary_metrics["dialogue_leak_ratio"] + 1e-9
                    and selected_metrics["narratable_retained_ms"]
                    >= binary_metrics["narratable_retained_ms"] - 1e-6
                ),
            }
        )
    return out


def operating_point_row(name, row):
    keys = (
        "scoring_mode",
        "dialogue_leak_ratio",
        "narration_on_dialogue_ms",
        "narratable_retained_ms",
        "narratable_retained_ratio",
        "narration_window_ms",
        "separation_vetoed_ms",
        "useful_veto_ms",
        "bleed_ms",
        "bleed_share_of_vetoed",
        "veto_efficiency",
        "veto_span_count",
    )
    out = {"id": name}
    if "policy" in row:
        out["policy"] = row["policy"]
    for key in keys:
        if key in row:
            out[key] = row[key]
    return out


def calibrate(
    truth,
    cues,
    detector_nv,
    separation,
    frames_db,
    frame_ms,
    total_s,
    pad_s=0.8,
    short_ms=1000,
    max_leak_ratio=0.05,
    min_useful_share=0.9,
    folds=DEFAULT_FOLDS,
):
    baseline = score_baseline(
        truth, cues, detector_nv, total_s, pad_s, short_ms
    )
    binary_spans = build_veto_spans(separation)
    binary = score_veto(
        truth, cues, detector_nv, binary_spans, total_s, pad_s, short_ms
    )
    binary["id"] = "binary_legacy"
    binary["policy"] = {}

    rows = []
    for candidate in calibration_grid():
        rows.append(
            evaluate_policy(
                truth,
                cues,
                detector_nv,
                separation,
                frames_db,
                frame_ms,
                total_s,
                pad_s,
                short_ms,
                candidate["policy"],
                candidate["id"],
            )
        )

    selected = select_operating_point(
        rows, binary, max_leak_ratio, min_useful_share
    )
    operating_points = [
        operating_point_row("no_veto", baseline),
        operating_point_row("binary_legacy", binary),
    ]
    names = {
        "calibrated_balanced": min_useful_share,
        "calibrated_medium": 0.5,
        "calibrated_high_retention": 0.25,
    }
    for name, share in names.items():
        point = select_operating_point(rows, binary, max_leak_ratio, share)
        if point is not None:
            operating_points.append(
                operating_point_row(name, point)
            )
    for point in operating_points:
        if "narratable_retained_ms" in point and "separation_vetoed_ms" in point:
            point["retention_gain_vs_binary_ms"] = round(
                point["narratable_retained_ms"]
                - binary["narratable_retained_ms"],
                1,
            )
            point["leak_delta_vs_binary_pp"] = round(
                (point["dialogue_leak_ratio"] - binary["dialogue_leak_ratio"]) * 100,
                2,
            )
    if selected is None:
        selected_payload = None
        plateau = None
        stability = []
    else:
        selected_payload = operating_point_row("calibrated_balanced", selected)
        plateau = plateau_summary(rows, selected)
        stability = fold_stability(
            truth,
            cues,
            detector_nv,
            separation,
            frames_db,
            frame_ms,
            total_s,
            pad_s,
            short_ms,
            selected,
            folds,
        )

    for row in rows:
        row["retention_gain_vs_binary_ms"] = round(
            row["narratable_retained_ms"] - binary["narratable_retained_ms"], 1
        )
        row["leak_delta_vs_binary_pp"] = round(
            (row["dialogue_leak_ratio"] - binary["dialogue_leak_ratio"]) * 100, 2
        )
        row["eligible_balanced"] = eligible_for_selection(
            row, binary, max_leak_ratio, min_useful_share
        )
    if selected is not None:
        selected_payload["retention_gain_vs_binary_ms"] = round(
            selected["narratable_retained_ms"] - binary["narratable_retained_ms"], 1
        )
        selected_payload["leak_delta_vs_binary_pp"] = round(
            (selected["dialogue_leak_ratio"] - binary["dialogue_leak_ratio"]) * 100, 2
        )
        selected_payload["eligibility"] = {
            "max_leak_ratio": max_leak_ratio,
            "min_useful_share": min_useful_share,
            "meets_leak_floor": selected["dialogue_leak_ratio"] <= max_leak_ratio,
            "retention_at_least_binary": selected["narratable_retained_ms"]
            >= binary["narratable_retained_ms"],
            "useful_veto_at_least_share": selected["useful_veto_ms"]
            >= min_useful_share * binary["useful_veto_ms"],
        }

    return {
        "baseline_no_veto": operating_point_row("no_veto", baseline),
        "baseline_binary": operating_point_row("binary_legacy", binary),
        "selection_rule": {
            "max_leak_ratio": max_leak_ratio,
            "min_useful_share": min_useful_share,
            "retention_floor": "binary veto retained narration",
            "objective": "maximize retained narration; median parameter of tied plateau",
        },
        "selected": selected_payload,
        "plateau": plateau,
        "operating_points": operating_points,
        "temporal_folds": stability,
        "temporal_fold_dominates_binary_count": sum(
            1 for fold in stability if fold["dominates_binary"]
        ),
        "grid": rows,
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
    parser.add_argument("--max-leak-ratio", type=float, default=0.05)
    parser.add_argument("--min-useful-share", type=float, default=0.9)
    parser.add_argument("--folds", type=int, default=DEFAULT_FOLDS)
    parser.add_argument("--output", required=True)
    args = parser.parse_args()

    track = load_json(Path(args.separation_track))
    frames_db = track.get("frames_db")
    frame_ms = track.get("frame_ms", 20)
    truth = parse_srt(Path(args.truth))
    cues = parse_srt(Path(args.cues))
    detector_nv = load_detector_non_voice(Path(args.detector_timeline))
    separation = load_separation_speech(Path(args.separation_track))

    payload = calibrate(
        truth,
        cues,
        detector_nv,
        separation,
        frames_db,
        frame_ms,
        args.total_ms / 1000,
        pad_s=args.pad,
        short_ms=args.short_utterance_ms,
        max_leak_ratio=args.max_leak_ratio,
        min_useful_share=args.min_useful_share,
        folds=args.folds,
    )
    payload["inputs"] = {
        "truth": args.truth,
        "cues": args.cues,
        "detector_timeline": args.detector_timeline,
        "separation_track": args.separation_track,
        "total_ms": args.total_ms,
    }
    payload["params"] = {
        "pad_s": args.pad,
        "short_utterance_ms": args.short_utterance_ms,
        "frame_ms": frame_ms,
        "threshold_db": track.get("threshold_db"),
        "max_leak_ratio": args.max_leak_ratio,
        "min_useful_share": args.min_useful_share,
        "folds": args.folds,
    }
    payload["defaults"] = {
        "separation_veto_opt_in": True,
        "pipeline_defaults_changed": False,
        "flag": "--separation-track",
    }
    write_json(Path(args.output), payload)

    selected = payload["selected"]
    if selected is None:
        print("no eligible policy satisfied the calibration constraints")
    else:
        print(
            f"selected {selected['id']} policy={selected['policy']} "
            f"leak={selected['dialogue_leak_ratio']*100:.2f}% "
            f"retained={selected['narratable_retained_ms']:.0f}ms "
            f"vetoed={selected['separation_vetoed_ms']:.0f}ms "
            f"useful={selected['useful_veto_ms']:.0f}ms "
            f"bleed={selected['bleed_ms']:.0f}ms"
        )
        print(
            f"plateau count={payload['plateau']['count']} "
            f"gap_range={payload['plateau']['cue_gap_s_range']}"
        )
        print(
            f"temporal folds dominating binary: "
            f"{payload['temporal_fold_dominates_binary_count']}/"
            f"{len(payload['temporal_folds'])}"
        )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
