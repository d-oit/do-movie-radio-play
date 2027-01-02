#!/usr/bin/env python3
"""Write timed dialogue cues (SRT) for a film that has no subtitles.

Speech-to-text over the film's own audio gives exact dialogue spans that
`radio-play --subtitles` uses as a hard veto, so narration never lands on speech.
Needs: pip install faster-whisper. Text is discarded by the pipeline; only the
timings matter, so a small model is enough.

Usage: transcribe_cues.py MEDIA OUT.srt [--model base] [--language de] [--vad]

Decoding is fixed (greedy, beam 5, no previous-text conditioning) so repeated
runs on the same media and model revision produce byte-identical cues. The
model revision and cache directory are recorded in a sidecar `.meta.json` so a
report can name the exact weights that produced it.
"""
import argparse
import hashlib
import json
import os
import subprocess
import sys
import tempfile

from cue_gate import DEFAULT_GATE_MAX_CUE_SECONDS, keep_cue, peak_evidences

try:
    from faster_whisper import WhisperModel
except ImportError as exc:  # explicit degradation, not a traceback
    print(
        "error: faster-whisper is not installed; install it with "
        "'pip install faster-whisper' or run radio-play with --no-auto-cues "
        f"to use VAD-only narration ({exc})",
        file=sys.stderr,
    )
    raise SystemExit(3)

# Pinned Systran/faster-whisper-base revision; bump deliberately with a report.
DEFAULT_MODEL_REVISION = "ebe41f70d5b6dfa9166e2c581c45c9c0cfc57b66"


def stamp(seconds: float) -> str:
    ms = int(round(seconds * 1000))
    h, ms = divmod(ms, 3_600_000)
    m, ms = divmod(ms, 60_000)
    s, ms = divmod(ms, 1000)
    return f"{h:02d}:{m:02d}:{s:02d},{ms:03d}"


