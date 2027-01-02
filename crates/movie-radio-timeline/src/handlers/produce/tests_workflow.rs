use super::tests::{
    checkpoint_for, film_in, fixture, options, options_for, run, run_with_cfg, Behavior,
};
use super::*;
use movie_radio_goap::production::stage_by_name;
use std::collections::HashMap;

#[test]
fn identical_or_aliased_input_and_output_are_rejected_before_writes() {
    let dir = tempfile::tempdir().expect("tempdir");
    let movie = fixture(dir.path());
    let before = fs::read(&movie).expect("read source");
    let output = movie.clone();
    let mut opts = options(&movie, dir.path());
    opts.output = Some(output.clone());
    let (result, calls) = run(opts.clone(), Behavior::Tone);
    assert!(result.is_err());
    assert_eq!(calls, 0);
    assert_eq!(fs::read(&movie).expect("source bytes"), before);
    assert!(!super::run_dir(&opts).exists());

    let mut dry = opts.clone();
    dry.dry_run = true;
    assert!(handle_produce(dry, &AppConfig::default()).is_err());
    assert!(!super::run_dir(&opts).exists());

    let alias = dir.path().join(".").join("movie.wav");
    let mut alias_opts = options(&movie, dir.path());
    alias_opts.output = Some(alias);
    assert!(run(alias_opts, Behavior::Tone).0.is_err());

    #[cfg(unix)]
    {
        let link = dir.path().join("link.wav");
        std::os::unix::fs::symlink(&movie, &link).expect("symlink");
        let mut link_opts = options(&movie, dir.path());
        link_opts.output = Some(link);
        assert!(run(link_opts, Behavior::Tone).0.is_err());
    }
}

#[test]
fn output_named_decoded_wav_is_isolated_from_the_work_directory() {
    let dir = tempfile::tempdir().expect("tempdir");
    let movie = film_in(dir.path(), "source");
    let output = dir.path().join("out").join("decoded.wav");
    let opts = options_for(&movie, &output);
    let (result, calls) = run(opts.clone(), Behavior::Tone);
    result.expect("output named decoded.wav must not collide");
    assert!(calls > 0);
    let work_dir = super::run_dir(&opts);
    assert!(work_dir.join("decoded.wav").exists());
    assert!(output.exists());
    assert_ne!(
        fs::read(&output).expect("deliverable"),
        fs::read(work_dir.join("decoded.wav")).expect("decode artifact")
    );
}

#[test]
fn input_at_reserved_artifact_path_is_rejected() {
    let dir = tempfile::tempdir().expect("tempdir");
    let movie = film_in(dir.path(), "source");
    let output = dir.path().join("out").join("deliverable.wav");
    let mut opts = options_for(&movie, &output);
    let work_dir = super::run_dir(&opts);
    fs::create_dir_all(&work_dir).expect("create work dir");
    let reserved_input = work_dir.join("decoded.wav");
    fs::write(&reserved_input, fs::read(&movie).expect("read movie")).expect("write input");
    opts.input = reserved_input;
    assert!(run(opts.clone(), Behavior::Tone).0.is_err());
    let mut dry = opts.clone();
    dry.dry_run = true;
    assert!(handle_produce(dry, &AppConfig::default()).is_err());
}

#[test]
fn productions_sharing_an_output_parent_keep_separate_state() {
    let dir = tempfile::tempdir().expect("tempdir");
    let movie_a = film_in(dir.path(), "a");
    let movie_b = film_in(dir.path(), "b");
    let out = dir.path().join("out");
    let opts_a = options_for(&movie_a, &out.join("a.wav"));
    let opts_b = options_for(&movie_b, &out.join("b.wav"));
    assert_ne!(super::run_dir(&opts_a), super::run_dir(&opts_b));

    run(opts_a.clone(), Behavior::Tone).0.expect("run a");
    let checkpoint_a = checkpoint_for(&opts_a);
    let a_artifacts = fs::read(super::run_dir(&opts_a).join("scripts.json")).expect("a scripts");

    run(opts_b.clone(), Behavior::Tone).0.expect("run b");
    assert_eq!(
        fs::read(super::run_dir(&opts_a).join("scripts.json")).expect("a scripts after b"),
        a_artifacts
    );
    assert_eq!(
        checkpoint_for(&opts_a).stages.len(),
        checkpoint_a.stages.len()
    );

    let (resume_a, calls) = run(opts_a.clone(), Behavior::Tone);
    resume_a.expect("resume a after b");
    assert_eq!(calls, 0, "A must not reuse or overwrite B's state");
    let resumed = checkpoint_for(&opts_a);
    assert_eq!(
        resumed.outcomes.get("decode_audio").map(String::as_str),
        Some("reused")
    );
}

