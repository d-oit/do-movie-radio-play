//! `produce --dry-run` reports default versus content-verified input I/O
//! without writing run files.

use assert_cmd::Command;
use std::path::Path;

fn write_fixture(path: &Path) -> u64 {
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: 16_000,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut writer = hound::WavWriter::create(path, spec).expect("create wav");
    for i in 0..16_000 {
        let sample = (i as f32 * 440.0 * std::f32::consts::TAU / 16_000.0).sin() * 0.2;
        writer
            .write_sample((sample * i16::MAX as f32) as i16)
            .expect("write sample");
    }
    writer.finalize().expect("finalize wav");
    std::fs::metadata(path).expect("metadata").len()
}

fn dry_run(input: &Path, output: &Path, verify: bool) -> String {
    let mut command = Command::cargo_bin("timeline").expect("binary");
    command.env("RUST_LOG", "error").args([
        "produce",
        "--input",
        input.to_str().expect("input path"),
        "--output",
        output.to_str().expect("output path"),
        "--no-auto-cues",
        "--dry-run",
    ]);
    if verify {
        command.arg("--verify-input-content");
    }
    let output = command.output().expect("run dry run");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).to_string()
}

#[test]
fn dry_run_reports_bytes_read_for_both_modes_without_mutations() {
    let dir = tempfile::tempdir().expect("tempdir");
    let input = dir.path().join("movie.wav");
    let size = write_fixture(&input);
    let output = dir.path().join("out").join("deliverable.wav");
    let run_dir = output
        .parent()
        .expect("output parent")
        .join("produce_deliverable");

    let default_text = dry_run(&input, &output, false);
    assert!(
        default_text.contains("input check:  metadata (0 media bytes streamed"),
        "{default_text}"
    );
    assert!(
        !run_dir.exists(),
        "default dry run must not create the run dir"
    );
    assert!(!output.exists(), "dry run must not write the deliverable");

    let verified_text = dry_run(&input, &output, true);
    assert!(
        verified_text.contains(&format!("content (streamed {size} bytes once")),
        "{verified_text}"
    );
    assert!(
        !run_dir.exists(),
        "verified dry run must not create the run dir"
    );
    assert!(
        !output.exists(),
        "verified dry run must not write the deliverable"
    );
}
