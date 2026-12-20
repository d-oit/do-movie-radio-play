#!/usr/bin/env python3
"""Deterministic tests for separation-policy helpers (no model/media)."""

import os
import sys

sys.path.insert(
    0, os.path.join(os.path.dirname(os.path.abspath(__file__)), "research")
)

from separation_policy import (  # noqa: E402
    build_veto_spans,
    expand_spans,
    high_level_fraction,
    merge_with_gap,
    policy_grid,
    score_baseline,
    score_veto,
    silero_peak_prob,
)

FAILURES: list[str] = []


def check(label: str, got, want) -> None:
    if got != want:
        FAILURES.append(f"{label}: got {got!r}, want {want!r}")


def main() -> int:
    check(
        "merge with gap joins close spans",
        merge_with_gap([(0.0, 1.0), (1.1, 2.0), (3.0, 4.0)], 100),
        [(0.0, 2.0), (3.0, 4.0)],
    )
    check(
        "merge with gap keeps distant spans apart",
        merge_with_gap([(0.0, 1.0), (1.2, 2.0)], 100),
        [(0.0, 1.0), (1.2, 2.0)],
    )
    check(
        "expand spans clamps at zero and total",
        expand_spans([(0.2, 1.0), (9.5, 9.9)], 0.5, total_s=10.0),
        [(0.0, 1.5), (9.0, 10.0)],
    )

    frames = [-40.0, -30.0, -20.0, -50.0]
    check("high fraction counts frames at or above", high_level_fraction(frames, 20, (0.0, 0.06), -30.0), 0.6666666666666666)
    check("high fraction no frames", high_level_fraction([], 20, (0, 1), -30.0), 0.0)
    check(
        "silero peak reads overlapping windows",
        silero_peak_prob([0.0, 0.4, 0.1, 0.2], 0.1, (0.1, 0.2)),
        0.4,
    )
    check("silero peak handles empty", silero_peak_prob([], 0.1, (0, 1)), 0.0)

    sep = [(0.0, 0.1), (2.0, 2.4), (5.0, 7.0)]
    cues = [(4.5, 5.0)]
    check("binary spans merge input", build_veto_spans(sep), [(0.0, 0.1), (2.0, 2.4), (5.0, 7.0)])
    check(
        "min duration filters short spans",
        build_veto_spans(sep, min_duration_ms=500),
        [(5.0, 7.0)],
    )
    check(
        "edge trim shrinks and drops short spans",
        build_veto_spans([(5.0, 7.0), (0.0, 0.3)], edge_trim_ms=200),
        [(5.2, 6.8)],
    )
    check(
        "max cue gap keeps only nearby spans",
        build_veto_spans(sep, raw_cues=cues, max_cue_gap_s=0.6),
        [(5.0, 7.0)],
    )
    check(
        "cue core margin clips spans",
        build_veto_spans(sep, raw_cues=cues, cue_core_margin_s=0.2),
        [(5.0, 5.2)],
    )

    track_frames = [-50.0] * 50 + [-20.0] * 50 + [-50.0] * 50
    check(
        "peak filter keeps loud span",
        build_veto_spans(
            [(0.0, 0.4), (1.0, 1.4)],
            frames_db=track_frames,
            frame_ms=20,
            min_peak_db=-30.0,
        ),
        [(1.0, 1.4)],
    )
    check(
        "mean filter rejects mixed span",
        build_veto_spans(
            [(0.0, 0.4), (1.0, 1.4)],
            frames_db=track_frames,
            frame_ms=20,
            min_mean_db=-30.0,
        ),
        [(1.0, 1.4)],
    )
    check(
        "high fraction filter",
        build_veto_spans(
            [(0.0, 0.4), (1.0, 1.4)],
            frames_db=track_frames,
            frame_ms=20,
            min_high_fraction=0.5,
            high_db=-30.0,
        ),
        [(1.0, 1.4)],
    )
    check(
        "frame threshold recomputes spans",
        build_veto_spans(
            [],
            frames_db=track_frames,
            frame_ms=20,
            frame_threshold_db=-30.0,
        ),
        [(1.0, 2.0)],
    )
    check(
        "merge gap joins before duration filter",
        build_veto_spans(
            [(0.0, 0.4), (0.6, 1.0)],
            merge_gap_ms=300,
            min_duration_ms=800,
        ),
        [(0.0, 1.0)],
    )
    check(
        "silero agreement filters spans",
        build_veto_spans(
            [(0.0, 0.2), (1.0, 1.2)],
            silero_probs=[0.9, 0.0, 0.0, 0.0, 0.9],
            silero_step_s=0.25,
            min_silero_peak=0.5,
        ),
        [(0.0, 0.2), (1.0, 1.2)],
    )
    check(
        "silero agreement rejects low-prob span",
        build_veto_spans(
            [(0.0, 0.2), (1.0, 1.2)],
            silero_probs=[0.9, 0.0, 0.0, 0.0, 0.1],
            silero_step_s=0.25,
            min_silero_peak=0.5,
        ),
        [(0.0, 0.2)],
    )

    truth = [(2.0, 3.0), (6.0, 7.0)]
    cues = [(2.0, 3.0)]
    detector_nv = [(0.0, 10.0)]
    baseline = score_baseline(truth, cues, detector_nv, 10.0, 0.5)
    check("baseline scoring mode", baseline["scoring_mode"], "detector_plus_cues")
    check("baseline leak ms", baseline["narration_on_dialogue_ms"], 1000.0)
    check("baseline retained ms", baseline["narratable_retained_ms"], 7000.0)
    check("baseline leak ratio", baseline["dialogue_leak_ratio"], 0.125)

    scored = score_veto(
        truth, cues, detector_nv, [(0.0, 1.0), (6.0, 8.0)], 10.0, 0.5
    )
    check("veto scoring mode", scored["scoring_mode"], "detector_cues_separation")
    check("veto ms", scored["separation_vetoed_ms"], 3000.0)
    check("useful veto ms", scored["useful_veto_ms"], 1000.0)
    check("bleed ms", scored["bleed_ms"], 2000.0)
    check("bleed share", scored["bleed_share_of_vetoed"], 0.6667)
    check("veto efficiency", scored["veto_efficiency"], 0.3333)
    check("no leak after veto", scored["dialogue_leak_ratio"], 0.0)
    check("retained after veto", scored["narratable_retained_ms"], 5000.0)
    check("veto span count", scored["veto_span_count"], 2)

    ids = [policy_id for policy_id, _ in policy_grid()]
    check("binary policy present", ids[0], "binary")
    check("grid has no duplicate ids", len(ids), len(set(ids)))
    check("silero policy added on request", "silero_peak_0.1" in [i for i, _ in policy_grid(True)], True)

    if FAILURES:
        print("separation policy tests failed:", file=sys.stderr)
        for failure in FAILURES:
            print(f"  - {failure}", file=sys.stderr)
        return 1
    print("separation policy tests passed")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