#[test]
fn language_changes_record_current_fingerprints_and_reuse_correctly() {
    let dir = tempfile::tempdir().expect("tempdir");
    let movie = fixture(dir.path());
    let mut de = options(&movie, dir.path());
    de.language = Some("de".to_string());
    let mut en = de.clone();
    en.language = Some("en".to_string());

    let (a, calls_a) = run(de.clone(), Behavior::Tone);
    a.expect("run de");
    assert!(calls_a > 0);
    let scripts_de = fs::read(super::run_dir(&de).join("scripts.json")).expect("de scripts");

    let (b, calls_b) = run(en.clone(), Behavior::Tone);
    b.expect("run en");
    assert!(calls_b > 0);
    let checkpoint = checkpoint_for(&en);
    assert_eq!(
        checkpoint.outcomes.get("decode_audio").map(String::as_str),
        Some("reused")
    );
    assert_eq!(
        checkpoint
            .outcomes
            .get("plan_narration")
            .map(String::as_str),
        Some("completed")
    );
    let scripts_en = fs::read(super::run_dir(&en).join("scripts.json")).expect("en scripts");
    assert_ne!(
        scripts_de, scripts_en,
        "language change must rewrite scripts"
    );

    let (b2, calls_b2) = run(en.clone(), Behavior::Tone);
    b2.expect("second en run");
    assert_eq!(calls_b2, 0, "unchanged en run must reuse synthesis");

    let (a2, calls_a2) = run(de.clone(), Behavior::Tone);
    a2.expect("return to de");
    assert!(calls_a2 > 0, "returning to de must resynthesize");
    let checkpoint = checkpoint_for(&de);
    assert_eq!(
        checkpoint.outcomes.get("decode_audio").map(String::as_str),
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
fn interrupted_config_change_does_not_keep_stale_verification_results() {
    let dir = tempfile::tempdir().expect("tempdir");
    let movie = fixture(dir.path());
    let mut de = options(&movie, dir.path());
    de.language = Some("de".to_string());
    run(de.clone(), Behavior::Tone).0.expect("run de");

    let mut checkpoint = checkpoint_for(&de);
    let verify = stage_by_name("verify_quality").expect("verify stage");
    let fake = super::run_dir(&de).join("verification.json");
    fs::write(&fake, b"{}").expect("fake verification");
    let mut artifacts = BTreeMap::new();
    artifacts.insert(
        "verification".to_string(),
        fake.to_string_lossy().to_string(),
    );
    checkpoint.record(verify, artifacts, None);
    let path = super::run_dir(&de).join(CHECKPOINT_FILE);
    checkpoint.save(&path).expect("save injected verify");
    fs::remove_file(&fake).expect("remove fake verification artifact");

    let mut en = options(&movie, dir.path());
    en.language = Some("en".to_string());
    let (failed, _) = run(en.clone(), Behavior::Fail);
    assert!(failed.is_err(), "synthesis should fail");
    let interrupted = checkpoint_for(&en);
    assert!(
        !interrupted.stages.contains_key("verify_quality"),
        "stale optional verification must be invalidated"
    );
    assert!(!interrupted.stages.contains_key("synthesize_narration"));

    let (resumed, calls) = run(en.clone(), Behavior::Tone);
    resumed.expect("resume interrupted en");
    assert!(calls > 0);
    let (second, calls_second) = run(en, Behavior::Tone);
    second.expect("second en run");
    assert_eq!(calls_second, 0, "fingerprints must be saved with new work");
}

#[test]
fn subtitle_content_and_derived_padding_control_gap_reuse() {
    let dir = tempfile::tempdir().expect("tempdir");
    let movie = fixture(dir.path());
    let srt = dir.path().join("dialogue.srt");
    let first = "1\n00:00:01,000 --> 00:00:02,000\n[speech]\n\n";
    let second = "1\n00:00:01,000 --> 00:00:03,000\n[speech]\n\n";
    assert_eq!(first.len(), second.len());
    fs::write(&srt, first).expect("write srt");
    let mut opts = options(&movie, dir.path());
    opts.subtitles = Some(srt.clone());
    run(opts.clone(), Behavior::Tone).0.expect("first run");

    fs::write(&srt, second).expect("rewrite srt");
    run(opts.clone(), Behavior::Tone).0.expect("srt edit run");
    let checkpoint = checkpoint_for(&opts);
    assert_eq!(
        checkpoint.outcomes.get("decode_audio").map(String::as_str),
        Some("reused")
    );
    assert_eq!(
        checkpoint
            .outcomes
            .get("analyze_speech")
            .map(String::as_str),
        Some("reused")
    );
    assert_eq!(
        checkpoint.outcomes.get("identify_gaps").map(String::as_str),
        Some("completed")
    );

    let mut padded = opts.clone();
    padded.subtitles = None;
    padded.derived_cue_pad_ms = Some(800);
    run(padded.clone(), Behavior::Tone).0.expect("padding base");
    padded.derived_cue_pad_ms = Some(1_200);
    run(padded.clone(), Behavior::Tone)
        .0
        .expect("padding changed");
    let checkpoint = checkpoint_for(&padded);
    assert_eq!(
        checkpoint.outcomes.get("identify_gaps").map(String::as_str),
        Some("completed")
    );
    assert_eq!(
        checkpoint
            .outcomes
            .get("analyze_speech")
            .map(String::as_str),
        Some("reused")
    );
}

#[test]
fn supplied_timeline_replacement_survives_restore() {
    let dir = tempfile::tempdir().expect("tempdir");
    let movie = fixture(dir.path());
    let base = options(&movie, dir.path());
    run(base.clone(), Behavior::Tone).0.expect("base run");
    let extracted: serde_json::Value = serde_json::from_slice(
        &fs::read(super::run_dir(&base).join("timeline.json")).expect("timeline"),
    )
    .expect("timeline json");
    let supplied = dir.path().join("supplied-timeline.json");
    fs::write(
        &supplied,
        serde_json::to_vec_pretty(&extracted).expect("serialize timeline"),
    )
    .expect("write supplied");

    let mut opts = base.clone();
    opts.timeline = Some(supplied.clone());
    run(opts.clone(), Behavior::Tone).0.expect("supplied run");
    let mut changed = extracted;
    let start = changed["segments"][0]["start_ms"]
        .as_u64()
        .expect("start ms");
    changed["segments"][0]["start_ms"] = serde_json::json!(start + 1);
    let first_len = fs::read(&supplied).expect("read supplied").len();
    let changed_bytes = serde_json::to_vec_pretty(&changed).expect("serialize changed");
    assert_eq!(changed_bytes.len(), first_len);
    fs::write(&supplied, changed_bytes).expect("rewrite supplied");

    run(opts.clone(), Behavior::Tone)
        .0
        .expect("replaced timeline run");
    let checkpoint = checkpoint_for(&opts);
    assert_eq!(
        checkpoint
            .outcomes
            .get("analyze_speech")
            .map(String::as_str),
        Some("completed")
    );
    assert_eq!(
        checkpoint.outcomes.get("decode_audio").map(String::as_str),
        Some("reused")
    );
    let persisted: serde_json::Value = serde_json::from_slice(
        &fs::read(super::run_dir(&opts).join("timeline.json")).expect("persisted timeline"),
    )
    .expect("persisted json");
    assert_eq!(
        persisted["segments"][0]["start_ms"].as_u64(),
        Some(start + 1),
        "restore must keep the replacement timeline"
    );
}

#[test]
fn narrator_settings_and_characters_only_invalidate_planning_and_later() {
    let dir = tempfile::tempdir().expect("tempdir");
    let movie = fixture(dir.path());
    let opts = options(&movie, dir.path());
    let cfg = AppConfig::default();
    run_with_cfg(opts.clone(), &cfg, Behavior::Tone)
        .0
        .expect("base");

    let mut changed = cfg.clone();
    changed.narrator.style = "documentary".to_string();
    let (result, calls) = run_with_cfg(opts.clone(), &changed, Behavior::Tone);
    result.expect("narrator change");
    assert!(calls > 0);
    let checkpoint = checkpoint_for(&opts);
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

    let mut with_character = cfg.clone();
    with_character
        .characters
        .push(movie_radio_types::CharacterConfig {
            name: "Alice".to_string(),
            voice_id: None,
            voice_ref: None,
            metadata: HashMap::new(),
        });
    let (result, calls) = run_with_cfg(opts.clone(), &with_character, Behavior::Tone);
    result.expect("character change");
    assert!(calls > 0);
    let checkpoint = checkpoint_for(&opts);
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
fn dry_run_fingerprints_match_execution_for_explicit_inputs() {
    let dir = tempfile::tempdir().expect("tempdir");
    let movie = film_in(dir.path(), "source");
    let baseline_out = dir.path().join("out").join("base.wav");
    let baseline = options_for(&movie, &baseline_out);
    run(baseline.clone(), Behavior::Tone).0.expect("baseline");
    let timeline = dir.path().join("explicit-timeline.json");
    fs::copy(super::run_dir(&baseline).join("timeline.json"), &timeline).expect("copy timeline");
    let srt = dir.path().join("explicit.srt");
    fs::write(&srt, "1\n00:00:01,000 --> 00:00:02,000\n[speech]\n\n").expect("write srt");

    let mut opts = options_for(&movie, &dir.path().join("out").join("explicit.wav"));
    opts.timeline = Some(timeline.clone());
    opts.subtitles = Some(srt.clone());
    let cfg = AppConfig::default();
    let run_dir = super::run_dir(&opts);
    assert!(!run_dir.exists());
    let tuning = super::super::cues::resolve_cue_tuning(None, None).expect("tuning");
    let preview = super::super::cues::preview_cues(
        &opts.input,
        opts.subtitles.as_deref(),
        opts.language.as_deref(),
        &run_dir.join("cues.srt"),
        !opts.no_auto_cues,
        tuning.evidence_floor,
        None,
    );
    let input = identify_input(&opts.input).expect("input");
    let voice = build_voice_config(&opts);
    let deliverable = deliverable_path(&opts, &run_dir);
    let analysis = effective_analysis_config(&cfg);
    let characters = known_characters(&cfg);
    let expected = graph::run_fingerprints(&graph::FingerprintInputs {
        opts: &opts,
        input: &input,
        audio_track: None,
        voice: &voice,
        deliverable: &deliverable,
        timeline: opts.timeline.as_deref(),
        cues: preview.cues.as_ref().map(|cues| cues.path.as_path()),
        cue_origin: preview.origin,
        tuning,
        config: &cfg,
        analysis: &analysis,
        narrator: &cfg.narrator,
        known_characters: &characters,
    })
    .expect("expected fingerprints");

    let mut dry = opts.clone();
    dry.dry_run = true;
    handle_produce(dry, &cfg).expect("dry run");
    assert!(!run_dir.exists(), "dry run must not write work files");

    let (result, calls) = run_with_cfg(opts.clone(), &cfg, Behavior::Tone);
    result.expect("execution");
    assert!(calls > 0);
    assert_eq!(checkpoint_for(&opts).fingerprints, expected);
}