def gate_by_vad_evidence(
    media: str, cues: list, floor: float, max_gated_seconds: float
) -> list:
    """Drop cues the bundled Silero model is sure contain no speech.

    Whisper (no VAD pre-filter, so short shouts survive) also hallucinates speech
    over score and ambience in long sustained passages; on Sintel only 14% of its
    cue time was real dialogue. Only cues longer than `max_gated_seconds` are
    gated: a short cue that is wrong costs its own duration, but dropping one can
    hide a shout. Measured on four films, gating every cue dropped 13 of 34
    shouts on Sprite Fright; gating only cues over 10 s dropped 4.
    """
    if floor <= 0 or not cues:
        return cues
    try:
        import numpy as np
        from faster_whisper.audio import decode_audio
        from faster_whisper.vad import get_vad_model

        audio = decode_audio(media, sampling_rate=16000)
        window = 512
        probs = np.asarray(get_vad_model()(audio[: len(audio) // window * window], num_samples=window)).reshape(-1)
    except Exception as exc:  # gating is an optimisation; never lose all cues over it
        print(f"warning: VAD evidence gate unavailable ({exc}); keeping all cues", file=sys.stderr)
        return cues
    step = window / 16000
    peaks = peak_evidences(probs, step, cues)
    kept = [
        cue
        for cue, peak in zip(cues, peaks)
        if keep_cue(cue[0], cue[1], peak, floor, max_gated_seconds)
    ]
    print(
        f"vad evidence gate kept {len(kept)}/{len(cues)} cues "
        f"(floor {floor}, only cues > {max_gated_seconds}s)",
        file=sys.stderr,
    )
    return kept


def extract_audio_track(media: str, ordinal: int) -> str:
    """Decode one audio ordinal to a temporary 16 kHz mono WAV for PyAV/Whisper."""
    fd, path = tempfile.mkstemp(prefix="mrplay-track-", suffix=".wav")
    os.close(fd)
    cmd = [
        "ffmpeg",
        "-nostdin",
        "-protocol_whitelist",
        "file,pipe,fd",
        "-hide_banner",
        "-loglevel",
        "error",
        "-i",
        media,
        "-map",
        f"0:a:{ordinal}",
        "-vn",
        "-ac",
        "1",
        "-ar",
        "16000",
        "-y",
        path,
    ]
    try:
        proc = subprocess.run(cmd, capture_output=True, text=True)
    except OSError as exc:
        os.unlink(path)
        print(
            f"error: cannot map audio track {ordinal} ({exc}); ffmpeg is required "
            "for --audio-track",
            file=sys.stderr,
        )
        raise SystemExit(4)
    if proc.returncode != 0:
        os.unlink(path)
        detail = proc.stderr.strip() or f"ffmpeg exited with {proc.returncode}"
        print(
            f"error: audio track {ordinal} is unavailable or unsupported: {detail}",
            file=sys.stderr,
        )
        raise SystemExit(4)
    return path


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("media")
    ap.add_argument("out")
    ap.add_argument("--model", default="base")
    ap.add_argument("--model-revision", default=DEFAULT_MODEL_REVISION,
                    help="Hugging Face revision to pin (default: the pinned base revision)")
    ap.add_argument("--cache-dir", default=None,
                    help="model download cache; recorded in the metadata sidecar")
    ap.add_argument("--language", default=None)
    ap.add_argument("--audio-track", type=int, default=None,
                    help="zero-based source audio ordinal (maps ffmpeg 0:a:N)")
    ap.add_argument("--vad", action=argparse.BooleanOptionalAction, default=False,
                    help="whisper's VAD pre-filter: ~6x faster but drops short shouts over loud action "
                    "(measured: dialogue leak 6.4%% vs 3.1%% on Tears of Steel)")
    ap.add_argument("--vad-threshold", type=float, default=0.15)
    ap.add_argument("--min-vad-evidence", type=float, default=0.1,
                    help="drop cues whose peak Silero speech probability is below this (0 disables)")
    ap.add_argument("--gate-max-cue-seconds", type=float,
                    default=DEFAULT_GATE_MAX_CUE_SECONDS,
                    help="only gate cues longer than this; short cues are kept so shouts survive")
    ap.add_argument("--meta-out", default=None,
                    help="write decode/model identity metadata here (default: OUT.meta.json)")
    args = ap.parse_args()
    media = args.media
    extracted = extract_audio_track(media, args.audio_track) if args.audio_track is not None else None
    if extracted is not None:
        media = extracted
    try:
        return run_transcription(args, media)
    finally:
        if extracted is not None:
            try:
                os.unlink(extracted)
            except OSError:
                pass


def run_transcription(args, media: str) -> int:
    model = WhisperModel(
        args.model,
        device="cpu",
        compute_type="int8",
        revision=args.model_revision,
        download_root=args.cache_dir,
    )
    segments, _ = model.transcribe(
        media,
        language=args.language,
        vad_filter=args.vad,
        vad_parameters={"min_silence_duration_ms": 400, "threshold": args.vad_threshold},
        word_timestamps=True,
        condition_on_previous_text=False,
        # No sampling fallback: it made cues differ run to run (70-99 cues on one film).
        temperature=0.0,
        beam_size=5,
    )
    cues = []
    for seg in segments:
        words = [w for w in (seg.words or []) if w.end > w.start]
        if not words:
            continue
        start, end = words[0].start, words[-1].end
        # A long segment may hide a pause; split where words are > 1 s apart.
        cur = [words[0]]
        for prev, w in zip(words, words[1:]):
            if w.start - prev.end > 1.0:
                cues.append((cur[0].start, cur[-1].end))
                cur = []
            cur.append(w)
        cues.append((cur[0].start, cur[-1].end))
    cues = gate_by_vad_evidence(
        media, cues, args.min_vad_evidence, args.gate_max_cue_seconds
    )
    with open(args.out, "w", encoding="utf-8") as fh:
        for i, (a, b) in enumerate(cues, 1):
            fh.write(f"{i}\n{stamp(a)} --> {stamp(b)}\n[speech]\n\n")
    with open(args.out, "rb") as fh:
        digest = hashlib.sha256(fh.read()).hexdigest()
    meta_path = args.meta_out or f"{args.out}.meta.json"
    with open(meta_path, "w", encoding="utf-8") as fh:
        json.dump(
            {
                "model": args.model,
                "model_revision": args.model_revision,
                "cache_dir": args.cache_dir,
                "device": "cpu",
                "compute_type": "int8",
                "decode": {
                    "temperature": 0.0,
                    "beam_size": 5,
                    "condition_on_previous_text": False,
                    "word_timestamps": True,
                    "vad_filter": args.vad,
                    "vad_threshold": args.vad_threshold,
                    "min_vad_evidence": args.min_vad_evidence,
                    "gate_max_cue_seconds": args.gate_max_cue_seconds,
                    "audio_track": args.audio_track,
                },
                "cue_count": len(cues),
                "output_sha256": digest,
            },
            fh,
            indent=2,
            sort_keys=True,
        )
        fh.write("\n")
    print(f"wrote {len(cues)} cues to {args.out}", file=sys.stderr)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
