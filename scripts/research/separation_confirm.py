#!/usr/bin/env python3
"""Holdout confirmation for the opt-in Demucs separation veto policy.

Evaluates the fixed dev-selected policy and the recorded dev shortlist on a
holdout film, without re-selecting thresholds. The dev calibration
(`separation_calibrate.py`) chose `min_peak_db = -18`, `max_cue_gap_s = 10`,
`edge_trim_ms = 0` on Elephants Dream; this tool scores that policy, the medium
and high-retention operating points, and the earlier shortlist against the
no-veto and binary baselines on an untouched holdout.

Never tune thresholds here: the holdout only confirms or rejects the dev
selection.

Usage:
  separation_confirm.py --truth T.srt --cues C.srt --detector-timeline D.json \
      --separation-track V.json --total-ms N --pad 0.8 --output OUT.json
"""

import argparse
import datetime
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
sys.path.insert(0, str(Path(__file__).resolve().parent))

from evaluate_cue_path import (  # noqa: E402
    load_detector_non_voice,
    load_json,
    load_separation_speech,
    merge,
    parse_srt,
    write_json,
)
from separation_calibrate import operating_point_row, policy_id  # noqa: E402
from separation_policy import build_veto_spans, score_baseline, score_veto  # noqa: E402

# Fixed before looking at the holdout: the dev calibration selection, its
# medium/high-retention operating points, and the earlier policy shortlist.
CONFIRMATION_POLICIES = [
    (
        "calibrated_balanced",
        {"min_peak_db": -18.0, "max_cue_gap_s": 10.0, "edge_trim_ms": 0.0},
    ),
    (
        "calibrated_medium",
        {"min_peak_db": -18.0, "max_cue_gap_s": 4.0, "edge_trim_ms": 200.0},
    ),
    (
        "calibrated_high_retention",
        {"min_peak_db": -14.0, "max_cue_gap_s": 6.0, "edge_trim_ms": 200.0},
    ),
    (
        "shortlist_peak_-20db_cue_gap_10s",
        {"min_peak_db": -20.0, "max_cue_gap_s": 10.0, "edge_trim_ms": 0.0},
    ),
    ("shortlist_peak_-20db", {"min_peak_db": -20.0, "edge_trim_ms": 0.0}),
    ("shortlist_cue_gap_1s", {"max_cue_gap_s": 1.0, "edge_trim_ms": 0.0}),
]
MAX_LEAK_RATIO = 0.05
COMPARISON_KEYS = (
    "policy_id",
    "retention_gain_vs_binary_ms",
    "leak_delta_vs_binary_pp",
    "retention_loss_vs_no_veto_ms",
    "leak_reduction_vs_no_veto_ms",
    "meets_leak_floor",
    "beats_binary_retention",
    "dominates_binary",
)


def cue_meta_path(cues: Path):
    """Sidecar written by `transcribe_cues.py` next to derived cues, if any."""
    for candidate in (Path(f"{cues}.meta.json"), cues.with_suffix(".meta.json")):
        if candidate.exists():
            return candidate
    return None


