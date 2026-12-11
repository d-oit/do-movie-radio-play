use anyhow::Result;
use serde::{Deserialize, Serialize};

use movie_radio_types::{GapTrend, SegmentKind, TimelineOutput, VisualGap};
use movie_radio_voice::Emotion;

mod lang;
use lang::Phrases;

pub mod llm;
pub mod speakers;
pub mod stage;
pub mod visual;

/// Where a narration line's content came from. Serialized into scripts and the
/// visual review report so an audio-only fallback is never mistaken for a
/// frame-grounded description (#409).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum NarrationEvidence {
    AudioOnly {
        reason: String,
    },
    Visual {
        provider: String,
        model: String,
        frame_refs: Vec<String>,
        confidence: f32,
    },
    /// Narration composed by the configured LLM backend (#412) from the
    /// evidence ids it was allowed to cite.
    Generated {
        provider: String,
        model: String,
        evidence_ids: Vec<String>,
        #[serde(default)]
        uncertainty: Option<String>,
        #[serde(default)]
        pronunciation: Vec<llm::Pronunciation>,
    },
}

impl Default for NarrationEvidence {
    fn default() -> Self {
        Self::AudioOnly {
            reason: "acoustic description".to_string(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NarrationScript {
    pub gap_start_ms: u64,
    pub gap_end_ms: u64,
    pub text: String,
    pub emotion: Emotion,
    pub word_count: usize,
    pub duration_ms: u64,
    #[serde(default)]
    pub evidence: NarrationEvidence,
    /// Diarized speaker turns near the gap; empty (and omitted from JSON)
    /// unless a diarization track was supplied.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub speaker_context: Vec<movie_radio_types::SpeakerTurn>,
}

pub struct NarrationGenerator {
    pub words_per_minute: f64,
    pub density: f64,
    pub language: String,
}

impl Default for NarrationGenerator {
    fn default() -> Self {
        Self {
            words_per_minute: 150.0,
            density: 0.5,
            language: "de".to_string(),
        }
    }
}

impl NarrationGenerator {
    pub fn new(density: f64) -> Self {
        Self {
            density: density.clamp(0.0, 1.0),
            ..Default::default()
        }
    }

    /// Selects the narration language (`de` default, `en`).
    pub fn with_language(mut self, language: &str) -> Self {
        self.language = language.to_string();
        self
    }

    pub fn generate(
        &self,
        timeline: &TimelineOutput,
        gaps: &[VisualGap],
    ) -> Result<Vec<NarrationScript>> {
        let mut scripts: Vec<NarrationScript> = Vec::new();
        let phrases = lang::phrases(&self.language);

        let mut ordered: Vec<&VisualGap> = gaps.iter().collect();
        ordered.sort_by_key(|g| g.start_ms);
        for gap in ordered {
            if gap.confidence < 0.4 {
                continue;
            }

            let gap_duration_ms = gap.end_ms.saturating_sub(gap.start_ms);
            if gap_duration_ms < 1000 {
                continue;
            }

            let max_words = self.max_words_for_duration(gap_duration_ms);
            if max_words == 0 {
                continue;
            }

            let mut context = self.extract_context(timeline, gap);
            context.variant = scripts.len();
            let emotion = self.infer_emotion(&context);
            let text = reject_banned_filler_for(self.generate_text(&context, max_words), phrases);

            if text.is_empty() {
                tracing::debug!(
                    gap_start_ms = gap.start_ms,
                    max_words,
                    "gap too short for any whole narration clause; leaving unnarrated"
                );
                continue;
            }

            // Repeating the same line for the next window adds nothing to a listener.
            if scripts
                .last()
                .is_some_and(|prev| prev.gap_end_ms == gap.start_ms && prev.text == text)
            {
                continue;
            }

            let word_count = text.split_whitespace().count();
            let duration_ms = self.estimate_duration_ms(word_count);

            scripts.push(NarrationScript {
                gap_start_ms: gap.start_ms,
                gap_end_ms: gap.end_ms,
                text,
                emotion,
                word_count,
                duration_ms,
                evidence: NarrationEvidence::default(),
                speaker_context: Vec::new(),
            });
        }

        Ok(scripts)
    }

    pub(crate) fn max_words_for_duration(&self, duration_ms: u64) -> usize {
        let seconds = duration_ms as f64 / 1000.0;
        let raw_words = (seconds * self.words_per_minute / 60.0) * self.density;
        raw_words.floor() as usize
    }

    pub(crate) fn estimate_duration_ms(&self, word_count: usize) -> u64 {
        let seconds = word_count as f64 / self.words_per_minute * 60.0;
        (seconds * 1000.0) as u64
    }

    /// Fits already-grounded, whole sentences into the window's word budget
    /// and applies the ADR-128 filler guardrail. Returns empty when nothing
    /// fits, so the caller can keep the acoustic description instead.
    pub(crate) fn compose_sentences(&self, sentences: &[String], max_words: usize) -> String {
        let chunks: Vec<&str> = sentences.iter().map(String::as_str).collect();
        let text = self.fit_chunks_to_budget(&chunks, max_words);
        reject_banned_filler_for(text, lang::phrases(&self.language))
    }

    fn extract_context(&self, timeline: &TimelineOutput, gap: &VisualGap) -> GapContext {
        let mut context = GapContext::default();

        // The gap's own detected audio tags (from the `tag` pipeline stage)
        // are the primary grounding signal: they describe what is actually
        // audible during this exact span, which is what the narrator must
        // explain (German audio-description convention: answer "was ist
        // zu hören"). The neighbour loop below only collects strictly
        // before/after segments, so it skips the segment overlapping the
        // gap itself — without this explicit lookup its tags would never
        // be seen.
        if !gap.tags.is_empty() {
            context.self_tags = gap.tags.clone();
        } else if let Some(seg) = timeline
            .segments
            .iter()
            .find(|seg| seg.start_ms == gap.start_ms && seg.end_ms == gap.end_ms)
        {
            context.self_tags = seg.tags.clone();
        }

        for seg in &timeline.segments {
            if seg.end_ms <= gap.start_ms {
                context.before_tags.extend(seg.tags.clone());
                context.before_kind = Some(seg.kind.clone());
            } else if seg.start_ms >= gap.end_ms {
                context.after_tags.extend(seg.tags.clone());
                context.after_kind = Some(seg.kind.clone());
                break;
            }
        }

        context.trend = gap.trend;
        context.gap_duration_ms = gap.end_ms.saturating_sub(gap.start_ms);
        context.gap_reason.clone_from(&gap.reason);

        context
    }

    fn infer_emotion(&self, context: &GapContext) -> Emotion {
        let all_tags: Vec<&str> = context
            .self_tags
            .iter()
            .chain(context.before_tags.iter())
            .chain(context.after_tags.iter())
            .map(|s| s.as_str())
            .collect();

        if all_tags.iter().any(|t| *t == "impact_heavy") {
            return Emotion::Tense;
        }
        if all_tags.iter().any(|t| *t == "crowd_like") {
            return Emotion::Excited;
        }
        if all_tags.iter().any(|t| *t == "nature_like") {
            return Emotion::Joyful;
        }
        if all_tags.iter().any(|t| *t == "tonal" || *t == "music_like") {
            return Emotion::Mysterious;
        }
        if all_tags.iter().any(|t| *t == "machinery_like") {
            return Emotion::Neutral;
        }
        if all_tags.iter().any(|t| *t == "music_bed") {
            return Emotion::Mysterious;
        }
        if context.gap_duration_ms > 8000 {
            return Emotion::Mysterious;
        }

        Emotion::Neutral
    }

    /// Composes a grounded, present-tense description of what is audible
    /// during the gap instead of a content-free filler word (see German
    /// ARD/MDR audio-description guidelines: answer "was ist zu hören",
    /// present tense, objective, timed to the pause). Fully derived from
    /// input data — no randomness — so identical input yields identical
    /// output. Chunks are whole clauses so budget-fitting never truncates
    /// mid-sentence; the description must stand on its own whether or not
    /// a sound effect ends up mixed in underneath it.
    fn generate_text(&self, context: &GapContext, max_words: usize) -> String {
        let chunks = Self::build_chunks(context, lang::phrases(&self.language));
        self.fit_chunks_to_budget(&chunks, max_words)
    }

    fn build_chunks(context: &GapContext, p: &Phrases) -> Vec<&'static str> {
        let mut chunks = Vec::new();
        if let Some(clause) = Self::content_clause(context, p) {
            chunks.push(clause);
        }
        // Measured loudness development of this exact window; a second,
        // independent fact that keeps equal-tag windows from reading alike.
        let trend_clauses = match context.trend {
            Some(GapTrend::Rising) => p.trend_rising,
            Some(GapTrend::Falling) => p.trend_falling,
            None => &[],
        };
        if !chunks.is_empty() {
            if let Some(clause) = trend_clauses.get(context.variant % trend_clauses.len().max(1)) {
                chunks.push(clause);
            }
        }
        // Window tags already describe this stretch; the gap-level reason was
        // derived from the whole segment and would repeat on every window.
        if context.self_tags.is_empty() || chunks.is_empty() {
            if let Some(clause) = Self::reason_clause(context, p) {
                chunks.push(clause);
            }
        }
        if context.gap_duration_ms > 20_000 {
            chunks.push(p.long_passage);
        }
        if chunks.is_empty() {
            chunks.push(p.fallback);
        }
        chunks
    }

    /// Primary clause: what is actually audible. Priority order matches
    /// `infer_emotion` (impact dominates, then crowd/nature/tonal/
    /// machinery/music/ambience/speech-like). The gap's own tags are
    /// matched first; neighbouring segments' tags are only a fallback
    /// when the gap itself carries no known tag, so a loud neighbour can
    /// never drown out what the gap actually contains.
    fn content_clause(context: &GapContext, p: &Phrases) -> Option<&'static str> {
        let variant = context.variant;
        let first_clause_for = |tags: &[&str]| -> Option<&'static str> {
            p.tag_clauses
                .iter()
                .find(|(tag, _)| tags.iter().any(|t| t == tag))
                .and_then(|(_, clauses)| clauses.get(variant % clauses.len().max(1)).copied())
        };

        let own: Vec<&str> = context.self_tags.iter().map(String::as_str).collect();
        if let Some(clause) = first_clause_for(&own) {
            return Some(clause);
        }
        let neighbour: Vec<&str> = context
            .before_tags
            .iter()
            .chain(context.after_tags.iter())
            .map(String::as_str)
            .collect();
        first_clause_for(&neighbour)
    }

    /// Secondary clause from the structural gap reason, added only when it
    /// conveys information the content clause doesn't already cover.
    fn reason_clause(context: &GapContext, p: &Phrases) -> Option<&'static str> {
        let reason = context.gap_reason.as_str();
        if reason.contains("environment change") {
            Some(p.environment_change)
        } else if reason.contains("Ambiguous SFX") {
            Some(p.ambiguous_sfx)
        } else if reason.contains("dialogue blocks") {
            Some(p.dialogue_pause)
        } else {
            None
        }
    }

