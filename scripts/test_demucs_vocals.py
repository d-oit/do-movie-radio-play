#!/usr/bin/env python3
"""Deterministic tests for the Demucs vocals sidecar helpers (no model, no media)."""

import json
import os
import sys

sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), "research"))

from demucs_vocals import (
    DB_FLOOR,
    build_track,
    frame_rms_db,
    serialize_track,
    speech_spans,
)

FAILURES: list[str] = []


def check(label: str, got, want) -> None:
    if got != want:
        FAILURES.append(f"{label}: got {got!r}, want {want!r}")


def main() -> int:
    # 1 kHz sample rate and 10 ms frames give 10-sample frames.
    full_scale = [1.0] * 10
    half_scale = [0.5] * 10
    silence = [0.0] * 10
    check("full scale is 0 dB", frame_rms_db(full_scale, 1000, 10), [0.0])
    check("half scale is -6.02 dB", frame_rms_db(half_scale, 1000, 10), [-6.02])
    check("silence hits the floor", frame_rms_db(silence, 1000, 10), [DB_FLOOR])
    check(
        "negative samples match positive",
        frame_rms_db([-0.5] * 10, 1000, 10),
        [-6.02],
    )
    check(
        "frames follow sample order",
        frame_rms_db(full_scale + silence + half_scale, 1000, 10),
        [0.0, DB_FLOOR, -6.02],
    )
    check("partial last frame uses its own length", frame_rms_db([1.0] * 15, 1000, 10), [0.0, 0.0])
    check("empty input yields no frames", frame_rms_db([], 1000, 10), [])
    check("rounded to 2 decimals", frame_rms_db([0.3] * 10, 1000, 10), [-10.46])

    levels = [-80.0, -30.0, -30.0, -80.0, -80.0, -20.0, -80.0, -35.0, -35.0]
    check(
        "runs at or above threshold",
        speech_spans(levels, 20, -40.0),
        [[20, 60], [100, 120], [140, 180]],
    )
    check("threshold is inclusive", speech_spans([-40.0, -41.0], 20, -40.0), [[0, 20]])
    check("no speech", speech_spans([-90.0, -90.0], 20, -40.0), [])
    check("all speech", speech_spans([-10.0, -10.0, -10.0], 20, -40.0), [[0, 60]])
    check("empty frames", speech_spans([], 20, -40.0), [])
    check(
        "merge gap joins close runs",
        speech_spans(levels, 20, -40.0, merge_gap_ms=20),
        [[20, 60], [100, 180]],
    )
    check(
        "merge gap narrower than the pause keeps runs apart",
        speech_spans(levels, 20, -40.0, merge_gap_ms=19),
        [[20, 60], [100, 120], [140, 180]],
    )
    check(
        "wide merge gap joins everything",
        speech_spans(levels, 20, -40.0, merge_gap_ms=40),
        [[20, 180]],
    )

    frames = frame_rms_db([0.0] * 10 + [0.5] * 20, 1000, 10)
    track = build_track("m.wav", "htdemucs", frames, 10, -40.0)
    check("track speech spans", track["speech_spans_ms"], [[10, 30]])
    check(
        "track keys",
        sorted(track),
        [
            "frame_ms",
            "frames_db",
            "model",
            "sample_rate_hz",
            "source",
            "speech_spans_ms",
            "threshold_db",
        ],
    )
    first = serialize_track(track)
    check("repeated JSON is byte-identical", serialize_track(track), first)
    check(
        "rebuilt track is byte-identical",
        serialize_track(build_track("m.wav", "htdemucs", list(frames), 10, -40.0)),
        first,
    )
    check("JSON round-trips", json.loads(first), track)
    check("JSON ends with a newline", first.endswith("\n"), True)
    check("rounded -0.0 prints as 0.0", str(frame_rms_db([0.9999] * 10, 1000, 10)), "[0.0]")

    if FAILURES:
        print("demucs vocals sidecar tests failed:", file=sys.stderr)
        for failure in FAILURES:
            print(f"  - {failure}", file=sys.stderr)
        return 1
    print("demucs vocals sidecar tests passed")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
