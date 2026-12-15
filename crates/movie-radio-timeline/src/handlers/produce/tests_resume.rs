use super::tests::{checkpoint_for, fixture, options, run, Behavior};
use super::*;
use movie_radio_goap::production::stage_by_name;

#[test]
fn modified_deliverable_triggers_reassembly_without_resynthesis() {
    let dir = tempfile::tempdir().expect("tempdir");
    let movie = fixture(dir.path());
    let opts = options(&movie, dir.path());
    let deliverable = opts.output.clone().expect("output");
    run(opts.clone(), Behavior::Tone).0.expect("first run");

    fs::write(&deliverable, b"x").expect("truncate deliverable");
    let (result, calls) = run(opts.clone(), Behavior::Tone);
    result.expect("resume after truncation");
    assert_eq!(calls, 0, "synthesis stays reusable");
    let checkpoint = checkpoint_for(&opts);
    assert_eq!(
        checkpoint
            .outcomes
            .get("synthesize_narration")
            .map(String::as_str),
        Some("reused")
    );
    assert_eq!(
        checkpoint
            .outcomes
            .get("assemble_radio_play")
            .map(String::as_str),
        Some("completed")
    );
    assert_ne!(fs::read(&deliverable).expect("deliverable"), b"x");

    let good = fs::read(&deliverable).expect("deliverable");
    let mut tampered = good.clone();
    let index = tampered.len() / 2;
    tampered[index] ^= 0xFF;
    assert_eq!(tampered.len(), good.len());
    fs::write(&deliverable, &tampered).expect("tamper same-size deliverable");
    let (result, calls) = run(opts.clone(), Behavior::Tone);
    result.expect("resume after same-size tamper");
    assert_eq!(calls, 0);
    assert_ne!(fs::read(&deliverable).expect("deliverable"), tampered);
    let checkpoint = checkpoint_for(&opts);
    assert_eq!(
        checkpoint
            .outcomes
            .get("assemble_radio_play")
            .map(String::as_str),
        Some("completed")
    );
}

#[test]
fn modified_scripts_json_without_size_change_reruns_dependent_stages() {
    let dir = tempfile::tempdir().expect("tempdir");
    let movie = fixture(dir.path());
    let opts = options(&movie, dir.path());
    run(opts.clone(), Behavior::Tone).0.expect("first run");
    let run_dir = super::run_dir(&opts);
    let scripts_path = run_dir.join("scripts.json");
    let mut bytes = fs::read(&scripts_path).expect("scripts");
    let marker = b"\"text\": \"";
    let pos = bytes
        .windows(marker.len())
        .position(|window| window == marker)
        .expect("text field");
    let letter_index = pos + marker.len();
    bytes[letter_index] = if bytes[letter_index] == b'A' {
        b'B'
    } else {
        b'A'
    };
    fs::write(&scripts_path, &bytes).expect("rewrite scripts");

    let (result, calls) = run(opts.clone(), Behavior::Tone);
    result.expect("resume after scripts edit");
    assert!(calls > 0, "planning and synthesis must rerun");
    let checkpoint = checkpoint_for(&opts);
    assert_eq!(
        checkpoint.outcomes.get("decode_audio").map(String::as_str),
        Some("reused")
    );
    assert_eq!(
        checkpoint.outcomes.get("identify_gaps").map(String::as_str),
        Some("reused")
    );
    assert_eq!(
        checkpoint
            .outcomes
            .get("plan_narration")
            .map(String::as_str),
        Some("completed")
    );
}

#[test]
fn resumed_assembly_restores_track_map_and_rebuilds_when_missing_or_corrupt() {
    let dir = tempfile::tempdir().expect("tempdir");
    let movie = fixture(dir.path());
    let opts = options(&movie, dir.path());
    let deliverable = opts.output.clone().expect("output");
    run(opts.clone(), Behavior::Tone).0.expect("first run");
    let run_dir = super::run_dir(&opts);
    let checkpoint = checkpoint_for(&opts);
    let record = checkpoint
        .stages
        .get("assemble_radio_play")
        .expect("assembly record");
    let map_path = run_dir.join("track-map.json");
    let map_bytes = fs::read(&map_path).expect("map bytes");
    let saved: movie_radio_verification::TrackMap =
        serde_json::from_slice(&map_bytes).expect("saved map");
    assert!(saved
        .entries
        .iter()
        .any(|entry| entry.track_type == movie_radio_verification::TrackType::Narration));

    let stage = stage_by_name("assemble_radio_play").expect("assemble stage");
    let mut ctx = PipelineContext::new(movie.clone(), deliverable.clone());
    production::restore_stage_artifacts(&mut ctx, stage, &record.artifacts)
        .expect("restore assembly");
    assert_eq!(ctx.track_map.as_ref(), Some(&saved));

    let mut corrupt_ctx = PipelineContext::new(movie.clone(), deliverable.clone());
    fs::write(&map_path, b"not json").expect("corrupt map");
    assert!(
        production::restore_stage_artifacts(&mut corrupt_ctx, stage, &record.artifacts).is_err()
    );
    fs::remove_file(&map_path).expect("remove map");
    assert!(
        production::restore_stage_artifacts(&mut corrupt_ctx, stage, &record.artifacts).is_err()
    );

    let (resumed, calls) = run(opts.clone(), Behavior::Tone);
    resumed.expect("reassemble after missing map");
    assert_eq!(calls, 0, "reassembly must reuse synthesized narration");
    let rebuilt: movie_radio_verification::TrackMap =
        serde_json::from_slice(&fs::read(&map_path).expect("rebuilt map")).expect("map json");
    assert_eq!(rebuilt, saved);
}
