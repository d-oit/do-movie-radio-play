//! File-backed narration clips and spooling for streaming assembly (#524).

use anyhow::{bail, Result};
use std::path::Path;

use crate::assemble::{NarrationSegment, RadioPlayAssembler};
use crate::narrate::NarrationScript;
use crate::narration_store::{read_source, write_raw_f32, NarrationSource};

/// Exposes a narration clip's span and samples so streaming assembly can read
/// both in-memory and file-backed clips through one interface.
pub trait NarrationClip {
    fn span_start(&self) -> usize;
    fn span_end(&self) -> usize;
    fn clip_len(&self) -> usize;
    fn read_clip(
        &self,
        offset: usize,
        len: usize,
        out: &mut Vec<f32>,
        scratch: &mut Vec<u8>,
    ) -> Result<()>;
}

impl NarrationClip for NarrationSegment {
    fn span_start(&self) -> usize {
        self.start_sample
    }

    fn span_end(&self) -> usize {
        self.end_sample
    }

    fn clip_len(&self) -> usize {
        self.samples.len()
    }

    fn read_clip(
        &self,
        offset: usize,
        len: usize,
        out: &mut Vec<f32>,
        _scratch: &mut Vec<u8>,
    ) -> Result<()> {
        let Some(slice) = offset
            .checked_add(len)
            .and_then(|end| self.samples.get(offset..end))
        else {
            bail!(
                "narration window {}..{} is out of bounds for {} samples",
                offset,
                offset.saturating_add(len),
                self.samples.len()
            );
        };
        out.clear();
        out.extend_from_slice(slice);
        Ok(())
    }
}

/// A narration clip whose samples are spooled to a raw little-endian `f32`
/// file, so streaming assembly does not keep every clip in memory.
#[derive(Debug, Clone)]
pub(crate) struct SpooledNarration {
    start_sample: usize,
    end_sample: usize,
    len_samples: usize,
    path: std::path::PathBuf,
}

impl NarrationClip for SpooledNarration {
    fn span_start(&self) -> usize {
        self.start_sample
    }

    fn span_end(&self) -> usize {
        self.end_sample
    }

    fn clip_len(&self) -> usize {
        self.len_samples
    }

    fn read_clip(
        &self,
        offset: usize,
        len: usize,
        out: &mut Vec<f32>,
        scratch: &mut Vec<u8>,
    ) -> Result<()> {
        let Some(end) = offset.checked_add(len) else {
            bail!("spooled narration window overflow");
        };
        if end > self.len_samples {
            bail!(
                "spooled narration window {}..{} exceeds {} samples",
                offset,
                end,
                self.len_samples
            );
        }
        crate::narration_store::read_raw_f32_window(&self.path, offset, len, out, scratch)
    }
}

impl RadioPlayAssembler {
    /// Builds narration segments one clip at a time and writes each processed
    /// clip to a raw-f32 spool file, releasing the clip's samples immediately.
    /// File-backed sources are read one clip at a time; in-memory clips are
    /// moved out of `narration_audio` so the context stops holding them.
    pub(crate) fn spool_narration_segments(
        &self,
        scripts: &[NarrationScript],
        narration_audio: &mut [Option<movie_radio_voice::AudioOutput>],
        narration_sources: &[Option<NarrationSource>],
        spool_dir: &Path,
    ) -> Result<Vec<SpooledNarration>> {
        let mut order: Vec<usize> = scripts
            .iter()
            .zip(narration_audio.iter())
            .enumerate()
            .filter_map(|(i, (_, audio))| audio.as_ref().map(|_| i))
            .collect();
        order.sort_by_key(|i| scripts[*i].gap_start_ms);

        let mut segments = Vec::with_capacity(order.len());
        for (pos, &index) in order.iter().enumerate() {
            let next_gap_start_ms = order
                .get(pos + 1)
                .and_then(|next| scripts.get(*next))
                .map(|next| next.gap_start_ms);
            let source = narration_sources.get(index).and_then(Option::as_ref);
            let samples = match source {
                Some(source) => read_source(source)?,
                None => narration_audio
                    .get_mut(index)
                    .and_then(Option::as_mut)
                    .map(|audio| std::mem::take(&mut audio.samples))
                    .unwrap_or_default(),
            };
            let segment =
                self.narration_to_segment_owned(&scripts[index], samples, next_gap_start_ms);
            let len_samples = segment.samples.len();
            let path = spool_dir.join(format!("narration_{index:04}.f32"));
            write_raw_f32(&path, &segment.samples)?;
            segments.push(SpooledNarration {
                start_sample: segment.start_sample,
                end_sample: segment.end_sample,
                len_samples,
                path,
            });
        }
        Ok(segments)
    }
}
