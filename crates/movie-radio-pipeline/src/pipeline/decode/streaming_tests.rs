//! Process-level tests for [`super::streaming`] (#550).
//!
//! A fake decoder stands in for ffmpeg so the pipe behaviour can be driven
//! deterministically: floods of diagnostics, failures partway through, and a
//! decoder that ignores cancellation.
#![cfg(unix)]

use super::streaming;
use std::ffi::OsStr;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

const RATE: u32 = 16_000;
const CHUNK_SEC: u64 = 1;
/// 1 s of 16 kHz mono `s16le`.
const CHUNK_BYTES: usize = 32_000;
/// A decoder blocked on a pipe never finishes, so every run is bounded here
/// instead of hanging CI until the job timeout.
const WATCHDOG: Duration = Duration::from_secs(30);

fn fake_decoder(dir: &Path, body: &str) -> PathBuf {
    let path = dir.join("fake-ffmpeg");
    fs::write(&path, body).unwrap();
    let mut perms = fs::metadata(&path).unwrap().permissions();
    perms.set_mode(0o755);
    fs::set_permissions(&path, perms).unwrap();
    path
}

fn empty_media(dir: &Path) -> PathBuf {
    let media = dir.join("media.mkv");
    fs::write(&media, b"").unwrap();
    media
}

fn run_with_watchdog<T, F>(what: &str, work: F) -> T
where
    F: FnOnce() -> T + Send + 'static,
    T: Send + 'static,
{
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let _ = tx.send(work());
    });
    match rx.recv_timeout(WATCHDOG) {
        Ok(value) => value,
        Err(_) => {
            panic!("{what} did not finish within {WATCHDOG:?}: decoder blocked on a full pipe")
        }
    }
}

/// True while `pid` still exists.
///
/// `/proc` answers this directly on Linux. Elsewhere it falls back to
/// `kill -0`, which performs the existence and permission checks without
/// sending a signal, so the reap assertion cannot pass vacuously on macOS or
/// BSD. `libc` is not an option here: the workspace forbids `unsafe_code`.
fn process_alive(pid: u32) -> bool {
    if Path::new("/proc/self").exists() {
        return Path::new(&format!("/proc/{pid}")).exists();
    }
    process_alive_via_kill(pid)
}

/// `kill -0` performs the existence check without sending a signal.
fn process_alive_via_kill(pid: u32) -> bool {
    Command::new("kill")
        .arg("-0")
        .arg(pid.to_string())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}

/// `ETXTBSY`: a script written moments ago can be exec'd while another thread
/// of this test binary is between `fork` and `exec` holding its write
/// descriptor, which makes the kernel refuse the exec.
const EXECUTABLE_FILE_BUSY: i32 = 26;

fn is_executable_file_busy(err: &anyhow::Error) -> bool {
    err.chain().any(|cause| {
        cause
            .downcast_ref::<std::io::Error>()
            .and_then(std::io::Error::raw_os_error)
            == Some(EXECUTABLE_FILE_BUSY)
    })
}

/// Runs the decoder, retrying only the spawn-side `ETXTBSY` race. A retry is
/// safe because that failure happens before any chunk reaches `callback`.
fn stream_with_retry<F>(program: &Path, media: &Path, callback: &mut F) -> anyhow::Result<()>
where
    F: FnMut(&[f32], usize) -> anyhow::Result<()>,
{
    const ATTEMPTS: usize = 20;
    let mut attempt = 0;
    loop {
        let result = streaming::stream_ffmpeg_chunks_with_program(
            program.as_os_str(),
            media,
            RATE,
            CHUNK_SEC,
            &mut *callback,
        );
        match result {
            Err(err) if attempt < ATTEMPTS && is_executable_file_busy(&err) => {
                attempt += 1;
                thread::sleep(Duration::from_millis(10 * attempt as u64));
            }
            result => return result,
        }
    }
}

/// Renders the whole `anyhow` chain, so a failure names the OS error instead
/// of only the outermost context.
fn chain(err: anyhow::Error) -> String {
    format!("{err:#}")
}

/// 1 MiB of diagnostics before the first PCM byte and again between chunks.
/// The head flood is what deadlocks a parent that only reads stderr after
/// `wait()`, because the child blocks once the pipe buffer is full.
const FLOODED_DECODER: &str = r#"#!/bin/sh
dd if=/dev/zero bs=1024 count=1024 2>/dev/null | tr '\000' 'e' 1>&2
dd if=/dev/zero bs=32000 count=1 2>/dev/null | tr '\000' '\020'
dd if=/dev/zero bs=1024 count=1024 2>/dev/null | tr '\000' 'f' 1>&2
dd if=/dev/zero bs=32000 count=1 2>/dev/null | tr '\000' '\040'
exit 0
"#;

#[test]
fn decodes_while_decoder_floods_stderr_before_and_between_chunks() {
    let dir = tempfile::tempdir().unwrap();
    let script = fake_decoder(dir.path(), FLOODED_DECODER);
    let media = empty_media(dir.path());

    let (result, chunks) = run_with_watchdog("flooded decode", move || {
        let mut chunks: Vec<(usize, Vec<f32>)> = Vec::new();
        let result = stream_with_retry(&script, &media, &mut |samples, idx| {
            chunks.push((idx, samples.to_vec()));
            Ok(())
        });
        (result.map_err(chain), chunks)
    });

    result.expect("decode must succeed while diagnostics are drained");
    assert_eq!(chunks.len(), 2, "expected two 1 s chunks");
    assert_eq!(chunks[0].0, 0);
    assert_eq!(chunks[1].0, 1);

    // 0x10 0x10 -> 4112, 0x20 0x20 -> 8224: distinct constants prove the
    // samples kept their order and their chunk indices despite the floods.
    for (expected_raw, (_, samples)) in [(0x1010u16, &chunks[0]), (0x2020, &chunks[1])] {
        assert_eq!(samples.len(), CHUNK_BYTES / 2);
        let expected = expected_raw as f32 / i16::MAX as f32;
        for (idx, &sample) in samples.iter().enumerate() {
            assert!(
                (sample - expected).abs() < 1e-6,
                "chunk sample {idx} was {sample}, expected {expected}"
            );
        }
    }
}

