#!/usr/bin/env python3
"""Deterministic tests for separation holdout-confirmation helpers."""

import os
import sys

sys.path.insert(
    0, os.path.join(os.path.dirname(os.path.abspath(__file__)), "research")
)

from separation_confirm import CONFIRMATION_POLICIES, confirm  # noqa: E402
from separation_policy import build_veto_spans, score_veto  # noqa: E402
from evaluate_cue_path import merge  # noqa: E402

FAILURES: list[str] = []


def check(label: str, got, want) -> None:
    if got != want:
        FAILURES.append(f"{label}: got {got!r}, want {want!r}")


def main() -> int:
    policies = dict(CONFIRMATION_POLICIES)
    check("confirmation candidate count", len(CONFIRMATION_POLICIES), 6)
    check("confirmation ids unique", len(policies), 6)
    check(
        "balanced policy is the dev selection",
        policies["calibrated_balanced"],
        {"min_peak_db": -18.0, "max_cue_gap_s": 10.0, "edge_trim_ms": 0.0},
    )
    check(
        "medium policy is fixed",
        policies["calibrated_medium"],
        {"min_peak_db": -18.0, "max_cue_gap_s": 4.0, "edge_trim_ms": 200.0},
    )
    check(
        "high-retention policy is fixed",
        policies["calibrated_high_retention"],
        {"min_peak_db": -14.0, "max_cue_gap_s": 6.0, "edge_trim_ms": 200.0},
    )

    truth = [(5.5, 6.0)]
    cues = [(4.0, 4.5)]
    detector = [(0.0, 12.0)]
    separation = [(0.0, 1.0), (5.0, 7.0), (10.0, 11.0)]
    frames = [-40.0] * 600
    frames[250:350] = [-10.0] * 100
    frames[500:550] = [-10.0] * 50
    result = confirm(
        truth,
        cues,
        detector,
        separation,
        frames,
        20,
        12.0,
        pad_s=0.8,
        short_utterance_ms=1000,
    )

    check("baseline no-veto mode", result["baseline_no_veto"]["scoring_mode"], "detector_plus_cues")
    check("baseline binary mode", result["baseline_binary"]["scoring_mode"], "detector_cues_separation")
    check(
        "confirmed policy is balanced",
        result["confirmed"]["policy"],
        policies["calibrated_balanced"],
    )
    check(
        "confirmed policy metadata comes from dev artifact",
        result["selection_rule"]["source"],
        "plans/research/separation-calibration-dev.md",
    )
    check("holdout never reselects", result["selection_rule"]["holdout_reselection"], False)
    check("candidate ids order", [row["id"] for row in result["candidates"]], [name for name, _ in CONFIRMATION_POLICIES])
    check("confirmed beats binary retention", result["confirmed"]["retention_gain_vs_binary_ms"] > 0, True)
    check("confirmed meets leak floor", result["confirmed"]["meets_leak_floor"], True)
    check("confirmed dominates binary", result["confirmed"]["dominates_binary"], True)
    check(
        "confirmed does not exceed no-veto retention",
        result["confirmed"]["narratable_retained_ms"]
        <= result["baseline_no_veto"]["narratable_retained_ms"],
        True,
    )

    raw_cues = merge(cues)
    for row in result["candidates"]:
        spans = build_veto_spans(
            separation,
            frames_db=frames,
            frame_ms=20,
            raw_cues=raw_cues,
            total_s=12.0,
            **row["policy"],
        )
        direct = score_veto(truth, cues, detector, spans, 12.0, 0.8, 1000)
        check(f"{row['id']} leak matches direct score", row["dialogue_leak_ratio"], direct["dialogue_leak_ratio"])
        check(f"{row['id']} retained matches direct score", row["narratable_retained_ms"], direct["narratable_retained_ms"])
        check(f"{row['id']} vetoed matches direct score", row["separation_vetoed_ms"], direct["separation_vetoed_ms"])

    if FAILURES:
        print("separation confirmation tests failed:", file=sys.stderr)
        for failure in FAILURES:
            print(f"  - {failure}", file=sys.stderr)
        return 1
    print("separation confirmation tests passed")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
