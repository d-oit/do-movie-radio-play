//! Decoded source audio kept on disk instead of in memory (#418).

use anyhow::{Context, Result};
use movie_radio_verification::{RawF32Source, SampleSource};
use std::io::Write;
use std::path::Path;

/// Mono `f32` samples spooled to a temporary file and read back by window.
/// The file is removed when this value drops.
pub struct OriginalAudio {
    file: tempfile::NamedTempFile,
    source: RawF32Source,
}

impl OriginalAudio {
    /// Decodes `media` to a spool file chunk by chunk.
    pub fn decode(media: &Path, sample_rate: u32) -> Result<Self> {
        Self::decode_with_track(media, sample_rate, None)
    }

    /// Decodes `media` with an explicit zero-based audio ordinal.
    pub fn decode_with_track(
        media: &Path,
        sample_rate: u32,
        audio_track: Option<usize>,
    ) -> Result<Self> {
        let file = tempfile::NamedTempFile::new().context("create decoded audio file")?;
        movie_radio_pipeline::pipeline::decode::decode_audio_to_raw_f32_tracked(
            media,
            sample_rate,
            file.path(),
            audio_track,
        )?;
        Self::from_file(file)
    }

    pub fn from_samples(samples: &[f32]) -> Result<Self> {
        let mut file = tempfile::NamedTempFile::new().context("create decoded audio file")?;
        let mut bytes = Vec::with_capacity(samples.len().min(1 << 20) * 4);
        for block in samples.chunks(1 << 20) {
            bytes.clear();
            for sample in block {
                bytes.extend_from_slice(&sample.to_le_bytes());
            }
            file.write_all(&bytes)?;
        }
        file.flush()?;
        Self::from_file(file)
    }

    fn from_file(file: tempfile::NamedTempFile) -> Result<Self> {
        let source = RawF32Source::open(file.path())?;
        Ok(Self { file, source })
    }

    /// Spools a WAV artifact to disk without loading it whole; returns the
    /// audio and the WAV's sample rate.
    pub fn from_wav(path: &Path) -> Result<(Self, u32)> {
        let (file, sample_rate) = spool_wav(path)?;
        Ok((Self::from_file(file)?, sample_rate))
    }

    pub fn path(&self) -> &Path {
        self.file.path()
    }

    pub fn len(&self) -> usize {
        self.source.len()
    }

    pub fn is_empty(&self) -> bool {
        self.source.is_empty()
    }
}

impl SampleSource for OriginalAudio {
    fn len(&self) -> usize {
        self.source.len()
    }

    fn read_window(&self, start: usize, end: usize, out: &mut Vec<f32>) -> Result<()> {
        self.source.read_window(start, end, out)
    }
}

/// Streams an integer or float WAV into a temp file of mono-interleaved
/// little-endian `f32` samples, scaled like a full `read_wav`.
pub(crate) fn spool_wav(path: &Path) -> Result<(tempfile::NamedTempFile, u32)> {
    const BLOCK: usize = 1 << 18;
    let mut reader =
        hound::WavReader::open(path).with_context(|| format!("cannot open {}", path.display()))?;
    let spec = reader.spec();
    let mut file = tempfile::NamedTempFile::new().context("create spool file")?;
    let mut bytes = Vec::with_capacity(BLOCK * 4);
    let mut flush = |bytes: &mut Vec<u8>| -> Result<()> {
        file.write_all(bytes)?;
        bytes.clear();
        Ok(())
    };
    match spec.sample_format {
        hound::SampleFormat::Int => {
            let scale = (1_i64 << (spec.bits_per_sample - 1)) as f32;
            for sample in reader.samples::<i32>() {
                bytes.extend_from_slice(&(sample? as f32 / scale).to_le_bytes());
                if bytes.len() >= BLOCK * 4 {
                    flush(&mut bytes)?;
                }
            }
        }
        hound::SampleFormat::Float => {
            for sample in reader.samples::<f32>() {
                bytes.extend_from_slice(&sample?.to_le_bytes());
                if bytes.len() >= BLOCK * 4 {
                    flush(&mut bytes)?;
                }
            }
        }
    }
    flush(&mut bytes)?;
    file.flush()?;
    Ok((file, spec.sample_rate))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_round_trip_and_clamp() {
        let samples: Vec<f32> = (0..100).map(|i| i as f32 / 100.0).collect();
        let audio = OriginalAudio::from_samples(&samples).expect("spool");
        assert_eq!(audio.len(), 100);
        let mut out = Vec::new();
        audio.read_window(10, 20, &mut out).expect("window");
        assert_eq!(out, samples[10..20]);
        audio.read_window(90, 500, &mut out).expect("clamped");
        assert_eq!(out, samples[90..]);
    }

    #[test]
    fn wav_spool_matches_full_read() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("x.wav");
        let spec = hound::WavSpec {
            channels: 1,
            sample_rate: 8000,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        let mut writer = hound::WavWriter::create(&path, spec).expect("wav");
        let ints: Vec<i16> = (0..1000).map(|i| (i * 31 - 15000) as i16).collect();
        for s in &ints {
            writer.write_sample(*s).expect("sample");
        }
        writer.finalize().expect("finalize");
        let (audio, rate) = OriginalAudio::from_wav(&path).expect("spool");
        assert_eq!(rate, 8000);
        let expected: Vec<f32> = ints.iter().map(|&v| v as f32 / 32768.0).collect();
        let mut out = Vec::new();
        audio.read_window(0, audio.len(), &mut out).expect("read");
        assert_eq!(out, expected);
    }
}