    /// Greedily includes whole clauses while staying within `max_words`.
    /// Clauses are never cut mid-sentence: when even the first clause
    /// exceeds the budget this returns empty and `generate` leaves the gap
    /// unnarrated. That is the only consistent resolution — a truncated
    /// fragment (`"Ein"`) describes nothing, and an over-budget sentence
    /// would overrun into surrounding dialogue (the assembler only absorbs
    /// +500 ms). Leaving an unnarratable pause untouched is standard
    /// audio-description practice; see the skill's budget rule and ADR-128
    /// rule 5. Real gaps are seconds long, so this path only triggers for
    /// synthetic edge cases, never production timelines.
    fn fit_chunks_to_budget(&self, chunks: &[&str], max_words: usize) -> String {
        let mut result = String::new();
        let mut word_count = 0usize;
        for (i, chunk) in chunks.iter().enumerate() {
            let chunk_words = chunk.split_whitespace().count();
            if i == 0 {
                if chunk_words > max_words {
                    return String::new();
                }
                result.push_str(chunk);
                word_count += chunk_words;
                continue;
            }
            if word_count + chunk_words > max_words {
                break;
            }
            result.push(' ');
            result.push_str(chunk);
            word_count += chunk_words;
        }
        result
    }
}

/// Phrases that describe nothing (see ADR-128, `plans/adr/0128-audio-
/// description-standards.md`). A German audio-description narrator must
/// name what is happening; these are the historical content-free filler
/// this repo regressed to once already. This runtime check makes that
/// regression structurally unrepeatable: even a future template, backend,
/// or hand-edit that reintroduces a bare filler phrase gets substituted
/// for the safe, still-grounded fallback clause instead of shipping.
#[cfg(test)]
fn reject_banned_filler(text: String) -> String {
    reject_banned_filler_for(text, lang::phrases("de"))
}

fn reject_banned_filler_for(text: String, p: &Phrases) -> String {
    if p.banned_filler.contains(&text.trim()) {
        tracing::warn!(
            rejected = %text,
            "narration text collapsed to banned filler; see ADR-128 (plans/adr/0128-audio-description-standards.md)"
        );
        return p.fallback.to_string();
    }
    text
}

#[derive(Debug, Default)]
pub(crate) struct GapContext {
    self_tags: Vec<String>,
    before_tags: Vec<String>,
    after_tags: Vec<String>,
    before_kind: Option<SegmentKind>,
    after_kind: Option<SegmentKind>,
    gap_duration_ms: u64,
    gap_reason: String,
    /// Rotates among equivalent clauses so consecutive narrations differ.
    variant: usize,
    trend: Option<GapTrend>,
}

#[cfg(test)]
mod llm_tests;
#[cfg(test)]
mod speakers_tests;

#[cfg(test)]
mod tests;
