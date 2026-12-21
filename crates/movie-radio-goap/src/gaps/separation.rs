use movie_radio_types::{SeparationPolicy, SeparationTrack, VisualGap};

use super::subtract_cues;

fn spans_in_range(spans: &[(u64, u64)], start_ms: u64, end_ms: u64) -> &[(u64, u64)] {
    let first = spans.partition_point(|&(_, end)| end <= start_ms);
    let last = spans.partition_point(|&(start, _)| start < end_ms);
    if first < last {
        &spans[first..last]
    } else {
        &[]
    }
}

fn veto_with_spans(gaps: &[VisualGap], spans: &[(u64, u64)], min_piece_ms: u64) -> Vec<VisualGap> {
    let mut out = Vec::with_capacity(gaps.len());
    for gap in gaps {
        let overlapping = spans_in_range(spans, gap.start_ms, gap.end_ms);
        if overlapping.is_empty() {
            out.push(gap.clone());
        } else {
            out.extend(subtract_cues(
                std::slice::from_ref(gap),
                overlapping,
                0,
                min_piece_ms,
            ));
        }
    }
    out.sort_by_key(|gap| gap.start_ms);
    out
}

/// Opt-in independent veto: removes vocals found by speech separation from the
/// gaps. Unlike subtitle cues this signal comes from the audio itself, so it
/// catches dialogue the cue file misses. Gaps without overlapping vocals pass
/// through untouched; overlapping ones keep only the stretches outside the
/// vocals, and pieces shorter than `min_piece_ms` are dropped. Output is
/// ordered by start time.
pub fn veto_separation_speech(
    gaps: &[VisualGap],
    track: &SeparationTrack,
    min_piece_ms: u64,
) -> Vec<VisualGap> {
    veto_with_spans(gaps, track.spans(), min_piece_ms)
}

/// Same veto with a selectable policy. `cues_ms` are raw (unpadded) dialogue
/// cues; the calibrated policy only vetoes spans near a cue and loud enough
/// (see `SeparationPolicy`). Without cues the calibrated policy vetoes nothing.
pub fn veto_separation_speech_with_policy(
    gaps: &[VisualGap],
    track: &SeparationTrack,
    cues_ms: &[(u64, u64)],
    policy: SeparationPolicy,
    min_piece_ms: u64,
) -> Vec<VisualGap> {
    let spans = track.veto_spans(policy, cues_ms);
    veto_with_spans(gaps, &spans, min_piece_ms)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gap(start_ms: u64, end_ms: u64) -> VisualGap {
        VisualGap {
            start_ms,
            end_ms,
            confidence: 0.9,
            reason: "r".into(),
            priority: 3,
            tags: vec!["ambience".into()],
            trend: None,
        }
    }

    fn spans(gaps: &[VisualGap]) -> Vec<(u64, u64)> {
        gaps.iter().map(|g| (g.start_ms, g.end_ms)).collect()
    }

    #[test]
    fn vocals_at_the_edge_trim_the_gap() {
        let track = SeparationTrack::new(vec![(0, 4_000)]);
        let out = veto_separation_speech(&[gap(2_000, 10_000)], &track, 1_000);
        assert_eq!(spans(&out), vec![(4_000, 10_000)]);
        assert_eq!(out[0].tags, ["ambience"]);
    }

    #[test]
    fn vocals_in_the_middle_split_the_gap() {
        let track = SeparationTrack::new(vec![(8_000, 12_000)]);
        let out = veto_separation_speech(&[gap(0, 20_000)], &track, 1_000);
        assert_eq!(spans(&out), vec![(0, 8_000), (12_000, 20_000)]);
    }

    #[test]
    fn fully_covered_gap_and_short_remainders_are_dropped() {
        let track = SeparationTrack::new(vec![(0, 9_500), (20_000, 30_000)]);
        let gaps = [gap(1_000, 5_000), gap(8_000, 10_000), gap(21_000, 25_000)];
        assert!(veto_separation_speech(&gaps, &track, 1_000).is_empty());
    }

    #[test]
    fn empty_track_and_distant_vocals_are_a_no_op() {
        let gaps = vec![gap(0, 500), gap(3_000, 9_000)];
        let empty = SeparationTrack::default();
        assert_eq!(
            spans(&veto_separation_speech(&gaps, &empty, 1_000)),
            spans(&gaps)
        );
        let far = SeparationTrack::new(vec![(50_000, 60_000)]);
        assert_eq!(
            spans(&veto_separation_speech(&gaps, &far, 1_000)),
            spans(&gaps)
        );
    }

    #[test]
    fn calibrated_policy_vetoes_only_loud_spans_near_a_cue() {
        let mut frames = vec![-40.0_f32; 1_000];
        frames[100..200].fill(-10.0);
        frames[500..600].fill(-30.0);
        frames[800..850].fill(-10.0);
        let mut track =
            SeparationTrack::new(vec![(2_000, 4_000), (10_000, 12_000), (16_000, 17_000)]);
        track.frame_ms = 20;
        track.frames_db = frames;
        let cues = [(4_500, 5_000)];
        let gaps = [gap(0, 20_000)];
        let out = veto_separation_speech_with_policy(
            &gaps,
            &track,
            &cues,
            SeparationPolicy::Calibrated,
            1_000,
        );
        assert_eq!(spans(&out), vec![(0, 2_000), (4_000, 20_000)]);
        let binary = veto_separation_speech_with_policy(
            &gaps,
            &track,
            &cues,
            SeparationPolicy::Binary,
            1_000,
        );
        assert_eq!(
            spans(&binary),
            vec![
                (0, 2_000),
                (4_000, 10_000),
                (12_000, 16_000),
                (17_000, 20_000)
            ]
        );
    }

    #[test]
    fn calibrated_policy_without_cues_leaves_gaps_untouched() {
        let mut track = SeparationTrack::new(vec![(2_000, 4_000)]);
        track.frames_db = vec![-10.0_f32; 500];
        let gaps = [gap(0, 10_000)];
        let out = veto_separation_speech_with_policy(
            &gaps,
            &track,
            &[],
            SeparationPolicy::Calibrated,
            1_000,
        );
        assert_eq!(spans(&out), vec![(0, 10_000)]);
    }
}
