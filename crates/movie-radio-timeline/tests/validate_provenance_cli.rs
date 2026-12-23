//! Provenance contract for `timeline validate` across all three truth sources.

use std::path::Path;

use assert_cmd::Command;
use movie_radio_types::{Segment, SegmentKind, TimelineOutput};
use serde_json::Value;

const SAMPLE_RATE: u32 = 16_000;
const TOTAL_MS: u64 = 12_000;

fn write_fixture(path: &Path) {
    let mut state: u32 = 42;
    let mut samples = Vec::new();
    for _ in 0..(SAMPLE_RATE * 12) {
        state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        samples.push(((state >> 8) as f32 / u32::MAX as f32 - 0.5) * 0.2 * 0.02);
    }
    let data_len = (samples.len() * 2) as u32;
    let mut bytes = Vec::with_capacity(44 + data_len as usize);
    bytes.extend_from_slice(b"RIFF");
    bytes.extend_from_slice(&(36 + data_len).to_le_bytes());
    bytes.extend_from_slice(b"WAVEfmt ");
    bytes.extend_from_slice(&16u32.to_le_bytes());
    bytes.extend_from_slice(&1u16.to_le_bytes());
    bytes.extend_from_slice(&1u16.to_le_bytes());
    bytes.extend_from_slice(&SAMPLE_RATE.to_le_bytes());
    bytes.extend_from_slice(&(SAMPLE_RATE * 2).to_le_bytes());
    bytes.extend_from_slice(&2u16.to_le_bytes());
    bytes.extend_from_slice(&16u16.to_le_bytes());
    bytes.extend_from_slice(b"data");
    bytes.extend_from_slice(&data_len.to_le_bytes());
    for sample in samples {
        let value = (sample.clamp(-1.0, 1.0) * i16::MAX as f32) as i16;
        bytes.extend_from_slice(&value.to_le_bytes());
    }
    std::fs::write(path, bytes).expect("write fixture wav");
}

fn write_truth_json(path: &Path, end_ms: u64) {
    let truth = TimelineOutput {
        file: "fixture.wav".to_string(),
        analysis_sample_rate: SAMPLE_RATE,
        frame_ms: 20,
        segments: vec![Segment {
            start_ms: 0,
            end_ms,
            kind: SegmentKind::NonVoice,
            confidence: 1.0,
            tags: vec![],
            prompt: None,
            sfx_trigger: None,
        }],
    };
    std::fs::write(path, serde_json::to_vec_pretty(&truth).expect("truth json"))
        .expect("write truth");
}

fn run_validate(media: &Path, args: &[&str], out: &Path) -> Value {
    Command::cargo_bin("timeline")
        .expect("timeline binary")
        .arg("validate")
        .arg(media)
        .arg("--output")
        .arg(out)
        .args(args)
        .assert()
        .success();
    let text = std::fs::read_to_string(out).expect("read report");
    serde_json::from_str(&text).expect("report json")
}

fn setup_dir(dir: &Path) {
    write_fixture(&dir.join("fixture.wav"));
    write_truth_json(&dir.join("truth.json"), TOTAL_MS);
    std::fs::write(
        dir.join("subs.srt"),
        "1\n00:00:02,000 --> 00:00:04,000\nHi\n",
    )
    .expect("write srt");
    std::fs::write(dir.join("manifest.csv"), "start_ms,end_ms\n2000,4000\n")
        .expect("write manifest");
}

#[test]
fn all_three_branches_are_stable_across_parent_directories() {
    let dir_a = tempfile::tempdir().expect("dir a");
    let dir_b = tempfile::tempdir().expect("dir b");
    let nested_a = dir_a.path().join("alpha/nested");
    let nested_b = dir_b.path().join("beta");
    std::fs::create_dir_all(&nested_a).expect("nested a");
    std::fs::create_dir_all(&nested_b).expect("nested b");
    setup_dir(&nested_a);
    setup_dir(&nested_b);

    let branches = [
        ("truth_json", vec!["--truth-json"]),
        ("subtitles", vec!["--subtitles", "--total-ms"]),
        ("dataset_manifest", vec!["--dataset-manifest", "--total-ms"]),
    ];
    for (name, args) in branches {
        let run = |dir: &Path| {
            let media = dir.join("fixture.wav");
            let out = dir.join(format!("{name}.report.json"));
            let input = match name {
                "truth_json" => dir.join("truth.json"),
                "subtitles" => dir.join("subs.srt"),
                _ => dir.join("manifest.csv"),
            };
            let flag = args[0];
            let total = if args.len() > 1 {
                vec!["--total-ms".to_string(), TOTAL_MS.to_string()]
            } else {
                vec![]
            };
            let mut all = vec![
                flag.to_string(),
                input.to_string_lossy().to_string(),
                "--vad-engine".to_string(),
                "energy".to_string(),
            ];
            all.extend(total);
            let refs: Vec<&str> = all.iter().map(String::as_str).collect();
            run_validate(&media, &refs, &out)
        };
        let a = run(&nested_a);
        let b = run(&nested_b);
        assert_eq!(
            a["provenance"], b["provenance"],
            "{name} provenance drifted"
        );
        let prov = &a["provenance"];
        assert_eq!(prov["schema_version"], 1);
        assert!(prov["tool_version"].as_str().is_some_and(|v| !v.is_empty()));
        assert_eq!(prov["detector"]["vad_engine"], "energy");
        let serialized = prov.to_string();
        assert!(!serialized.contains("alpha"), "path leaked: {serialized}");
        assert!(!serialized.contains("Hi"), "subtitle text leaked");
        let expected_source = match name {
            "truth_json" => "truth_json",
            "subtitles" => "subtitles",
            _ => "dataset_manifest",
        };
        assert_eq!(prov["truth"]["source"], expected_source);
    }
}

