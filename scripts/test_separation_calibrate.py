#!/usr/bin/env python3
"""Deterministic tests for dev separation-calibration helpers."""

import os
import sys

sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), "research"))

from separation_calibrate import (  # noqa: E402
    calibration_grid,
    calibrate,
    clip_spans,
    eligible_for_selection,
    fold_bounds,
    plateau_summary,
    policy_id,
    select_operating_point,
)

FAILURES: list[str] = []


def check(label: str, got, want) -> None:
    if got != want:
        FAILURES.append(f"{label}: got {got!r}, want {want!r}")


def main() -> int:
    grid = calibration_grid()
    check("grid count", len(grid), 330)
    check("grid ids unique", len({row["id"] for row in grid}), 330)
    check("grid has selected candidate", "peak_-18db_gap_6s" in {row["id"] for row in grid}, True)
    check("policy id trims decimal", policy_id({"min_peak_db": -18.0, "max_cue_gap_s": 10.0, "edge_trim_ms": 100.0}), "peak_-18db_gap_10s_trim_100ms")
    check("policy id binary", policy_id({}), "binary")

    binary = {
        "useful_veto_ms": 1000.0,
        "narratable_retained_ms": 500.0,
        "dialogue_leak_ratio": 0.04,
        "bleed_ms": 500.0,
    }
    rows = [
        {
            "id": "a",
            "policy": {"min_peak_db": -18.0, "max_cue_gap_s": 6.0, "edge_trim_ms": 0.0},
            "useful_veto_ms": 900.0,
            "bleed_ms": 100.0,
            "separation_vetoed_ms": 1000.0,
            "narratable_retained_ms": 800.0,
            "dialogue_leak_ratio": 0.02,
        },
        {
            "id": "c",
            "policy": {"min_peak_db": -18.0, "max_cue_gap_s": 10.0, "edge_trim_ms": 0.0},
            "useful_veto_ms": 900.0,
            "bleed_ms": 100.0,
            "separation_vetoed_ms": 1000.0,
            "narratable_retained_ms": 800.0,
            "dialogue_leak_ratio": 0.02,
        },
        {
            "id": "e",
            "policy": {"min_peak_db": -18.0, "max_cue_gap_s": 14.0, "edge_trim_ms": 0.0},
            "useful_veto_ms": 900.0,
            "bleed_ms": 100.0,
            "separation_vetoed_ms": 1000.0,
            "narratable_retained_ms": 800.0,
            "dialogue_leak_ratio": 0.02,
        },
        {
            "id": "low_useful",
            "policy": {"min_peak_db": -18.0, "max_cue_gap_s": 20.0, "edge_trim_ms": 0.0},
            "useful_veto_ms": 800.0,
            "bleed_ms": 100.0,
            "separation_vetoed_ms": 900.0,
            "narratable_retained_ms": 1000.0,
            "dialogue_leak_ratio": 0.02,
        },
        {
            "id": "low_retention",
            "policy": {"min_peak_db": -18.0, "max_cue_gap_s": 1.0, "edge_trim_ms": 0.0},
            "useful_veto_ms": 950.0,
            "bleed_ms": 100.0,
            "separation_vetoed_ms": 1000.0,
            "narratable_retained_ms": 400.0,
            "dialogue_leak_ratio": 0.02,
        },
        {
            "id": "high_leak",
            "policy": {"min_peak_db": -18.0, "max_cue_gap_s": 2.0, "edge_trim_ms": 0.0},
            "useful_veto_ms": 950.0,
            "bleed_ms": 100.0,
            "separation_vetoed_ms": 1000.0,
            "narratable_retained_ms": 700.0,
            "dialogue_leak_ratio": 0.06,
        },
    ]
    check("eligibility rejects low useful", eligible_for_selection(rows[3], binary, 0.05, 0.9), False)
    check("eligibility rejects low retention", eligible_for_selection(rows[4], binary, 0.05, 0.9), False)
    check("eligibility rejects high leak", eligible_for_selection(rows[5], binary, 0.05, 0.9), False)
    check("eligibility accepts balanced", eligible_for_selection(rows[0], binary, 0.05, 0.9), True)
    selected = select_operating_point(rows, binary, 0.05, 0.9)
    check("selects median tied plateau member", selected["id"], "c")
    plateau = plateau_summary(rows, selected)
    check("plateau count", plateau["count"], 3)
    check("plateau gap range", plateau["cue_gap_s_range"], [6.0, 14.0])
    check("plateau peak range", plateau["peak_db_range"], [-18.0, -18.0])
    check("no eligible returns None", select_operating_point(rows[:1], binary, 0.05, 0.99) is None, True)

    check("fold bounds", fold_bounds(10.0, 5), [(0.0, 2.0), (2.0, 4.0), (4.0, 6.0), (6.0, 8.0), (8.0, 10.0)])
    check("fold bounds one", fold_bounds(3.0, 1), [(0.0, 3.0)])
    check("clip spans", clip_spans([(0.5, 2.0), (4.0, 6.0)], 1.0, 5.0), [(1.0, 2.0), (4.0, 5.0)])

    truth = [(2.0, 3.0), (6.0, 7.0)]
    cues = [(2.0, 3.0)]
    det = [(0.0, 10.0)]
    sep = [(0.0, 1.0), (6.0, 8.0)]
    frames = [-20.0] * 500
    payload = calibrate(
        truth,
        cues,
        det,
        sep,
        frames,
        20,
        10.0,
        pad_s=0.5,
        short_ms=1000,
        max_leak_ratio=0.05,
        min_useful_share=0.9,
        folds=2,
    )
    check("calibrated selection exists", payload["selected"] is not None, True)
    check("calibrated operating points >=3", len(payload["operating_points"]) >= 3, True)
    check("calibrated baseline mode", payload["baseline_no_veto"]["scoring_mode"], "detector_plus_cues")
    check("calibrated binary mode", payload["baseline_binary"]["scoring_mode"], "detector_cues_separation")
    check("grid rows carry eligibility", "eligible_balanced" in payload["grid"][0], True)
    check("fold check count", len(payload["temporal_folds"]), 2)
    check("defaults preserved", payload.get("defaults") is None or payload["defaults"]["pipeline_defaults_changed"] is False, True)

    if FAILURES:
        print("separation calibration tests failed:", file=sys.stderr)
        for failure in FAILURES:
            print(f"  - {failure}", file=sys.stderr)
        return 1
    print("separation calibration tests passed")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
