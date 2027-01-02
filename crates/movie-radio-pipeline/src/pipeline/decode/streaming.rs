use anyhow::{bail, Context, Result};
use std::ffi::OsStr;
use std::io::{BufReader, ErrorKind, Read};
use std::path::Path;
use std::process::{Child, ChildStderr, Command, ExitStatus, Stdio};
use std::thread::{self, JoinHandle};

use movie_radio_types::TimelineError;

/// Bytes of ffmpeg diagnostics kept verbatim from the start of stderr.
///
/// Option and stream-selection failures ("Stream map '0:a:1' matches no
/// streams", "could not find codec parameters") are reported before decoding
/// starts, so they land in this excerpt.
const STDERR_HEAD_BYTES: usize = 4 * 1024;

/// Bytes of ffmpeg diagnostics kept verbatim from the end of stderr.
///
/// Failures that surface mid-stream are reported just before the decoder
/// exits, so the tail explains them.
const STDERR_TAIL_BYTES: usize = 4 * 1024;

/// A bounded, human-readable excerpt of a child's stderr plus the byte count it
/// actually produced, so a decoder that floods diagnostics cannot grow memory
/// and a truncated message still says how much was dropped.
#[derive(Debug, Default)]
struct Diagnostics {
    head: Vec<u8>,
    tail: Vec<u8>,
    total_bytes: u64,
}

impl Diagnostics {
    fn push(&mut self, bytes: &[u8]) {
        self.total_bytes += bytes.len() as u64;

        let head_room = STDERR_HEAD_BYTES.saturating_sub(self.head.len());
        let (into_head, overflow) = bytes.split_at(head_room.min(bytes.len()));
        self.head.extend_from_slice(into_head);

        if !overflow.is_empty() {
            self.tail.extend_from_slice(overflow);
            let excess = self.tail.len().saturating_sub(STDERR_TAIL_BYTES);
            if excess > 0 {
                self.tail.drain(..excess);
            }
        }
    }

    fn to_message(&self) -> String {
        let mut message = String::from_utf8_lossy(&self.head).into_owned();
        let kept = (self.head.len() + self.tail.len()) as u64;
        let elided = self.total_bytes.saturating_sub(kept);
        if elided > 0 {
            message.push_str(&format!("\n... [{elided} bytes elided] ...\n"));
        }
        message.push_str(&String::from_utf8_lossy(&self.tail));
        message
    }
}

/// Consumes `stderr` on its own thread so a decoder that writes more
/// diagnostics than a pipe buffer holds can never block on a parent that is
/// busy reading PCM. The excerpt is returned once the pipe reaches EOF.
fn drain_stderr(stderr: ChildStderr) -> std::io::Result<JoinHandle<Diagnostics>> {
    thread::Builder::new()
        .name("ffmpeg-stderr".to_string())
        .spawn(move || {
            let mut reader = BufReader::new(stderr);
            let mut diagnostics = Diagnostics::default();
            let mut buf = [0u8; 8 * 1024];
            loop {
                match reader.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => diagnostics.push(&buf[..n]),
                    Err(err) if err.kind() == ErrorKind::Interrupted => continue,
                    // A dead decoder is reported through its exit status; keep
                    // the diagnostics captured so far instead of masking it.
                    Err(_) => break,
                }
            }
            diagnostics
        })
}

/// Terminates (unless `graceful`) and reaps `child`, then finishes the
/// diagnostics reader.
///
/// The reader is joined only after `wait` returns: the pipe reaches EOF when
/// the child's handle is closed, so joining first would wait on ourselves.
fn shutdown(
    child: &mut Child,
    graceful: bool,
    drain: Option<JoinHandle<Diagnostics>>,
) -> (Option<ExitStatus>, Diagnostics) {
    if !graceful {
        // A child that already exited reports an error here; the exit status
        // below is what the caller acts on.
        let _ = child.kill();
    }
    let status = child.wait().ok();
    let diagnostics = match drain {
        Some(handle) => handle.join().unwrap_or_default(),
        None => Diagnostics::default(),
    };
    (status, diagnostics)
}