#[test]
fn threshold_override_changes_effective_configuration() {
    let dir = tempfile::tempdir().expect("dir");
    setup_dir(dir.path());
    let media = dir.path().join("fixture.wav");
    let truth = dir.path().join("truth.json");
    let truth_arg = truth.to_string_lossy().to_string();

    let base = run_validate(
        &media,
        &["--truth-json", &truth_arg, "--vad-engine", "energy"],
        &dir.path().join("base.json"),
    );
    let changed = run_validate(
        &media,
        &[
            "--truth-json",
            &truth_arg,
            "--vad-engine",
            "energy",
            "--threshold",
            "0.4",
        ],
        &dir.path().join("changed.json"),
    );
    assert_ne!(
        base["provenance"]["detector"]["effective_energy_threshold"],
        changed["provenance"]["detector"]["effective_energy_threshold"]
    );
    assert_eq!(changed["provenance"]["detector"]["energy_threshold"], 0.4);
    assert_eq!(base["provenance"]["input"], changed["provenance"]["input"]);
}

#[test]
fn annotation_or_total_change_alters_identity_or_duration() {
    let dir = tempfile::tempdir().expect("dir");
    setup_dir(dir.path());
    let media = dir.path().join("fixture.wav");
    let manifest = dir.path().join("manifest.csv");
    let manifest_arg = manifest.to_string_lossy().to_string();

    let base = run_validate(
        &media,
        &[
            "--dataset-manifest",
            &manifest_arg,
            "--total-ms",
            "12000",
            "--vad-engine",
            "energy",
        ],
        &dir.path().join("base.json"),
    );
    std::fs::write(&manifest, "start_ms,end_ms\n2000,4001\n").expect("rewrite manifest");
    let annotation_changed = run_validate(
        &media,
        &[
            "--dataset-manifest",
            &manifest_arg,
            "--total-ms",
            "12000",
            "--vad-engine",
            "energy",
        ],
        &dir.path().join("annotation.json"),
    );
    assert_ne!(
        base["provenance"]["truth"]["annotations_digest"],
        annotation_changed["provenance"]["truth"]["annotations_digest"]
    );

    std::fs::write(&manifest, "start_ms,end_ms\n2000,4000\n").expect("restore manifest");
    let duration_changed = run_validate(
        &media,
        &[
            "--dataset-manifest",
            &manifest_arg,
            "--total-ms",
            "13000",
            "--vad-engine",
            "energy",
        ],
        &dir.path().join("duration.json"),
    );
    assert_ne!(
        base["provenance"]["scoring_duration"],
        duration_changed["provenance"]["scoring_duration"]
    );
    assert_eq!(
        duration_changed["provenance"]["scoring_duration"]["scored_ms"],
        13000
    );
    assert_eq!(
        duration_changed["provenance"]["scoring_duration"]["source"],
        "explicit_total"
    );

    let truth = dir.path().join("truth.json");
    let truth_arg = truth.to_string_lossy().to_string();
    let inferred = run_validate(
        &media,
        &["--truth-json", &truth_arg, "--vad-engine", "energy"],
        &dir.path().join("inferred.json"),
    );
    assert_eq!(
        inferred["provenance"]["scoring_duration"]["source"],
        "inferred_from_timelines"
    );
    let explicit = run_validate(
        &media,
        &[
            "--truth-json",
            &truth_arg,
            "--vad-engine",
            "energy",
            "--total-ms",
            "12000",
        ],
        &dir.path().join("explicit.json"),
    );
    assert_eq!(
        explicit["provenance"]["scoring_duration"]["source"],
        "explicit_total"
    );
    assert_ne!(
        inferred["provenance"]["scoring_duration"],
        explicit["provenance"]["scoring_duration"]
    );
}
