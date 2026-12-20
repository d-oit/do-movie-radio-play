#!/usr/bin/env python3
"""Deterministic tests for the separation-loss analysis helpers (no model/media)."""

import os
import sys

sys.path.insert(
    0, os.path.join(os.path.dirname(os.path.abspath(__file__)), "research")
)

from separation_loss import (  # noqa: E402
    analyze_loss,
    distance_to_nearest,
    span_level_stats,
)

FAILURES: list[str] = []


def check(label: str, got, want) -> None:
    if got != want:
        FAILURES.append(f"{label}: got {got!r}, want {want!r}")


def main() -> int:
    check("overlapping span has zero gap", distance_to_nearest((2, 3), [(1, 2.5)]), 0.0)
    check("gap after nearest span", distance_to_nearest((5, 6), [(1, 4)]), 1.0)
    check("gap before nearest span", distance_to_nearest((0, 1), [(3, 4)]), 2.0)
    check("no spans has no gap", distance_to_nearest((0, 1), []), None)
    check(
        "nearest span wins",
        distance_to_nearest((5, 6), [(0, 4), (7, 9)]),
        1.0,
    )

    frames = [-60.0, -40.0, -30.0, -50.0, -20.0]
    check(
        "span levels use containing frames",
        span_level_stats(frames, 20, (0.02, 0.06)),
        (-30.0, -35.0),
    )
    check("empty frames have no levels", span_level_stats([], 20, (0, 1)), (None, None))
    check(
        "zero frame width has no levels",
        span_level_stats(frames, 0, (0, 1)),
        (None, None),
    )

    truth = [(2.0, 4.0), (8.5, 9.0)]
    cues = [(2.0, 4.0)]
    detector_non_voice = [(0.0, 10.0)]
    separation = [(0.0, 1.0), (2.0, 3.0), (5.0, 7.0), (8.0, 9.0)]
    result = analyze_loss(
        truth,
        cues,
        detector_non_voice,
        separation,
        total_s=20.0,
        pad_s=0.5,
        frames_db=[-30.0] * 1000,
        frame_ms=10,
        threshold_db=-40.0,
    )
    summary = result["summary"]
    check("candidate narration", summary["candidate_narration_ms"], 7000.0)
    check("separation total", summary["separation_total_ms"], 5000.0)
    check("separation in candidate", summary["separation_in_candidate_ms"], 4000.0)
    check("separation in cue-excluded", summary["separation_in_cue_excluded_ms"], 1000.0)
    check("separation in detector speech", summary["separation_in_detector_speech_ms"], 0.0)
    check("vetoed total", summary["vetoed_ms"], 4000.0)
    check("useful veto", summary["useful_veto_ms"], 500.0)
    check("bleed total", summary["bleed_ms"], 3500.0)
    check("bleed share", summary["bleed_share_of_vetoed"], 0.875)
    check("loss regions", summary["loss_region_count"], 3)
    check("loss spans", summary["loss_span_count"], 3)
    check("baseline retained", summary["baseline_retained_ms"], 6500.0)
    check("with separation retained", summary["with_separation_retained_ms"], 3000.0)
    check("retention loss", summary["retention_loss_ms"], 3500.0)
    check("leak reduction", summary["leak_reduction_ms"], 500.0)
    check(
        "baseline metrics mode",
        summary["baseline_metrics"]["scoring_mode"],
        "detector_plus_cues",
    )
    check(
        "separation metrics mode",
        summary["with_separation_metrics"]["scoring_mode"],
        "detector_cues_separation",
    )

    spans = {round(row["start_s"], 1): row for row in result["loss_spans"]}
    check("inside-cue span omitted", 2.0 in spans, False)
    check("bleed span", spans[0.0]["bleed_ms"], 1000.0)
    check("partial useful span", spans[8.0]["useful_ms"], 500.0)
    check("partial bleed span", spans[8.0]["bleed_ms"], 500.0)
    check("partial span truth overlap", spans[8.0]["truth_overlap_ms"], 500.0)
    check("partial span cue overlap", spans[8.0]["raw_cue_overlap_ms"], 0.0)
    check("partial span peak", spans[8.0]["peak_db"], -30.0)

    duration = {row["bin"]: row for row in result["loss_by_span_duration"]}
    check("duration bin 1-2s count", duration["1-2s"]["count"], 2)
    check("duration bin 1-2s bleed", duration["1-2s"]["bleed_ms"], 1500.0)
    check("duration bin 2-5s count", duration["2-5s"]["count"], 1)
    check("duration bin 2-5s bleed", duration["2-5s"]["bleed_ms"], 2000.0)

    gaps = {row["bin"]: row for row in result["loss_by_cue_gap"]}
    check("cue gap <=2s count", gaps["<=2s"]["count"], 2)
    check("cue gap <=2s bleed", gaps["<=2s"]["bleed_ms"], 3000.0)
    check("cue gap <=5s count", gaps["<=5s"]["count"], 1)
    check("cue gap <=5s bleed", gaps["<=5s"]["bleed_ms"], 500.0)

    levels = {row["bin"]: row for row in result["loss_by_peak_db"]}
    check("peak level bin count", levels["-30..-25 dB"]["count"], 3)
    check("peak level bin bleed", levels["-30..-25 dB"]["bleed_ms"], 3500.0)

    if FAILURES:
        print("separation loss tests failed:", file=sys.stderr)
        for failure in FAILURES:
            print(f"  - {failure}", file=sys.stderr)
        return 1
    print("separation loss tests passed")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