fn ffmpeg_command(
    program: &OsStr,
    path: &Path,
    target_sample_rate: u32,
    audio_track: Option<usize>,
) -> Command {
    let mut command = Command::new(program);
    command
        .arg("-nostdin")
        .arg("-protocol_whitelist")
        .arg("file,pipe,fd")
        .args(["-hide_banner", "-loglevel", "error"])
        .arg("-i")
        .arg(path);
    if let Some(track) = audio_track {
        command.arg("-map").arg(format!("0:a:{track}"));
    }
    command
        .args([
            "-vn",
            "-ac",
            "1",
            "-ar",
            &target_sample_rate.to_string(),
            "-f",
            "s16le",
            "-",
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    command
}

fn decode_failure(
    status: Option<ExitStatus>,
    diagnostics: &Diagnostics,
    audio_track: Option<usize>,
) -> anyhow::Error {
    let message = diagnostics.to_message();
    let detail = if message.trim().is_empty() {
        match status {
            Some(status) => format!("ffmpeg failed to decode audio (exit status: {status})"),
            None => "ffmpeg failed to decode audio".to_string(),
        }
    } else {
        message
    };
    if let Some(track) = audio_track {
        return TimelineError::Decode(format!(
            "audio track {track} is unavailable or unsupported by ffmpeg: {}",
            detail.trim()
        ))
        .into();
    }
    TimelineError::Decode(detail).into()
}

pub fn stream_ffmpeg_chunks<F>(
    path: &Path,
    target_sample_rate: u32,
    chunk_duration_sec: u64,
    callback: F,
) -> Result<()>
where
    F: FnMut(&[f32], usize) -> Result<()>,
{
    stream_ffmpeg_chunks_with_program_tracked(
        OsStr::new("ffmpeg"),
        path,
        target_sample_rate,
        chunk_duration_sec,
        None,
        callback,
    )
}

/// [`stream_ffmpeg_chunks`] with an explicit zero-based audio ordinal.
pub fn stream_ffmpeg_chunks_tracked<F>(
    path: &Path,
    target_sample_rate: u32,
    chunk_duration_sec: u64,
    audio_track: Option<usize>,
    callback: F,
) -> Result<()>
where
    F: FnMut(&[f32], usize) -> Result<()>,
{
    stream_ffmpeg_chunks_with_program_tracked(
        OsStr::new("ffmpeg"),
        path,
        target_sample_rate,
        chunk_duration_sec,
        audio_track,
        callback,
    )
}

/// [`stream_ffmpeg_chunks`] against an explicit decoder binary.
///
/// Crate-visible so tests can drive a fake decoder that floods stderr, fails
/// partway through, or ignores cancellation.
pub(super) fn stream_ffmpeg_chunks_with_program<F>(
    program: &OsStr,
    path: &Path,
    target_sample_rate: u32,
    chunk_duration_sec: u64,
    mut callback: F,
) -> Result<()>
where
    F: FnMut(&[f32], usize) -> Result<()>,
{
    stream_ffmpeg_chunks_with_program_tracked(
        program,
        path,
        target_sample_rate,
        chunk_duration_sec,
        None,
        callback,
    )
}

pub(super) fn stream_ffmpeg_chunks_with_program_tracked<F>(
    program: &OsStr,
    path: &Path,
    target_sample_rate: u32,
    chunk_duration_sec: u64,
    audio_track: Option<usize>,
    mut callback: F,
) -> Result<()>
where
    F: FnMut(&[f32], usize) -> Result<()>,
{
    let target_samples_per_chunk = (chunk_duration_sec * target_sample_rate as u64) as usize;
    if target_samples_per_chunk == 0 {
        bail!(TimelineError::Decode(
            "Chunk duration must be > 0".to_string()
        ));
    }

    let mut child = ffmpeg_command(program, path, target_sample_rate, audio_track)
        .spawn()
        .context("failed to spawn ffmpeg for streaming")?;

    let stdout = child.stdout.take();
    let mut stdout = match stdout {
        Some(stdout) => stdout,
        None => {
            shutdown(&mut child, false, None);
            bail!(TimelineError::Decode(
                "failed to open ffmpeg stdout".to_string()
            ));
        }
    };

    // Started before the first PCM read: a decoder that fills the stderr pipe
    // would otherwise block forever while we wait for stdout bytes.
    let mut drain = match child.stderr.take() {
        None => None,
        Some(stderr) => match drain_stderr(stderr) {
            Ok(handle) => Some(handle),
            Err(err) => {
                shutdown(&mut child, false, None);
                return Err(
                    anyhow::Error::new(err).context("failed to start the ffmpeg stderr reader")
                );
            }
        },
    };

    let bytes_per_sample = 2;
    let target_bytes = target_samples_per_chunk * bytes_per_sample;
    let mut byte_buf = vec![0u8; target_bytes];
    let mut chunk_idx = 0;
    let mut total_samples_emitted = 0usize;

    let read_result = (|| -> Result<()> {
        loop {
            let mut read_bytes = 0;
            while read_bytes < target_bytes {
                match stdout.read(&mut byte_buf[read_bytes..]) {
                    Ok(0) => break, // EOF
                    Ok(n) => read_bytes += n,
                    Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                    Err(e) => return Err(e.into()),
                }
            }

            if read_bytes == 0 {
                break;
            }

            let num_samples = read_bytes / 2;
            let mut samples = Vec::with_capacity(num_samples);
            for chunk in byte_buf[..read_bytes].as_chunks::<2>().0 {
                let s = i16::from_le_bytes([chunk[0], chunk[1]]) as f32 / i16::MAX as f32;
                samples.push(s);
            }

            if !samples.is_empty() {
                total_samples_emitted += samples.len();
                callback(&samples, chunk_idx)?;
                chunk_idx += 1;
            }

            if read_bytes < target_bytes {
                break; // EOF reached
            }
        }
        Ok(())
    })();

    let (status, diagnostics) = match read_result {
        Ok(()) => shutdown(&mut child, true, drain.take()),
        Err(err) => {
            // The callback rejected a chunk or stdout broke: the decoder must
            // not be left writing PCM into a pipe nobody drains.
            shutdown(&mut child, false, drain.take());
            return Err(err);
        }
    };

    if !status.is_some_and(|status| status.success()) {
        return Err(decode_failure(status, &diagnostics, audio_track));
    }

    if total_samples_emitted == 0 {
        return Err(TimelineError::EmptyAudio.into());
    }

    Ok(())
}