def confirm(
    truth,
    cues,
    detector_non_voice,
    separation,
    frames_db,
    frame_ms,
    total_s,
    pad_s=0.8,
    short_utterance_ms=1000,
    max_leak_ratio=MAX_LEAK_RATIO,
):
    """Score the fixed candidate policies against the no-veto and binary baselines."""
    baseline = score_baseline(
        truth, cues, detector_non_voice, total_s, pad_s, short_utterance_ms
    )
    binary_spans = build_veto_spans(separation)
    binary = score_veto(
        truth,
        cues,
        detector_non_voice,
        binary_spans,
        total_s,
        pad_s,
        short_utterance_ms,
    )
    binary["id"] = "binary_legacy"
    binary["policy"] = {}
    raw_cues = merge(cues)
    candidates = []
    for policy_name, params in CONFIRMATION_POLICIES:
        spans = build_veto_spans(
            separation,
            frames_db=frames_db,
            frame_ms=frame_ms,
            raw_cues=raw_cues,
            total_s=total_s,
            **params,
        )
        row = score_veto(
            truth,
            cues,
            detector_non_voice,
            spans,
            total_s,
            pad_s,
            short_utterance_ms,
        )
        row["id"] = policy_name
        row["policy"] = dict(params)
        row["policy_id"] = policy_id(params)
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
            baseline["narration_on_dialogue_ms"]
            - row["narration_on_dialogue_ms"],
            1,
        )
        row["meets_leak_floor"] = row["dialogue_leak_ratio"] <= max_leak_ratio
        row["beats_binary_retention"] = (
            row["narratable_retained_ms"] > binary["narratable_retained_ms"]
        )
        row["dominates_binary"] = (
            row["dialogue_leak_ratio"] <= binary["dialogue_leak_ratio"] + 1e-9
            and row["narratable_retained_ms"]
            >= binary["narratable_retained_ms"] - 1e-6
        )
        candidates.append(row)

    balanced = next(row for row in candidates if row["id"] == "calibrated_balanced")
    confirmed = operating_point_row("calibrated_balanced", balanced)
    for key in COMPARISON_KEYS:
        confirmed[key] = balanced[key]
    return {
        "baseline_no_veto": operating_point_row("no_veto", baseline),
        "baseline_binary": operating_point_row("binary_legacy", binary),
        "confirmed": confirmed,
        "candidates": candidates,
        "selection_rule": {
            "source": "plans/research/separation-calibration-dev.md",
            "max_leak_ratio": max_leak_ratio,
            "holdout_reselection": False,
        },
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
    parser.add_argument("--film", default=None)
    parser.add_argument("--note", default=None)
    parser.add_argument("--output", required=True)
    args = parser.parse_args()

    track = load_json(Path(args.separation_track))
    frames_db = track.get("frames_db")
    frame_ms = track.get("frame_ms", 20)
    truth = parse_srt(Path(args.truth))
    cues = parse_srt(Path(args.cues))
    detector_nv = load_detector_non_voice(Path(args.detector_timeline))
    separation = load_separation_speech(Path(args.separation_track))

    result = confirm(
        truth,
        cues,
        detector_nv,
        separation,
        frames_db,
        frame_ms,
        args.total_ms / 1000,
        pad_s=args.pad,
        short_utterance_ms=args.short_utterance_ms,
    )
    meta_file = cue_meta_path(Path(args.cues))
    payload = {
        "film": args.film or Path(args.truth).stem,
        "date": datetime.date.today().isoformat(),
        "issue": 531,
        "role": "holdout_confirmation",
        "inputs": {
            "truth": args.truth,
            "cues": args.cues,
            "cue_count": len(cues),
            "cue_meta": load_json(meta_file) if meta_file else None,
            "detector_timeline": args.detector_timeline,
            "separation_track": args.separation_track,
            "total_ms": args.total_ms,
        },
        "params": {
            "pad_s": args.pad,
            "short_utterance_ms": args.short_utterance_ms,
            "frame_ms": frame_ms,
            "threshold_db": track.get("threshold_db"),
        },
        "defaults": {
            "separation_veto_opt_in": True,
            "pipeline_defaults_changed": False,
            "track_flag": "--separation-track",
            "policy_flag": "--separation-policy calibrated",
        },
        **result,
    }
    if args.note:
        payload["note"] = args.note
    write_json(Path(args.output), payload)

    confirmed = payload["confirmed"]
    print(
        f"no-veto leak={payload['baseline_no_veto']['dialogue_leak_ratio']*100:5.2f}% "
        f"retained={payload['baseline_no_veto']['narratable_retained_ms']:7.0f}ms"
    )
    print(
        f"binary  leak={payload['baseline_binary']['dialogue_leak_ratio']*100:5.2f}% "
        f"retained={payload['baseline_binary']['narratable_retained_ms']:7.0f}ms"
    )
    print(
        f"confirmed {confirmed['id']} "
        f"leak={confirmed['dialogue_leak_ratio']*100:5.2f}% "
        f"retained={confirmed['narratable_retained_ms']:7.0f}ms "
        f"gain_vs_binary={confirmed['retention_gain_vs_binary_ms']:.0f}ms "
        f"loss_vs_no_veto={confirmed['retention_loss_vs_no_veto_ms']:.0f}ms"
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
