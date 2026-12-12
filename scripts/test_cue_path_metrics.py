#!/usr/bin/env python3
"""Tests for the cue-path scoring semantics (no media, no model).

The important invariant: narration windows are the detector's non-voice time
minus cues, so scored leak can never include dialogue the detector already
refused to narrate.
"""

import sys

import json
import tempfile
from pathlib import Path

from evaluate_cue_path import evaluate, load_separation_speech, subtract

FAILURES: list[str] = []


def check(label: str, got, want) -> None:
    if got != want:
        FAILURES.append(f"{label}: got {got!r}, want {want!r}")


def main() -> int:
    check("subtract middle", subtract([(0, 10)], [(3, 5)]), [(0, 3), (5, 10)])
    check("subtract edge", subtract([(0, 10)], [(0, 2)]), [(2, 10)])
    check("subtract none", subtract([(0, 10)], [(20, 30)]), [(0, 10)])
    check("subtract covering", subtract([(0, 10)], [(0, 30)]), [])
    check("subtract splits twice", subtract([(0, 10)], [(2, 4), (6, 8)]),
          [(0, 2), (4, 6), (8, 10)])

    # Dialogue 0-2 s, cue 3-5 s, detector correctly calling 2-4 s speech.
    truth = [(0.0, 2.0)]
    cues = [(3.0, 5.0)]
    detector = [(2.0, 4.0), (6.0, 10.0)]
    scored = evaluate(truth, cues, 10.0, 0.0, 1000, None, detector)
    check("mode", scored["scoring_mode"], "detector_plus_cues")
    # Detector non-voice is 2 s + 4 s.
    check("narratable is detector non-voice", scored["narratable_ms"], 6000.0)
    # The cue removes 3-4 s of that, leaving 2-3 s and 6-10 s.
    check("narration windows exclude cues", scored["narration_window_ms"], 5000.0)
    check("no leak when detector excludes dialogue", scored["dialogue_leak_ratio"], 0.0)
    check("cue veto counted", scored["cue_vetoed_ms"], 1000.0)

    # Same cue, but the detector wrongly narrates the dialogue range 0-2 s.
    wrong = [(0.0, 4.0), (6.0, 10.0)]
    scored = evaluate(truth, cues, 10.0, 0.0, 1000, None, wrong)
    check("detector leak surfaces", scored["narration_on_dialogue_ms"], 2000.0)
    # Narration is 0-3 s plus 6-10 s = 7 s, of which 2 s is dialogue.
    check("leak ratio", scored["dialogue_leak_ratio"], 0.2857)

    # Without a timeline the mode is labelled as an upper bound, not the shipped path.
    legacy = evaluate(truth, cues, 10.0, 0.0, 1000)
    check("legacy mode label", legacy["scoring_mode"], "cue_only_upper_bound")

    # Separation veto: the detector wrongly narrates dialogue 0-2 s, but the
    # vocals stem hears speech at 0-2 s and removes it from the windows.
    base = evaluate(truth, cues, 10.0, 0.0, 1000, None, wrong)
    sep = [(0.0, 2.0)]
    scored = evaluate(truth, cues, 10.0, 0.0, 1000, None, wrong, sep)
    check("separation mode label", scored["scoring_mode"], "detector_cues_separation")
    check("separation removes the leak", scored["narration_on_dialogue_ms"], 0.0)
    check("separation leak ratio", scored["dialogue_leak_ratio"], 0.0)
    # Cue-only windows were 0-3 s plus 6-10 s; vocals cut 0-2 s of them.
    check("separation narration windows", scored["narration_window_ms"], 5000.0)
    check("separation vetoed time", scored["separation_vetoed_ms"], 2000.0)
    check("cue veto stays cue-only", scored["cue_vetoed_ms"], base["cue_vetoed_ms"])
    check("narratable is unchanged", scored["narratable_ms"], base["narratable_ms"])
    check("default mode label unchanged", base["scoring_mode"], "detector_plus_cues")
    check("default has no separation key", "separation_vetoed_ms" in base, False)

    # Vocals overlapping a cue must not be double counted.
    overlap = evaluate(truth, cues, 10.0, 0.0, 1000, None, wrong, [(3.0, 4.5)])
    check("overlap with cue counts once", overlap["separation_vetoed_ms"], 0.0)
    check("overlap leaves windows alone", overlap["narration_window_ms"], 7000.0)

    try:
        evaluate(truth, cues, 10.0, 0.0, 1000, None, None, sep)
        FAILURES.append("separation without a detector should raise")
    except ValueError:
        pass

    with tempfile.TemporaryDirectory() as tmp:
        track = Path(tmp) / "vocals.json"
        track.write_text(
            json.dumps({"speech_spans_ms": [[1000, 2000], [1500, 3000], [5, 5]]}),
            encoding="utf-8",
        )
        check("separation loader merges", load_separation_speech(track), [(1.0, 3.0)])

    if FAILURES:
        print("cue-path metric tests failed:", file=sys.stderr)
        for failure in FAILURES:
            print(f"  - {failure}", file=sys.stderr)
        return 1
    print("cue-path metric tests passed")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
