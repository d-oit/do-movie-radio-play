use super::*;
use crate::narration_store::{write_raw_f32, NarrationSource, NarrationSourceKind};

fn test_script(start_ms: u64, end_ms: u64, text: &str) -> NarrationScript {
    NarrationScript {
        gap_start_ms: start_ms,
        gap_end_ms: end_ms,
        text: text.to_string(),
        emotion: movie_radio_voice::Emotion::Neutral,
        word_count: 1,
        duration_ms: 1_000,
        evidence: crate::narrate::NarrationEvidence::default(),
        speaker_context: Vec::new(),
    }
}

#[test]
fn spooled_narration_stream_matches_buffered_assembly() {
    let assembler = RadioPlayAssembler::new(16_000, 50, 0.3)
        .with_time_stretch(true, 0)
        .with_dialogue_safety(250, 1.25);
    let original = varied_source(180_000);
    let scripts = vec![
        test_script(1_000, 4_000, "First line"),
        test_script(6_000, 9_000, "Second line"),
    ];
    let mut narration_audio = vec![
        Some(movie_radio_voice::AudioOutput {
            samples: vec![0.2; 20_000],
            sample_rate_hz: 16_000,
        }),
        Some(movie_radio_voice::AudioOutput {
            samples: vec![0.3; 15_000],
            sample_rate_hz: 16_000,
        }),
    ];
    let expected_segments = assembler.build_narration_segments(&scripts, &narration_audio);
    let buffered = assembler
        .assemble(&original, &expected_segments)
        .expect("buffered");

    let spool = tempfile::tempdir().expect("spool dir");
    let spooled = assembler
        .spool_narration_segments(&scripts, &mut narration_audio, &[], spool.path())
        .expect("spool narration");
    assert_eq!(spooled.len(), 2);
    assert!(
        narration_audio
            .iter()
            .flatten()
            .all(|audio| audio.samples.is_empty()),
        "spooling must move samples out of the context"
    );
    let mut bytes = Vec::new();
    assembler
        .assemble_to_writer(original.as_slice(), &spooled, &mut bytes)
        .expect("stream spooled");
    let streamed: Vec<f32> = bytes
        .as_chunks::<4>()
        .0
        .iter()
        .map(|chunk| f32::from_le_bytes(*chunk))
        .collect();
    assert_eq!(streamed, buffered);
}

#[test]
fn file_backed_narration_sources_match_in_memory_sources() {
    let assembler = RadioPlayAssembler::new(16_000, 50, 0.3)
        .with_time_stretch(true, 0)
        .with_dialogue_safety(250, 1.25);
    let original = varied_source(160_000);
    let scripts = ["One", "Two"]
        .into_iter()
        .enumerate()
        .map(|(i, text)| {
            let start_ms = 1_000 + i as u64 * 4_000;
            test_script(start_ms, start_ms + 3_000, text)
        })
        .collect::<Vec<_>>();
    let samples = [vec![0.25; 18_000], vec![0.35; 12_000]];
    let in_memory = vec![
        Some(movie_radio_voice::AudioOutput {
            samples: samples[0].clone(),
            sample_rate_hz: 16_000,
        }),
        Some(movie_radio_voice::AudioOutput {
            samples: samples[1].clone(),
            sample_rate_hz: 16_000,
        }),
    ];
    let expected = assembler.build_narration_segments(&scripts, &in_memory);
    let buffered = assembler.assemble(&original, &expected).expect("buffered");

    let spool = tempfile::tempdir().expect("spool dir");
    let mut narration_audio = Vec::new();
    let mut sources = Vec::new();
    for (i, clip) in samples.iter().enumerate() {
        let path = spool.path().join(format!("source_{i}.f32"));
        write_raw_f32(&path, clip).expect("write raw spool");
        narration_audio.push(Some(movie_radio_voice::AudioOutput {
            samples: Vec::new(),
            sample_rate_hz: 16_000,
        }));
        sources.push(Some(NarrationSource {
            path,
            kind: NarrationSourceKind::RawF32,
            len_samples: clip.len(),
        }));
    }
    let spooled = assembler
        .spool_narration_segments(&scripts, &mut narration_audio, &sources, spool.path())
        .expect("spool narration");
    let mut bytes = Vec::new();
    assembler
        .assemble_to_writer(original.as_slice(), &spooled, &mut bytes)
        .expect("stream spooled");
    let streamed: Vec<f32> = bytes
        .as_chunks::<4>()
        .0
        .iter()
        .map(|chunk| f32::from_le_bytes(*chunk))
        .collect();
    assert_eq!(streamed, buffered);
}

#[test]
fn overlapping_sfx_segments_are_summed_per_chunk_like_buffered() {
    let assembler = RadioPlayAssembler::new(16_000, 50, 0.3);
    let original = varied_source(90_000);
    let narrations = vec![make_narration(10_000, 4_000)];
    let sfx = vec![
        sfx_segment(2_000, 20_000),
        sfx_segment(12_000, 30_000),
        sfx_segment(60_000, 5_000),
    ];
    let buffered = assembler
        .assemble_with_sfx(&original, &narrations, &sfx)
        .expect("buffered");
    let streamed = streamed_with_sfx(&assembler, &original, &narrations, &sfx);
    assert_eq!(streamed, buffered);
}
