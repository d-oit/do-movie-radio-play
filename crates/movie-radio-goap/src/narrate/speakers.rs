//! Diarized speaker context for narration (#483).
//!
//! Opt-in: without a `DiarizationTrack` nothing is attached and the
//! serialized scripts stay byte-identical. Labels are anonymous diarization
//! ids, never character names; they are evidence, not an identification.

use movie_radio_types::{DiarizationTrack, SpeakerTurn};

use super::llm::EvidenceItem;
use super::NarrationScript;

/// Turns within this distance of a gap's boundaries count as nearby speakers.
pub const SPEAKER_CONTEXT_WINDOW_MS: u64 = 5_000;
/// Evidence id the LLM may cite for the nearby speaker turns.
pub const SPEAKER_EVIDENCE_ID: &str = "context.speakers";
const MAX_EVIDENCE_TURNS: usize = 12;

/// Turns near `[gap_start_ms, gap_end_ms]`, deterministically ordered.
pub fn gap_speaker_turns(
    track: &DiarizationTrack,
    gap_start_ms: u64,
    gap_end_ms: u64,
) -> Vec<SpeakerTurn> {
    track.turns_within(gap_start_ms, gap_end_ms, SPEAKER_CONTEXT_WINDOW_MS)
}

/// Sets each script's speaker context from the track.
pub fn attach_speaker_context(scripts: &mut [NarrationScript], track: &DiarizationTrack) {
    for script in scripts {
        script.speaker_context = gap_speaker_turns(track, script.gap_start_ms, script.gap_end_ms);
    }
}

/// Prompt evidence listing the nearby speakers; `None` when there are none.
pub fn speaker_evidence(turns: &[SpeakerTurn]) -> Option<EvidenceItem> {
    if turns.is_empty() {
        return None;
    }
    let listed: Vec<String> = turns
        .iter()
        .take(MAX_EVIDENCE_TURNS)
        .map(|turn| {
            let label: String = turn.speaker.chars().filter(|c| !c.is_control()).collect();
            format!("{label} {}-{} ms", turn.start_ms, turn.end_ms)
        })
        .collect();
    Some(EvidenceItem {
        id: SPEAKER_EVIDENCE_ID.to_string(),
        description: format!(
            "diarized speakers within {} s of the gap (anonymous labels, not character names): {}",
            SPEAKER_CONTEXT_WINDOW_MS / 1_000,
            listed.join("; ")
        ),
    })
}
