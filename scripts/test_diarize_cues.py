#!/usr/bin/env python3
"""Deterministic tests for the diarization sidecar helpers (no model, no media)."""

import os
import sys

sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), "research"))

from diarize_cues import normalize_turns, rttm_lines

FAILURES: list[str] = []


def check(label: str, got, want) -> None:
    if got != want:
        FAILURES.append(f"{label}: got {got!r}, want {want!r}")


def main() -> int:
    turns = normalize_turns(
        [
            (2.0, 1.0, "B"),  # inverted: dropped
            (1.0004, 2.4996, "A"),
            (0.0, 0.1, "A"),  # below the 0.3 s floor: dropped
            (0.5, 1.5, "B"),
        ]
    )
    check(
        "normalized order and rounding",
        turns,
        [
            {"start_ms": 500, "end_ms": 1500, "speaker": "B"},
            {"start_ms": 1000, "end_ms": 2500, "speaker": "A"},
        ],
    )
    check("idempotent normalization", normalize_turns(
        [(t["start_ms"] / 1000, t["end_ms"] / 1000, t["speaker"]) for t in turns]
    ), turns)
    check("min turn floor is configurable", normalize_turns([(0.0, 0.5, "A")], 0.0), [
        {"start_ms": 0, "end_ms": 500, "speaker": "A"}
    ])
    check(
        "rttm line format",
        rttm_lines([{"start_ms": 1000, "end_ms": 2500, "speaker": "A"}], "movie.wav"),
        ["SPEAKER movie.wav 1 1.000 1.500 <NA> <NA> A <NA> <NA>"],
    )

    if FAILURES:
        print("diarization sidecar tests failed:", file=sys.stderr)
        for failure in FAILURES:
            print(f"  - {failure}", file=sys.stderr)
        return 1
    print("diarization sidecar tests passed")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