#[test]
fn failure_keeps_bounded_excerpt_of_flooded_diagnostics() {
    let dir = tempfile::tempdir().unwrap();
    let script = fake_decoder(
        dir.path(),
        r#"#!/bin/sh
printf '%s\n' "Stream map '0:a:1' matches no streams" 1>&2
dd if=/dev/zero bs=1024 count=1024 2>/dev/null | tr '\000' 'x' 1>&2
printf '%s\n' 'fatal: decoder exploded' 1>&2
dd if=/dev/zero bs=32000 count=1 2>/dev/null
exit 3
"#,
    );
    let media = empty_media(dir.path());

    let message = run_with_watchdog("failing decode", move || {
        stream_with_retry(&script, &media, &mut |_, _| Ok(()))
            .map_err(chain)
            .expect_err("a nonzero exit must fail the decode")
    });

    assert!(message.contains("decode failure"), "got: {message}");
    // The early diagnostics keep the existing stream-selection match working.
    assert!(
        message.contains("Stream map '0:a:1' matches no streams"),
        "head excerpt lost: {message}"
    );
    // The last line is what explains a mid-stream failure.
    assert!(
        message.contains("fatal: decoder exploded"),
        "tail excerpt lost: {message}"
    );
    assert!(message.contains("bytes elided"), "got: {message}");
    assert!(
        message.len() < 16 * 1024,
        "diagnostics must stay bounded, got {} bytes",
        message.len()
    );
}

#[test]
fn callback_error_is_preserved_and_decoder_is_reaped() {
    let dir = tempfile::tempdir().unwrap();
    let pid_path = dir.path().join("decoder.pid");
    let script = fake_decoder(
        dir.path(),
        &format!(
            r#"#!/bin/sh
printf '%s' "$$" > '{}'
dd if=/dev/zero bs={CHUNK_BYTES} count=1 2>/dev/null
while :; do
  dd if=/dev/zero bs=8000 count=1 2>/dev/null
  sleep 0.05
done
"#,
            pid_path.display()
        ),
    );
    let media = empty_media(dir.path());

    let (error, calls) = run_with_watchdog("cancelled decode", move || {
        let mut calls = 0;
        let error = stream_with_retry(&script, &media, &mut |_, _| {
            calls += 1;
            anyhow::bail!("callback rejected chunk {}", calls - 1)
        })
        .map_err(chain)
        .expect_err("the callback error must abort the decode");
        (error, calls)
    });

    assert_eq!(calls, 1, "the decode must stop at the rejected chunk");
    assert!(
        error.contains("callback rejected chunk 0"),
        "the callback error must be preserved, got: {error}"
    );

    let pid: u32 = fs::read_to_string(&pid_path)
        .expect("the fake decoder should record its pid")
        .trim()
        .parse()
        .unwrap();
    assert!(
        !process_alive(pid),
        "decoder {pid} still running after the callback error"
    );
}

#[test]
fn empty_decoder_output_still_reports_empty_audio() {
    let dir = tempfile::tempdir().unwrap();
    let script = fake_decoder(dir.path(), "#!/bin/sh\nexit 0\n");
    let media = empty_media(dir.path());

    let message = run_with_watchdog("empty decode", move || {
        stream_with_retry(&script, &media, &mut |_, _| Ok(()))
            .map_err(chain)
            .expect_err("no PCM must report empty audio")
    });

    assert!(
        message.contains("no decodable audio stream found"),
        "got: {message}"
    );
}

#[test]
fn process_alive_distinguishes_running_from_reaped_on_every_probe() {
    // Both probes: `/proc` where it exists, and the `kill -0` fallback that
    // macOS and BSD rely on, so neither can answer "gone" for a live pid and
    // leave the reap assertion vacuous.
    assert_liveness_probe("/proc", process_alive);
    assert_liveness_probe("kill -0", process_alive_via_kill);
}

fn assert_liveness_probe(label: &str, probe: fn(u32) -> bool) {
    let mut child = Command::new("true")
        .spawn()
        .expect("spawn a short-lived child");
    let pid = child.id();
    assert!(probe(pid), "{label} must report a running child as alive");
    child.wait().expect("reap the child");
    assert!(!probe(pid), "{label} must report a reaped child as gone");
}

#[test]
fn exec_busy_detection_matches_only_text_file_busy() {
    let busy = anyhow::Error::new(std::io::Error::from_raw_os_error(EXECUTABLE_FILE_BUSY))
        .context("failed to spawn ffmpeg for streaming");
    assert!(
        is_executable_file_busy(&busy),
        "retry must trigger on the exec race"
    );

    let missing = anyhow::Error::new(std::io::Error::from_raw_os_error(2))
        .context("failed to spawn ffmpeg for streaming");
    assert!(
        !is_executable_file_busy(&missing),
        "a missing decoder must fail instead of retrying"
    );
}

#[test]
fn zero_chunk_duration_fails_before_spawning() {
    let error = streaming::stream_ffmpeg_chunks_with_program(
        OsStr::new("decoder-that-does-not-exist"),
        Path::new("media.mkv"),
        RATE,
        0,
        |_, _| Ok(()),
    )
    .map_err(chain)
    .expect_err("a zero chunk duration must be rejected");

    assert!(error.contains("Chunk duration must be > 0"), "got: {error}");
}
