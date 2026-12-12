#!/usr/bin/env python3
"""Write a vocal-activity track from Demucs speech separation (JSON).

An independent, audio-derived "is anyone speaking or singing here" signal for
non-voice gaps: subtitle cues miss dialogue the file never lists, and the
detector can mistake speech for ambience. The vocals stem of the separated mix
is cut into fixed frames, each frame's RMS level is stored in dB, and runs of
frames at or above a threshold become speech spans. The Rust pipeline reads
`speech_spans_ms` through `--separation-track` and keeps narration out of them.

Needs: pip install demucs (PyTorch backend, CPU-capable; GPU is optional).
Pretrained htdemucs weights are fetched by Demucs on first use and cached.
The sidecar is opt-in and only runs when called.

Usage: demucs_vocals.py MEDIA OUT.json [--model htdemucs] [--frame-ms 20]
                                       [--threshold-db -40] [--device cpu]

Input audio is decoded, mixed down to mono and resampled to 16 kHz, matching
the pipeline's analysis rate; it is resampled to the model's rate only for
separation and the vocals stem is brought back to 16 kHz for framing. Random
test-time shifts are disabled, and the JSON is written with sorted keys, so
repeated runs on the same audio and weights produce identical output.
"""
import argparse
import json
import math
import sys

DEFAULT_MODEL = "htdemucs"
SAMPLE_RATE = 16_000
DEFAULT_FRAME_MS = 20
DEFAULT_THRESHOLD_DB = -40.0
# Level reported for digital silence (log of zero).
DB_FLOOR = -120.0


def frame_mean_squares(samples, frame_len):
    """Mean square of each consecutive frame; the last frame may be partial."""
    out = []
    for start in range(0, len(samples), frame_len):
        chunk = samples[start : start + frame_len]
        out.append(sum(x * x for x in chunk) / len(chunk))
    return out


def mean_squares_to_db(mean_squares):
    """RMS level in dB relative to full scale, floored and rounded to 2 places."""
    frames = []
    for value in mean_squares:
        db = 10.0 * math.log10(value) if value > 0 else DB_FLOOR
        # `+ 0.0` turns a rounded -0.0 into 0.0 so the JSON text is stable.
        frames.append(round(max(DB_FLOOR, db), 2) + 0.0)
    return frames


def frame_rms_db(samples, sample_rate, frame_ms):
    frame_len = max(1, int(round(sample_rate * frame_ms / 1000)))
    return mean_squares_to_db(frame_mean_squares(samples, frame_len))


def speech_spans(frames_db, frame_ms, threshold_db, merge_gap_ms=0):
    """[start_ms, end_ms] runs of frames at or above the threshold, merged.

    Runs separated by at most `merge_gap_ms` are joined into one span.
    """
    spans = []
    run_start = None
    for index, level in enumerate(frames_db):
        if level >= threshold_db:
            if run_start is None:
                run_start = index
        elif run_start is not None:
            spans.append([run_start * frame_ms, index * frame_ms])
            run_start = None
    if run_start is not None:
        spans.append([run_start * frame_ms, len(frames_db) * frame_ms])
    merged = []
    for start, end in sorted(spans):
        if merged and start - merged[-1][1] <= merge_gap_ms:
            merged[-1][1] = max(merged[-1][1], end)
        else:
            merged.append([start, end])
    return merged


def build_track(source, model, frames_db, frame_ms, threshold_db):
    return {
        "source": source,
        "model": model,
        "sample_rate_hz": SAMPLE_RATE,
        "frame_ms": frame_ms,
        "threshold_db": threshold_db,
        "frames_db": frames_db,
        "speech_spans_ms": speech_spans(frames_db, frame_ms, threshold_db),
    }


def serialize_track(track):
    return json.dumps(track, sort_keys=True, separators=(",", ":")) + "\n"


def load_waveform(media):
    """Decode to the pipeline's 16 kHz mono analysis input."""
    import torchaudio

    waveform, sample_rate = torchaudio.load(media)
    if waveform.shape[0] > 1:
        waveform = waveform.mean(dim=0, keepdim=True)
    if sample_rate != SAMPLE_RATE:
        waveform = torchaudio.functional.resample(waveform, sample_rate, SAMPLE_RATE)
    return waveform


def separate_vocals(waveform, model_name, device):
    """Vocals stem of a (1, N) 16 kHz waveform as a 1-D 16 kHz tensor."""
    import torch
    import torchaudio
    from demucs.apply import apply_model
    from demucs.pretrained import get_model

    model = get_model(model_name)
    model.eval()
    if "vocals" not in model.sources:
        raise ValueError(f"model {model_name} has no vocals stem: {model.sources}")
    mix = torchaudio.functional.resample(waveform, SAMPLE_RATE, model.samplerate)
    mix = mix.repeat(model.audio_channels, 1)
    ref = mix.mean(0)
    scale = ref.std().clamp_min(1e-8)
    mix = (mix - ref.mean()) / scale
    with torch.no_grad():
        # shifts=0 avoids Demucs' random test-time shift, keeping output stable.
        sources = apply_model(
            model, mix[None], device=device, shifts=0, split=True, progress=False
        )[0]
    sources = sources * scale + ref.mean()
    vocals = sources[model.sources.index("vocals")].mean(0, keepdim=True)
    vocals = torchaudio.functional.resample(vocals, model.samplerate, SAMPLE_RATE)
    return vocals[0]


def tensor_mean_squares(vocals, frame_len):
    """`frame_mean_squares` for a 1-D tensor without a Python-level sample loop."""
    import torch

    squared = vocals.to(torch.float64) ** 2
    full = squared.numel() // frame_len
    out = []
    if full:
        out = squared[: full * frame_len].reshape(full, frame_len).mean(dim=1).tolist()
    tail = squared[full * frame_len :]
    if tail.numel():
        out.append(float(tail.mean()))
    return out


def run_separation(media, model_name, frame_ms, device):
    waveform = load_waveform(media)
    vocals = separate_vocals(waveform, model_name, device)
    frame_len = max(1, int(round(SAMPLE_RATE * frame_ms / 1000)))
    return mean_squares_to_db(tensor_mean_squares(vocals, frame_len))


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("media")
    parser.add_argument("out")
    parser.add_argument("--model", default=DEFAULT_MODEL)
    parser.add_argument("--frame-ms", type=int, default=DEFAULT_FRAME_MS)
    parser.add_argument("--threshold-db", type=float, default=DEFAULT_THRESHOLD_DB)
    parser.add_argument("--device", default="cpu")
    args = parser.parse_args()

    if args.frame_ms <= 0:
        print("error: --frame-ms must be positive", file=sys.stderr)
        return 1

    try:
        frames_db = run_separation(args.media, args.model, args.frame_ms, args.device)
    except ImportError as exc:
        print(
            "error: demucs is not installed; install it with "
            f"'pip install demucs' (includes torch/torchaudio) ({exc})",
            file=sys.stderr,
        )
        return 3
    except Exception as exc:  # report the failure instead of a traceback
        print(f"error: separation failed: {exc}", file=sys.stderr)
        return 1

    track = build_track(
        args.media, args.model, frames_db, args.frame_ms, args.threshold_db
    )
    try:
        with open(args.out, "w", encoding="utf-8") as handle:
            handle.write(serialize_track(track))
    except OSError as exc:
        print(f"error: cannot write {args.out}: {exc}", file=sys.stderr)
        return 1
    print(
        f"wrote {len(track['speech_spans_ms'])} speech spans "
        f"({len(frames_db)} frames) to {args.out}",
        file=sys.stderr,
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
