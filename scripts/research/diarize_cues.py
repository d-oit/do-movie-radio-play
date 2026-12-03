#!/usr/bin/env python3
"""Write speaker diarization turns (JSON, optional RTTM) for a film.

Diarization gives `voice samples --diarization` the "who spoke when" signal:
reference clips come from single-speaker turns instead of a whole dialogue
span, so other speakers no longer contaminate a cloned voice.

Needs: pip install pyannote.audio (PyTorch backend, CPU-capable). The
pretrained pyannote/speaker-diarization-3.1 weights are gated on Hugging
Face: accept the conditions on the model page and export an access token
(DIAZ_HF_TOKEN by default). The sidecar is opt-in and only runs when called.

Usage: diarize_cues.py MEDIA OUT.json [--rttm OUT.rttm] [--device cpu]

Input audio is decoded, mixed down to mono and resampled to 16 kHz, matching
the pipeline's analysis rate, so no resampling boundary is introduced.
Turns are sorted by (start, end, speaker) so repeated runs on the same audio
and weights produce identical JSON.
"""
import argparse
import json
import os
import sys

DEFAULT_MODEL = "pyannote/speaker-diarization-3.1"
DEFAULT_TOKEN_ENV = "DIAZ_HF_TOKEN"
SAMPLE_RATE = 16_000
DEFAULT_MIN_TURN_SECONDS = 0.3


def normalize_turns(raw_turns, min_turn_seconds=DEFAULT_MIN_TURN_SECONDS):
    """Drop empty/short turns, round to ms and sort deterministically."""
    turns = []
    for start, end, speaker in raw_turns:
        start_ms = max(0, int(round(start * 1000)))
        end_ms = max(0, int(round(end * 1000)))
        if end_ms <= start_ms:
            continue
        if end_ms - start_ms < min_turn_seconds * 1000:
            continue
        turns.append(
            {"start_ms": start_ms, "end_ms": end_ms, "speaker": str(speaker)}
        )
    turns.sort(key=lambda turn: (turn["start_ms"], turn["end_ms"], turn["speaker"]))
    return turns


def rttm_lines(turns, uri):
    lines = []
    for turn in turns:
        start = turn["start_ms"] / 1000
        duration = (turn["end_ms"] - turn["start_ms"]) / 1000
        lines.append(
            f"SPEAKER {uri} 1 {start:.3f} {duration:.3f} "
            f"<NA> <NA> {turn['speaker']} <NA> <NA>"
        )
    return lines


def load_waveform(media):
    """Decode to the pipeline's 16 kHz mono analysis input."""
    import torch
    import torchaudio

    waveform, sample_rate = torchaudio.load(media)
    if waveform.shape[0] > 1:
        waveform = waveform.mean(dim=0, keepdim=True)
    if sample_rate != SAMPLE_RATE:
        waveform = torchaudio.functional.resample(waveform, sample_rate, SAMPLE_RATE)
    return waveform


def run_diarization(media, model, token, device, min_turn_seconds):
    import torch
    from pyannote.audio import Pipeline

    waveform = load_waveform(media)
    try:
        pipeline = Pipeline.from_pretrained(model, token=token)
    except TypeError:
        # Older pyannote releases spell the argument use_auth_token.
        pipeline = Pipeline.from_pretrained(model, use_auth_token=token)
    if device != "auto":
        pipeline.to(torch.device(device))
    diarization = pipeline({"waveform": waveform, "sample_rate": SAMPLE_RATE})
    raw = [
        (turn.start, turn.end, speaker)
        for turn, _, speaker in diarization.itertracks(yield_label=True)
    ]
    return normalize_turns(raw, min_turn_seconds)


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("media")
    parser.add_argument("out")
    parser.add_argument("--rttm")
    parser.add_argument("--model", default=DEFAULT_MODEL)
    parser.add_argument("--token-env", default=DEFAULT_TOKEN_ENV)
    parser.add_argument("--device", default="auto", choices=["auto", "cpu", "cuda", "mps"])
    parser.add_argument("--min-turn-seconds", type=float, default=DEFAULT_MIN_TURN_SECONDS)
    args = parser.parse_args()

    token = os.environ.get(args.token_env, "").strip()
    if not token:
        print(
            f"error: {args.token_env} is not set; {args.model} is gated on "
            "Hugging Face. Accept the model conditions on its model page, then "
            f"export an access token as {args.token_env}",
            file=sys.stderr,
        )
        return 2

    try:
        turns = run_diarization(
            args.media,
            args.model,
            token,
            args.device,
            args.min_turn_seconds,
        )
    except ImportError as exc:
        print(
            "error: pyannote.audio is not installed; install it with "
            f"'pip install pyannote.audio' (includes torch/torchaudio) ({exc})",
            file=sys.stderr,
        )
        return 3
    except Exception as exc:  # report the failure instead of a traceback
        print(f"error: diarization failed: {exc}", file=sys.stderr)
        return 1

    speakers = sorted({turn["speaker"] for turn in turns})
    with open(args.out, "w", encoding="utf-8") as handle:
        json.dump(
            {
                "source": args.media,
                "model": args.model,
                "sample_rate_hz": SAMPLE_RATE,
                "speakers": speakers,
                "turn_count": len(turns),
                "turns": turns,
            },
            handle,
            indent=2,
            sort_keys=True,
        )
        handle.write("\n")
    if args.rttm:
        with open(args.rttm, "w", encoding="utf-8") as handle:
            handle.write("\n".join(rttm_lines(turns, args.media)) + "\n")
    print(
        f"wrote {len(turns)} turns ({len(speakers)} speakers) to {args.out}",
        file=sys.stderr,
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
