use super::*;
use std::path::PathBuf;

fn write_test_wav(path: &std::path::Path, secs: u64) {
    // Speech bursts (440 Hz) separated by silence: silence becomes
    // non-voice segments, the bursts between them become candidates.
    // Bursts at 1-2.5s, 3.5-4.5s, 8-14s (last gap: 6s for the default
    // 6s floor); pure silence yields no speech gaps at all.
    let rate = 16_000u32;
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: rate,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut writer = hound::WavWriter::create(path, spec).expect("create test wav");
    for n in 0..rate as u64 * secs {
        let t = n as f32 / rate as f32;
        let speech = (1.0..2.5).contains(&t) || (3.5..4.5).contains(&t) || (8.0..14.0).contains(&t);
        let sample = if speech {
            (f32::sin(t * 440.0 * std::f32::consts::TAU) * 16_000.0) as i16
        } else {
            0i16
        };
        writer.write_sample(sample).expect("write sample");
    }
    writer.finalize().expect("finalize test wav");
}

fn write_long_speech_wav(path: &std::path::Path, secs: u64, speech_end_secs: u64) {
    // Continuous "speech" tone from 0 up to `speech_end_secs`, then true
    // silence to `secs`. The silent tail must clear `min_non_voice_ms`
    // (10s default) so the extractor reports it as one non-voice
    // segment, leaving a single long dialogue gap in front of it.
    let rate = 16_000u32;
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: rate,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut writer = hound::WavWriter::create(path, spec).expect("create test wav");
    for n in 0..rate as u64 * secs {
        let t = n as f32 / rate as f32;
        let sample = if (t as u64) < speech_end_secs {
            (f32::sin(t * 440.0 * std::f32::consts::TAU) * 16_000.0) as i16
        } else {
            0i16
        };
        writer.write_sample(sample).expect("write sample");
    }
    writer.finalize().expect("finalize test wav");
}

#[test]
fn long_speech_span_is_chunked_into_multiple_candidates() -> anyhow::Result<()> {
    let dir = tempfile::tempdir().expect("tempdir");
    let input = dir.path().join("movie.wav");
    // 41s of continuous "speech" followed by 11s of silence: one
    // dialogue gap far longer than MAX_CANDIDATE_MS (15s).
    write_long_speech_wav(&input, 52, 41);
    let cfg = AppConfig::default();
    let cands = extract_candidates(&input, &cfg, "alice")?;

    assert!(
        cands.len() >= 2,
        "a >15s span must yield multiple candidates, got {}",
        cands.len()
    );
    for cand in &cands {
        let duration_ms = cand
            .metadata
            .get("duration_ms")
            .and_then(serde_json::Value::as_u64)
            .expect("duration_ms present");
        assert!(duration_ms <= MAX_CANDIDATE_MS, "chunk exceeds cap");
    }
    // Chunks must tile the span back-to-back with no gaps between them.
    let mut sorted: Vec<(u64, u64)> = cands
        .iter()
        .map(|c| {
            let start = c.metadata["start_ms"].as_u64().unwrap();
            let end = c.metadata["end_ms"].as_u64().unwrap();
            (start, end)
        })
        .collect();
    sorted.sort_unstable();
    for pair in sorted.windows(2) {
        assert_eq!(pair[0].1, pair[1].0, "chunks must be contiguous");
    }
    Ok(())
}

#[test]
fn extract_valid() -> anyhow::Result<()> {
    let dir = tempfile::tempdir().expect("tempdir");
    let input = dir.path().join("movie.wav");
    write_test_wav(&input, 30);
    let cfg = AppConfig::default();
    let cands = extract_candidates(&input, &cfg, "alice")?;
    assert!(!cands.is_empty());
    assert_eq!(cands[0].character_name, "alice");
    // Clips are sliced intervals, not the whole movie.
    for cand in &cands {
        if !cand.metadata.contains_key("fallback") {
            let clip = cand.sample_paths.first().expect("clip path");
            assert_ne!(clip, &input, "candidate must point at its clip");
            assert!(clip.exists(), "clip must be written");
        }
    }
    Ok(())
}

#[test]
fn unsupported_family_rejected() {
    let mut cfg = AppConfig::default();
    cfg.voice_clone.family = "unknown_family".to_string();
    assert!(extract_candidates(&PathBuf::from("testdata/a.mkv"), &cfg, "bob").is_err());
}

#[test]
fn empty_character_rejected() {
    let cfg = AppConfig::default();
    assert!(extract_candidates(&PathBuf::from("testdata/a.mkv"), &cfg, "").is_err());
}

#[test]
fn dotted_filenames_accepted() {
    let dir = tempfile::tempdir().expect("tempdir");
    let input = dir.path().join("movie..final.wav");
    write_test_wav(&input, 30);
    let cfg = AppConfig::default();
    // `..` inside a filename is not a parent-dir escape.
    assert!(extract_candidates(&input, &cfg, "alice").is_ok());
}

#[test]
fn configured_minimum_sample_seconds_enforced() {
    let dir = tempfile::tempdir().expect("tempdir");
    let input = dir.path().join("movie.wav");
    write_test_wav(&input, 30);
    let mut cfg = AppConfig::default();
    // Default floor is 6s; raising it must not admit shorter gaps.
    cfg.voice_clone.min_sample_seconds = 60.0;
    let cands = extract_candidates(&input, &cfg, "alice").expect("run");
    for cand in &cands {
        if let Some(serde_json::Value::Number(ms)) = cand.metadata.get("duration_ms") {
            assert!(
                ms.as_u64().unwrap_or(u64::MAX) >= 60_000 || cand.metadata.contains_key("fallback")
            );
        }
    }
}

