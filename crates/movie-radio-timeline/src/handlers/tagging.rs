//! Windowed media tagging: the decoded track is spooled to disk and each
//! non-voice segment reads only its own window (#418).

use anyhow::Result;
use movie_radio_goap::OriginalAudio;
use movie_radio_pipeline::pipeline::tags::{add_tags_from_reader, TagRules};
use movie_radio_types::TimelineOutput;
use movie_radio_verification::SampleSource;
use std::borrow::Cow;
use std::path::Path;

/// Tags `timeline` from `input_media` without holding the decoded track in
/// memory. Produces the same tags as `tags::add_tags`.
pub fn tag_media_windowed(
    input_media: &Path,
    timeline: &mut TimelineOutput,
    rules: Option<&TagRules>,
) -> Result<()> {
    let audio = OriginalAudio::decode(input_media, timeline.analysis_sample_rate)?;
    tag_from_source(&audio, timeline, rules)
}

fn tag_from_source<S: SampleSource + ?Sized>(
    source: &S,
    timeline: &mut TimelineOutput,
    rules: Option<&TagRules>,
) -> Result<()> {
    let sr = timeline.analysis_sample_rate;
    add_tags_from_reader(source.len(), sr, timeline, rules, |start, end| {
        let mut clip = Vec::new();
        source.read_window(start, end, &mut clip)?;
        Ok(Cow::Owned(clip))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use movie_radio_pipeline::pipeline::tags::{add_tags, add_tags_from_samples};
    use movie_radio_types::{Segment, SegmentKind};

    const SR: u32 = 16_000;

    fn fixture_samples() -> Vec<f32> {
        let mut state = 0x1234_5678u32;
        (0..SR as usize * 6)
            .map(|i| {
                let t = i as f32 / SR as f32;
                state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let noise = (state >> 8) as f32 / (1u32 << 24) as f32 - 0.5;
                match i / (SR as usize) {
                    0 | 1 => 0.0005 * noise,
                    2 | 3 => 0.2 * (2.0 * std::f32::consts::PI * 110.0 * t).sin(),
                    _ => 0.15 * noise,
                }
            })
            .collect()
    }

    fn timeline() -> TimelineOutput {
        let seg = |start_ms, end_ms, kind| Segment {
            start_ms,
            end_ms,
            kind,
            confidence: 1.0,
            tags: Vec::new(),
            prompt: None,
            sfx_trigger: None,
        };
        TimelineOutput {
            file: "fixture".into(),
            analysis_sample_rate: SR,
            frame_ms: 20,
            segments: vec![
                seg(0, 1500, SegmentKind::NonVoice),
                seg(1500, 2200, SegmentKind::Speech),
                seg(2200, 4100, SegmentKind::NonVoice),
                seg(4100, 5900, SegmentKind::NonVoice),
                seg(5900, 9000, SegmentKind::NonVoice),
            ],
        }
    }

    #[test]
    fn windowed_tagging_matches_sample_and_file_tagging() {
        let samples = fixture_samples();
        let dir = tempfile::tempdir().expect("tempdir");
        let wav = dir.path().join("fixture.wav");
        let spec = hound::WavSpec {
            channels: 1,
            sample_rate: SR,
            bits_per_sample: 32,
            sample_format: hound::SampleFormat::Float,
        };
        let mut writer = hound::WavWriter::create(&wav, spec).expect("wav");
        for s in &samples {
            writer.write_sample(*s).expect("sample");
        }
        writer.finalize().expect("finalize");

        let mut from_samples = timeline();
        add_tags_from_samples(&samples, SR, &mut from_samples, None);

        let mut from_file = timeline();
        add_tags(&wav, &mut from_file, None).expect("add_tags");

        let mut windowed = timeline();
        tag_media_windowed(&wav, &mut windowed, None).expect("windowed");

        let spooled = OriginalAudio::from_samples(&samples).expect("spool");
        let mut from_reader = timeline();
        tag_from_source(&spooled, &mut from_reader, None).expect("reader");

        let render = |t: &TimelineOutput| serde_json::to_string(t).expect("json");
        assert!(from_samples
            .segments
            .iter()
            .any(|s| s.kind == SegmentKind::NonVoice && !s.tags.is_empty()));
        assert_eq!(render(&from_samples), render(&from_reader));
        assert_eq!(render(&from_file), render(&windowed));
        assert_eq!(render(&from_samples), render(&windowed));
    }
}
