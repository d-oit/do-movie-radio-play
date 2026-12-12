use movie_radio_types::{SeparationTrack, VisualGap};

use super::subtract_cues;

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
    let mut out = Vec::with_capacity(gaps.len());
    for gap in gaps {
        let spans = track.spans_in(gap.start_ms, gap.end_ms);
        if spans.is_empty() {
            out.push(gap.clone());
        } else {
            out.extend(subtract_cues(
                std::slice::from_ref(gap),
                spans,
                0,
                min_piece_ms,
            ));
        }
    }
    out.sort_by_key(|g| g.start_ms);
    out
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
}