#[test]
fn one_second_minimum_admitted() {
    let dir = tempfile::tempdir().expect("tempdir");
    let input = dir.path().join("movie.wav");
    write_test_wav(&input, 30);
    let mut cfg = AppConfig::default();
    cfg.voice_clone.min_sample_seconds = 1.0;
    // Schema floor (1s) applies: must not error, whatever gaps decode yields.
    assert!(extract_candidates(&input, &cfg, "alice").is_ok());
}

#[test]
fn traversal_inputs_rejected() {
    let cfg = AppConfig::default();
    assert!(extract_candidates(&PathBuf::from("../secret/movie.wav"), &cfg, "alice").is_err());
    assert!(extract_candidates(&PathBuf::from("testdata/a.wav"), &cfg, "../../pwn").is_err());
    // Absolute paths are accepted: reads use the caller's own privileges.
    let abs = PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/testdata/movie.mkv"));
    assert!(extract_candidates(&abs, &cfg, "alice").is_ok());
}

fn turn(start_ms: u64, end_ms: u64, speaker: &str) -> movie_radio_types::SpeakerTurn {
    movie_radio_types::SpeakerTurn {
        start_ms,
        end_ms,
        speaker: speaker.to_string(),
    }
}

fn two_speaker_track() -> DiarizationTrack {
    DiarizationTrack::new(vec![
        turn(0, 15_000, "SPEAKER_00"),
        turn(15_000, 41_000, "SPEAKER_01"),
    ])
    .expect("track")
}

#[test]
fn diarization_keeps_clips_inside_single_speaker_runs() -> anyhow::Result<()> {
    let dir = tempfile::tempdir().expect("tempdir");
    let input = dir.path().join("movie.wav");
    write_long_speech_wav(&input, 52, 41);
    let cfg = AppConfig::default();
    let track = two_speaker_track();

    let cands = extract_candidates_with_diarization(&input, &cfg, "alice", Some(&track), None)?;
    assert_eq!(cands.len(), 3);
    let speakers: Vec<String> = cands
        .iter()
        .map(|c| c.speaker_attribution().expect("attribution").speaker)
        .collect();
    assert_eq!(speakers, ["SPEAKER_00", "SPEAKER_01", "SPEAKER_01"]);
    for cand in &cands {
        let attribution = cand.speaker_attribution().expect("attribution");
        assert_eq!(attribution.purity, 1.0);
        assert_eq!(attribution.turn_count, 1);
    }
    Ok(())
}

#[test]
fn diarization_falls_back_to_mixed_gap_tiling() -> anyhow::Result<()> {
    let dir = tempfile::tempdir().expect("tempdir");
    let input = dir.path().join("movie.wav");
    write_long_speech_wav(&input, 52, 41);
    let cfg = AppConfig::default();
    // Every turn is 3s, below the 6s floor: no single-speaker span is
    // long enough, so the gap is tiled as a whole with purity metadata.
    let alternating = (0..14)
        .map(|i| {
            turn(
                i * 3_000,
                (i + 1) * 3_000,
                if i % 2 == 0 { "A" } else { "B" },
            )
        })
        .collect();
    let track = DiarizationTrack::new(alternating)?;

    let cands = extract_candidates_with_diarization(&input, &cfg, "alice", Some(&track), None)?;
    assert_eq!(cands.len(), 3);
    let first = cands[0].speaker_attribution().expect("attribution");
    assert!(first.purity < 1.0);
    assert!(first.turn_count > 1);
    Ok(())
}

#[test]
fn diarization_speaker_filter_keeps_one_label() -> anyhow::Result<()> {
    let dir = tempfile::tempdir().expect("tempdir");
    let input = dir.path().join("movie.wav");
    write_long_speech_wav(&input, 52, 41);
    let cfg = AppConfig::default();
    let track = two_speaker_track();

    let cands = extract_candidates_with_diarization(
        &input,
        &cfg,
        "alice",
        Some(&track),
        Some("SPEAKER_01"),
    )?;
    assert_eq!(cands.len(), 2);
    for cand in &cands {
        assert_eq!(
            cand.speaker_attribution().expect("attribution").speaker,
            "SPEAKER_01"
        );
        let start = cand.metadata["start_ms"].as_u64().expect("start");
        assert!(start >= 15_000);
    }
    Ok(())
}

#[test]
fn unknown_diarization_speaker_rejected() {
    let cfg = AppConfig::default();
    let track = two_speaker_track();
    let err = extract_candidates_with_diarization(
        &PathBuf::from("testdata/a.wav"),
        &cfg,
        "alice",
        Some(&track),
        Some("SPEAKER_99"),
    )
    .expect_err("unknown speaker must fail");
    let message = err.to_string();
    assert!(message.contains("SPEAKER_99"));
    assert!(message.contains("SPEAKER_00"));
}

#[test]
fn extraction_without_track_records_no_attribution() -> anyhow::Result<()> {
    let dir = tempfile::tempdir().expect("tempdir");
    let input = dir.path().join("movie.wav");
    write_long_speech_wav(&input, 52, 41);
    let cfg = AppConfig::default();
    let cands = extract_candidates(&input, &cfg, "alice")?;
    assert_eq!(cands.len(), 3);
    assert!(cands.iter().all(|c| c.speaker_attribution().is_none()));
    Ok(())
}
