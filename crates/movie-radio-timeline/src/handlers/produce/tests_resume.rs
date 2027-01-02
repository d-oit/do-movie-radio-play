use super::tests::{checkpoint_for, fixture, options, run, Behavior};
use super::*;
use movie_radio_goap::production::stage_by_name;

fn rewrite_preserving_mtime(path: &Path, mutate: impl FnOnce(&mut Vec<u8>)) {
    let mtime = fs::metadata(path)
        .expect("metadata")
        .modified()
        .expect("mtime");
    let mut bytes = fs::read(path).expect("read source");
    mutate(&mut bytes);
    fs::write(path, &bytes).expect("rewrite source");
    let file = fs::OpenOptions::new()
        .write(true)
        .open(path)
        .expect("open source");
    file.set_times(fs::FileTimes::new().set_modified(mtime))
        .expect("restore mtime");
}

#[test]
fn verified_resume_rebuilds_when_same_length_source_content_changes() {
    let dir = tempfile::tempdir().expect("tempdir");
    let movie = fixture(dir.path());
    let mut opts = options(&movie, dir.path());
    opts.verify_input_content = true;
    run(opts.clone(), Behavior::Tone)
        .0
        .expect("initial verified run");
    let run_dir = super::run_dir(&opts);
    let first = checkpoint_for(&opts);
    assert!(first.input.content_digest.is_some());
    let manifest: serde_json::Value =
        serde_json::from_slice(&fs::read(run_dir.join("manifest.json")).expect("manifest"))
            .expect("manifest json");
    assert_eq!(manifest["input_verification"], "content");

    let (unchanged, calls) = run(opts.clone(), Behavior::Tone);
    unchanged.expect("unchanged verified resume");
    assert_eq!(calls, 0, "unchanged verified input must reuse synthesis");
    let resumed = checkpoint_for(&opts);
    for stage in production::required_stages(&WorldState {
        radio_play_assembled: true,
        ..WorldState::default()
    }) {
        assert_eq!(
            resumed.outcomes.get(stage.name).map(String::as_str),
            Some("reused"),
            "stage {} must be reused",
            stage.name
        );
    }

    rewrite_preserving_mtime(&movie, |bytes| {
        let index = bytes.len() / 2;
        bytes[index] ^= 0x40;
    });
    assert_eq!(
        production::identify_input(&movie)
            .expect("metadata identity")
            .size_bytes,
        first.input.size_bytes
    );
    assert_eq!(
        production::identify_input(&movie)
            .expect("metadata identity")
            .modified_unix_ms,
        first.input.modified_unix_ms
    );

    let (changed, calls) = run(opts.clone(), Behavior::Tone);
    changed.expect("verified resume after same-metadata content change");
    assert!(
        calls > 0,
        "changed content must rebuild source-dependent work"
    );
    let rebuilt = checkpoint_for(&opts);
    assert_ne!(rebuilt.input.content_digest, first.input.content_digest);
    assert_eq!(
        rebuilt.outcomes.get("decode_audio").map(String::as_str),
        Some("completed")
    );
    assert_eq!(
        rebuilt
            .outcomes
            .get("synthesize_narration")
            .map(String::as_str),
        Some("completed")
    );
}

#[test]
fn verified_run_rebuilds_metadata_only_checkpoint_once_without_mutating_on_dry_run() {
    let dir = tempfile::tempdir().expect("tempdir");
    let movie = fixture(dir.path());
    let opts = options(&movie, dir.path());
    run(opts.clone(), Behavior::Tone)
        .0
        .expect("metadata-only run");
    let run_dir = super::run_dir(&opts);
    let checkpoint_path = run_dir.join(CHECKPOINT_FILE);
    let metadata_checkpoint = Checkpoint::load(&checkpoint_path).expect("checkpoint");
    assert!(metadata_checkpoint.input.content_digest.is_none());

    let verified_input = production::identify_input_verified(&movie).expect("verified input");
    let decision =
        super::metadata::describe_checkpoint_decision(&checkpoint_path, &verified_input, true);
    assert!(decision.contains("metadata-only checkpoint"), "{decision}");

    let before_checkpoint = fs::read(&checkpoint_path).expect("checkpoint bytes");
    let before_cache = fs::read(run_dir.join("run-metadata.json")).expect("metadata bytes");
    let mut dry = opts.clone();
    dry.verify_input_content = true;
    dry.dry_run = true;
    handle_produce(dry, &AppConfig::default()).expect("verified dry run");
    assert_eq!(
        fs::read(&checkpoint_path).expect("checkpoint bytes"),
        before_checkpoint,
        "dry run must not rewrite the checkpoint"
    );
    assert_eq!(
        fs::read(run_dir.join("run-metadata.json")).expect("metadata bytes"),
        before_cache,
        "dry run must not rewrite run metadata"
    );

    let mut verified = opts.clone();
    verified.verify_input_content = true;
    let (first_verified, calls) = run(verified.clone(), Behavior::Tone);
    first_verified.expect("verified run over metadata-only checkpoint");
    assert!(calls > 0, "metadata-only checkpoint must be rebuilt once");
    let rebuilt = checkpoint_for(&verified);
    assert_eq!(rebuilt.input.content_digest, verified_input.content_digest);
    let manifest: serde_json::Value =
        serde_json::from_slice(&fs::read(run_dir.join("manifest.json")).expect("manifest"))
            .expect("manifest json");
    assert_eq!(manifest["input_verification"], "content");

    let (second_verified, calls) = run(verified, Behavior::Tone);
    second_verified.expect("second verified resume");
    assert_eq!(calls, 0, "the rebuilt verified checkpoint must be reusable");
    let reused = checkpoint_for(&opts);
    assert_eq!(
        reused.outcomes.get("decode_audio").map(String::as_str),
        Some("reused")
    );
}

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
