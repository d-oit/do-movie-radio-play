//! Source audio track selection for `produce` (#551).

use super::tests::{checkpoint_for, options, run, Behavior};
use super::*;
use movie_radio_goap::production::input_class;
use std::f32::consts::TAU;
use std::process::Command;

const TRACK0_HZ: u32 = 440;
const TRACK1_HZ: u32 = 880;

/// Matroska fixture with a video stream first, then mono 440 Hz (`deu`) as
/// audio ordinal 0 and stereo 880 Hz (`eng`) as audio ordinal 1, both with
/// default disposition cleared.
fn two_tone_movie(dir: &Path) -> Option<PathBuf> {
    let path = dir.join("two-tone.mkv");
    let status = Command::new("ffmpeg")
        .args([
            "-y",
            "-nostdin",
            "-hide_banner",
            "-loglevel",
            "error",
            "-f",
            "lavfi",
            "-i",
            "testsrc=size=16x16:rate=1:duration=1",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=440:sample_rate=48000:duration=1",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=880:sample_rate=48000:duration=1",
            "-filter_complex",
            "[1:a]aformat=channel_layouts=mono[a0];[2:a]pan=stereo|c0=c0|c1=c0[a1]",
            "-map",
            "0:v",
            "-map",
            "[a0]",
            "-map",
            "[a1]",
            "-c:v",
            "mpeg4",
            "-c:a",
            "pcm_s16le",
            "-metadata:s:a:0",
            "language=deu",
            "-metadata:s:a:1",
            "language=eng",
            "-disposition:a:0",
            "0",
            "-disposition:a:1",
            "0",
        ])
        .arg(&path)
        .status();
    match status {
        Ok(status) if status.success() => Some(path),
        _ => None,
    }
}

fn options_for_track(movie: &Path, dir: &Path, tag: &str, track: Option<usize>) -> ProduceOptions {
    let mut opts = options(movie, dir);
    opts.output = Some(dir.join(tag).join("deliverable.wav"));
    opts.audio_track = track;
    opts
}

fn tone_power(samples: &[f32], sample_rate: u32, frequency: f32) -> f32 {
    let mut re = 0.0_f32;
    let mut im = 0.0_f32;
    for (i, &sample) in samples.iter().enumerate() {
        let phase = TAU * frequency * i as f32 / sample_rate as f32;
        re += sample * phase.cos();
        im -= sample * phase.sin();
    }
    re * re + im * im
}

fn decoded_tone(opts: &ProduceOptions) -> u32 {
    let decoded = super::run_dir(opts).join("decoded.wav");
    let (samples, rate) = movie_radio_io::wav::read_wav_to_f32(&decoded).expect("read decoded");
    if tone_power(&samples, rate, TRACK1_HZ as f32) > tone_power(&samples, rate, TRACK0_HZ as f32) {
        TRACK1_HZ
    } else {
        TRACK0_HZ
    }
}

#[test]
fn produce_decodes_the_requested_ordinal_and_keeps_auto_when_omitted() {
    let dir = tempfile::tempdir().expect("tempdir");
    let Some(movie) = two_tone_movie(dir.path()) else {
        return;
    };
    for (tag, track, expected) in [
        ("track0", Some(0), TRACK0_HZ),
        ("track1", Some(1), TRACK1_HZ),
        ("auto", None, TRACK1_HZ),
    ] {
        let opts = options_for_track(&movie, dir.path(), tag, track);
        run(opts.clone(), Behavior::Tone).0.expect("produce run");
        assert_eq!(
            decoded_tone(&opts),
            expected,
            "tag {tag} must decode the expected tone"
        );
    }
}

#[test]
fn produce_fails_clearly_on_unavailable_audio_track() {
    let dir = tempfile::tempdir().expect("tempdir");
    let Some(movie) = two_tone_movie(dir.path()) else {
        return;
    };
    let opts = options_for_track(&movie, dir.path(), "invalid", Some(2));
    let err = run(opts, Behavior::Tone)
        .0
        .expect_err("missing track must fail");
    let message = format!("{err:#}");
    assert!(
        message.contains("audio track 2 is unavailable"),
        "{message}"
    );
    assert!(message.contains("lang=deu"), "{message}");
    assert!(message.contains("lang=eng"), "{message}");
}

#[test]
fn resume_after_switching_audio_tracks_invalidates_source_dependent_stages() {
    let dir = tempfile::tempdir().expect("tempdir");
    let Some(movie) = two_tone_movie(dir.path()) else {
        return;
    };
    let mut opts = options_for_track(&movie, dir.path(), "shared", Some(0));
    run(opts.clone(), Behavior::Tone).0.expect("track 0 run");
    assert_eq!(decoded_tone(&opts), TRACK0_HZ);
    let first = checkpoint_for(&opts);
    let source0 = first
        .fingerprints
        .get(input_class::SOURCE)
        .cloned()
        .expect("source fingerprint");

    opts.audio_track = Some(1);
    run(opts.clone(), Behavior::Tone).0.expect("track 1 resume");
    assert_eq!(decoded_tone(&opts), TRACK1_HZ);
    let switched = checkpoint_for(&opts);
    let source1 = switched
        .fingerprints
        .get(input_class::SOURCE)
        .cloned()
        .expect("source fingerprint");
    assert_ne!(source0, source1, "track switch must change source identity");
    for stage in ["decode_audio", "analyze_speech", "assemble_radio_play"] {
        assert_eq!(
            switched.outcomes.get(stage).map(String::as_str),
            Some("completed"),
            "{stage} must rerun after switching tracks"
        );
    }

    run(opts.clone(), Behavior::Tone)
        .0
        .expect("unchanged track 1 resume");
    let reused = checkpoint_for(&opts);
    assert_eq!(
        reused.outcomes.get("decode_audio").map(String::as_str),
        Some("reused"),
        "unchanged track selection must reuse decode"
    );

    opts.audio_track = Some(0);
    run(opts.clone(), Behavior::Tone)
        .0
        .expect("switch back to track 0");
    assert_eq!(decoded_tone(&opts), TRACK0_HZ);
    let back = checkpoint_for(&opts);
    assert_eq!(
        back.outcomes.get("decode_audio").map(String::as_str),
        Some("completed"),
        "switching back must rebuild the original track"
    );
}
