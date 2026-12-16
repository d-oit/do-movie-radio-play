//! File-backed storage for narration clips.
//!
//! Synthesized clips are spooled as raw little-endian `f32` while a run is
//! active, so `PipelineContext::narration_audio` does not retain every sample
//! in memory. Checkpoint WAVs are written from the spool, and resumed runs
//! keep the checkpoint WAV path as the narration source.

use anyhow::{bail, Context, Result};
use std::fs;
use std::io::{BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum NarrationSourceKind {
    RawF32,
    Wav,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct NarrationSource {
    pub path: PathBuf,
    pub kind: NarrationSourceKind,
    pub len_samples: usize,
}

pub(crate) fn write_raw_f32(path: &Path, samples: &[f32]) -> Result<()> {
    let file = fs::File::create(path)
        .with_context(|| format!("cannot create narration spool {}", path.display()))?;
    let mut writer = BufWriter::new(file);
    let mut bytes = Vec::with_capacity(16 * 1024);
    for chunk in samples.chunks(4096) {
        bytes.clear();
        for sample in chunk {
            bytes.extend_from_slice(&sample.to_le_bytes());
        }
        writer
            .write_all(&bytes)
            .with_context(|| format!("cannot write narration spool {}", path.display()))?;
    }
    writer
        .flush()
        .with_context(|| format!("cannot flush narration spool {}", path.display()))
}

pub(crate) fn read_raw_f32(path: &Path) -> Result<Vec<f32>> {
    let mut file = fs::File::open(path)
        .with_context(|| format!("cannot open narration spool {}", path.display()))?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)
        .with_context(|| format!("cannot read narration spool {}", path.display()))?;
    decode_f32(&bytes, path)
}

pub(crate) fn read_raw_f32_window(
    path: &Path,
    offset: usize,
    len: usize,
    out: &mut Vec<f32>,
    scratch: &mut Vec<u8>,
) -> Result<()> {
    let mut file = fs::File::open(path)
        .with_context(|| format!("cannot open narration spool {}", path.display()))?;
    let byte_offset = offset
        .checked_mul(4)
        .context("narration spool window offset overflow")?;
    file.seek(SeekFrom::Start(byte_offset as u64))
        .with_context(|| format!("cannot seek narration spool {}", path.display()))?;
    let byte_len = len
        .checked_mul(4)
        .context("narration spool window length overflow")?;
    scratch.clear();
    scratch.resize(byte_len, 0);
    file.read_exact(scratch)
        .with_context(|| format!("cannot read narration spool window {}", path.display()))?;
    out.clear();
    out.extend(
        scratch
            .as_chunks::<4>()
            .0
            .iter()
            .map(|chunk| f32::from_le_bytes(*chunk)),
    );
    Ok(())
}

fn decode_f32(bytes: &[u8], path: &Path) -> Result<Vec<f32>> {
    if !bytes.len().is_multiple_of(4) {
        bail!(
            "narration spool {} has a partial f32 sample ({} bytes)",
            path.display(),
            bytes.len()
        );
    }
    Ok(bytes
        .as_chunks::<4>()
        .0
        .iter()
        .map(|chunk| f32::from_le_bytes(*chunk))
        .collect())
}

pub(crate) fn read_wav_mono_f32(path: &Path) -> Result<(Vec<f32>, u32)> {
    let mut reader =
        hound::WavReader::open(path).with_context(|| format!("cannot open {}", path.display()))?;
    let spec = reader.spec();
    let samples: Vec<f32> = match spec.sample_format {
        hound::SampleFormat::Int => {
            let scale = (1_i64 << (spec.bits_per_sample - 1)) as f32;
            reader
                .samples::<i32>()
                .map(|s| s.map(|v| v as f32 / scale))
                .collect::<std::result::Result<_, _>>()?
        }
        hound::SampleFormat::Float => reader
            .samples::<f32>()
            .collect::<std::result::Result<_, _>>()?,
    };
    Ok((samples, spec.sample_rate))
}

pub(crate) fn wav_info(path: &Path) -> Result<(usize, u32)> {
    let reader =
        hound::WavReader::open(path).with_context(|| format!("cannot open {}", path.display()))?;
    let spec = reader.spec();
    Ok((reader.len() as usize, spec.sample_rate))
}

pub(crate) fn read_source(source: &NarrationSource) -> Result<Vec<f32>> {
    match source.kind {
        NarrationSourceKind::RawF32 => read_raw_f32(&source.path),
        NarrationSourceKind::Wav => read_wav_mono_f32(&source.path).map(|(samples, _)| samples),
    }
}
