//! Two-tone fixture tests for explicit source audio track selection (#551).

use super::*;
use std::f32::consts::TAU;
use std::path::{Path, PathBuf};
use std::process::Command;

const TRACK0_HZ: u32 = 440;
const TRACK1_HZ: u32 = 880;

/// Matroska fixture: a video stream at global index 0, then audio ordinal 0
/// (mono 440 Hz, `deu`) at global index 1 and audio ordinal 1 (stereo 880 Hz,
/// `eng`) at global index 2, both with default disposition cleared.
fn two_tone_mkv(dir: &Path) -> Option<PathBuf> {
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

fn dominant_tone(samples: &[f32], sample_rate: u32) -> u32 {
    if tone_power(samples, sample_rate, TRACK1_HZ as f32)
        > tone_power(samples, sample_rate, TRACK0_HZ as f32)
    {
        TRACK1_HZ
    } else {
        TRACK0_HZ
    }
}

#[test]
fn probe_reports_audio_ordinals_language_and_channels() {
    let dir = tempfile::tempdir().expect("tempdir");
    let Some(fixture) = two_tone_mkv(dir.path()) else {
        return;
    };
    let streams = probe_audio_streams(&fixture).expect("probe");
    assert_eq!(
        streams.len(),
        2,
        "video stream must not be counted as audio"
    );
    assert_eq!(streams[0].ordinal, 0);
    assert_eq!(streams[0].language.as_deref(), Some("deu"));
    assert_eq!(streams[0].channels, Some(1));
    assert_eq!(streams[1].ordinal, 1);
    assert_eq!(streams[1].language.as_deref(), Some("eng"));
    assert_eq!(streams[1].channels, Some(2));
    let described = format_audio_streams(&streams);
    assert!(described.contains("0: lang=deu channels=1"), "{described}");
    assert!(described.contains("1: lang=eng channels=2"), "{described}");

    let selected = resolve_audio_track(&fixture, Some(1)).expect("resolve track 1");
    assert_eq!(selected.ordinal, Some(1));
    assert!(
        selected.describe().contains("0:a:1"),
        "{}",
        selected.describe()
    );
    let auto = resolve_audio_track(&fixture, None).expect("resolve auto");
    assert_eq!(auto.ordinal, None);
    assert!(auto.describe().contains("lang=eng"), "{}", auto.describe());
}

#[test]
fn explicit_ordinals_select_the_requested_tone_and_auto_stays_automatic() {
    let dir = tempfile::tempdir().expect("tempdir");
    let Some(fixture) = two_tone_mkv(dir.path()) else {
        return;
    };
    let rate = 16_000;
    let (track0, _) = decode_audio_tracked(&fixture, rate, Some(0)).expect("decode track 0");
    assert_eq!(dominant_tone(&track0, rate), TRACK0_HZ);
    let (track1, _) = decode_audio_tracked(&fixture, rate, Some(1)).expect("decode track 1");
    assert_eq!(dominant_tone(&track1, rate), TRACK1_HZ);
    let (auto, _) = decode_audio_tracked(&fixture, rate, None).expect("decode automatic");
    assert_eq!(dominant_tone(&auto, rate), TRACK1_HZ);
}

#[test]
fn streaming_raw_spool_selects_the_requested_tone() {
    let dir = tempfile::tempdir().expect("tempdir");
    let Some(fixture) = two_tone_mkv(dir.path()) else {
        return;
    };
    let rate = 16_000;
    for (ordinal, expected) in [(0usize, TRACK0_HZ), (1, TRACK1_HZ)] {
        let out = dir.path().join(format!("track-{ordinal}.f32"));
        decode_audio_to_raw_f32_tracked(&fixture, rate, &out, Some(ordinal)).expect("spool track");
        let samples = read_raw_f32(&out).expect("read spool");
        assert_eq!(dominant_tone(&samples, rate), expected);
    }
}

#[test]
fn invalid_audio_ordinal_fails_clearly_at_resolution_and_decode() {
    let dir = tempfile::tempdir().expect("tempdir");
    let Some(fixture) = two_tone_mkv(dir.path()) else {
        return;
    };
    let err = resolve_audio_track(&fixture, Some(2))
        .expect_err("ordinal 2 must be rejected")
        .to_string();
    assert!(err.contains("audio track 2 is unavailable"), "{err}");
    assert!(err.contains("lang=deu"), "{err}");
    assert!(err.contains("lang=eng"), "{err}");

    let err = decode_audio_tracked(&fixture, 16_000, Some(2))
        .expect_err("decode of missing track must fail")
        .to_string();
    assert!(err.contains("audio track 2"), "{err}");
}
