use super::*;

#[test]
fn sidecar_prefers_language_specific_file() {
    let c = sidecar_candidates(Path::new("/m/film.mkv"), Some("de"));
    assert_eq!(
        c,
        vec![
            PathBuf::from("/m/film.de.srt"),
            PathBuf::from("/m/film.srt")
        ]
    );
    assert_eq!(
        sidecar_candidates(Path::new("/m/film.mkv"), None),
        vec![PathBuf::from("/m/film.srt")]
    );
}

const CUE: &str = "1\n00:00:01,000 --> 00:00:02,000\n[speech]\n";

fn exact_cues(path: PathBuf) -> Option<Cues> {
    Some(Cues {
        path,
        derived: false,
    })
}

fn test_write_meta(path: &Path, origin: &str, movie: &Path, language: Option<&str>, floor: f32) {
    let media = InputIdentity::capture(movie).ok();
    write_cache_meta(path, origin, movie, media.as_ref(), language, floor, None);
}

fn test_meta_matches(
    path: &Path,
    origin: &str,
    movie: &Path,
    language: Option<&str>,
    floor: f32,
) -> bool {
    let media = InputIdentity::capture(movie).ok();
    cache_check(path, origin, movie, media.as_ref(), language, floor, None).is_hit()
}

#[test]
fn explicit_wins_and_sidecar_is_found() {
    let dir = tempfile::tempdir().unwrap();
    let movie = dir.path().join("film.mp4");
    std::fs::write(dir.path().join("film.srt"), CUE).unwrap();
    let cache = dir.path().join("cache.srt");
    let explicit = PathBuf::from("/x.srt");
    assert_eq!(
        resolve_cues(&movie, Some(explicit.clone()), None, &cache, true, 0.1, None),
        exact_cues(explicit)
    );
    assert_eq!(
        resolve_cues(&movie, None, None, &cache, false, 0.1, None),
        exact_cues(dir.path().join("film.srt"))
    );
}

#[test]
fn caches_are_reused_and_speech_to_text_is_marked_derived() {
    let dir = tempfile::tempdir().unwrap();
    let movie = dir.path().join("film.mp4");
    std::fs::write(&movie, b"movie").unwrap();
    let cache = dir.path().join("film.cues.srt");
    assert_eq!(
        resolve_cues(&movie, None, None, &cache, false, 0.1, None),
        None
    );
    std::fs::write(&cache, CUE).unwrap();
    assert!(
        !test_meta_matches(&cache, "embedded", &movie, None, 0.1),
        "legacy cache without metadata must not be trusted"
    );
    test_write_meta(&cache, "embedded", &movie, None, 0.1);
    assert_eq!(
        resolve_cues(&movie, None, None, &cache, true, 0.1, None),
        exact_cues(cache.clone())
    );
    std::fs::remove_file(&cache).unwrap();
    let stt = dir.path().join("film.cues.stt-0.1.srt");
    std::fs::write(&stt, CUE).unwrap();
    test_write_meta(&stt, "stt", &movie, None, 0.1);
    assert_eq!(
        resolve_cues(&movie, None, None, &cache, true, 0.1, None),
        Some(Cues {
            path: stt,
            derived: true
        })
    );
    assert!(!has_cues(&dir.path().join("missing.srt")));
}

#[test]
fn cue_cache_metadata_binds_media_language_and_floor() {
    let dir = tempfile::tempdir().unwrap();
    let movie = dir.path().join("film.mp4");
    std::fs::write(&movie, b"v1").unwrap();
    let cache = dir.path().join("cues.srt");
    std::fs::write(&cache, CUE).unwrap();
    test_write_meta(&cache, "embedded", &movie, Some("de"), 0.1);
    assert!(test_meta_matches(
        &cache,
        "embedded",
        &movie,
        Some("de"),
        0.1
    ));
    std::fs::write(&movie, b"v2-longer").unwrap();
    assert!(
        !test_meta_matches(&cache, "embedded", &movie, Some("de"), 0.1),
        "media identity change must miss the cache"
    );
    test_write_meta(&cache, "embedded", &movie, Some("de"), 0.1);
    assert!(test_meta_matches(
        &cache,
        "embedded",
        &movie,
        Some("de"),
        0.1
    ));

    let stt = dir.path().join("cues.stt-0.1.srt");
    std::fs::write(&stt, CUE).unwrap();
    test_write_meta(&stt, "stt", &movie, Some("de"), 0.1);
    assert!(test_meta_matches(&stt, "stt", &movie, Some("de"), 0.1));
    assert!(
        !test_meta_matches(&stt, "stt", &movie, Some("en"), 0.1),
        "STT language change must miss the cache"
    );
    assert!(
        !test_meta_matches(&stt, "stt", &movie, Some("de"), 0.2),
        "evidence floor change must miss the cache"
    );
}

#[test]
fn verified_cache_rejects_same_metadata_content_change_and_metadata_only_cache() {
    let dir = tempfile::tempdir().unwrap();
    let movie = dir.path().join("film.mp4");
    std::fs::write(&movie, b"v1").unwrap();
    let mtime = std::fs::metadata(&movie).unwrap().modified().unwrap();
    let cache = dir.path().join("cues.srt");
    std::fs::write(&cache, CUE).unwrap();
    let media_a = InputIdentity::capture_verified(&movie).unwrap();
    write_cache_meta(
        &cache,
        "embedded",
        &movie,
        Some(&media_a),
        None,
        0.1,
        None,
    );
    assert!(
        cache_check(&cache, "embedded", &movie, Some(&media_a), None, 0.1, None).is_hit()
    );
    let metadata_a = InputIdentity::capture(&movie).unwrap();
    assert!(
        cache_check(&cache, "embedded", &movie, Some(&metadata_a), None, 0.1, None).is_hit()
    );

    std::fs::write(&movie, b"v2").unwrap();
    let file = std::fs::OpenOptions::new()
        .write(true)
        .open(&movie)
        .unwrap();
    file.set_times(std::fs::FileTimes::new().set_modified(mtime))
        .unwrap();
    let media_b = InputIdentity::capture_verified(&movie).unwrap();
    assert_eq!(media_a.size_bytes, media_b.size_bytes);
    assert_eq!(media_a.modified_unix_ms, media_b.modified_unix_ms);
    assert_eq!(
        cache_check(&cache, "embedded", &movie, Some(&media_b), None, 0.1, None),
        CacheCheck::ContentChanged
    );

    write_cache_meta(
        &cache,
        "embedded",
        &movie,
        Some(&metadata_a),
        None,
        0.1,
        Some(1),
    );
    assert_eq!(
        cache_check(&cache, "embedded", &movie, Some(&media_b), None, 0.1, None),
        CacheCheck::MetadataOnly
    );

    let stt = dir.path().join("cues.stt-0.1.srt");
    std::fs::write(&stt, CUE).unwrap();
    write_cache_meta(&stt, "stt", &movie, Some(&media_a), Some("de"), 0.1, None);
    assert_eq!(
        cache_check(&stt, "stt", &movie, Some(&media_b), Some("de"), 0.1, None),
        CacheCheck::ContentChanged
    );

    let explicit = dir.path().join("explicit.srt");
    std::fs::write(&explicit, CUE).unwrap();
    let resolved = resolve_cues_with_media(
        &movie,
        Some(&media_b),
        Some(explicit.clone()),
        None,
        &cache,
        true,
        0.1,
        None,
    );
    assert_eq!(
        resolved,
        ResolvedCues {
            cues: exact_cues(explicit),
            origin: CueOrigin::Explicit,
        }
    );
}

#[cfg(unix)]
#[test]
fn speech_to_text_cache_misses_on_media_or_language_change() {
    use std::os::unix::fs::PermissionsExt;

    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let dir = tempfile::tempdir().unwrap();
    let movie = dir.path().join("film.mp4");
    std::fs::write(&movie, b"v1").unwrap();
    let counter = dir.path().join("calls.txt");
    let stub = dir.path().join("fake_python.py");
    let script = format!(
        "#!/usr/bin/env python3\n\
         import pathlib, sys\n\
         c = pathlib.Path(r'{}')\n\
         c.write_text((c.read_text() if c.exists() else '') + 'x')\n\
         pathlib.Path(sys.argv[3]).write_text('1\\n00:00:01,000 --> 00:00:02,000\\n[speech]\\n\\n')\n",
        counter.display()
    );
    std::fs::write(&stub, script).unwrap();
    std::fs::set_permissions(&stub, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::env::set_var(ENV_PYTHON, &stub);
    let cache = dir.path().join("cache.srt");

    let first = resolve_cues_detailed(&movie, None, Some("de"), &cache, true, 0.1, None);
    assert_eq!(first.origin, CueOrigin::Derived);
    assert_eq!(std::fs::read_to_string(&counter).unwrap().len(), 1);
    let hit = resolve_cues_detailed(&movie, None, Some("de"), &cache, true, 0.1, None);
    assert_eq!(hit.origin, CueOrigin::Derived);
    assert_eq!(std::fs::read_to_string(&counter).unwrap().len(), 1);

    let language_miss = resolve_cues_detailed(&movie, None, Some("en"), &cache, true, 0.1, None);
    assert_eq!(language_miss.origin, CueOrigin::Derived);
    assert_eq!(std::fs::read_to_string(&counter).unwrap().len(), 2);

    std::fs::write(&movie, b"v2-longer").unwrap();
    let media_miss = resolve_cues_detailed(&movie, None, Some("en"), &cache, true, 0.1, None);
    assert_eq!(media_miss.origin, CueOrigin::Derived);
    assert_eq!(std::fs::read_to_string(&counter).unwrap().len(), 3);

    let floor_miss = resolve_cues_detailed(&movie, None, Some("en"), &cache, true, 0.2, None);
    assert_eq!(floor_miss.origin, CueOrigin::Derived);
    assert_eq!(std::fs::read_to_string(&counter).unwrap().len(), 4);
    std::env::remove_var(ENV_PYTHON);
}

#[cfg(unix)]
#[test]
fn speech_to_text_cache_is_bound_to_audio_track_and_keeps_embedded_cues() {
    use std::os::unix::fs::PermissionsExt;

    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let dir = tempfile::tempdir().unwrap();
    let movie = dir.path().join("film.mkv");
    std::fs::write(&movie, b"v1").unwrap();
    let counter = dir.path().join("calls.txt");
    let stub = dir.path().join("fake_python.py");
    let script = format!(
        "#!/usr/bin/env python3\n\\\n         import pathlib, sys\n\\\n         c = pathlib.Path(r'{}')\n\\\n         c.write_text((c.read_text() if c.exists() else '') + 'x')\n\\\n         out = sys.argv[3]\n\\\n         pathlib.Path(out).write_text('1\\\\n00:00:01,000 --> 00:00:02,000\\\\n[speech]\\\\n\\\\n')\n",
        counter.display()
    );
    std::fs::write(&stub, script).unwrap();
    std::fs::set_permissions(&stub, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::env::set_var(ENV_PYTHON, &stub);
    let cache = dir.path().join("cues.srt");

    let track0 = resolve_cues_detailed(&movie, None, None, &cache, true, 0.1, Some(0));
    assert_eq!(track0.origin, CueOrigin::Derived);
    assert_eq!(std::fs::read_to_string(&counter).unwrap().len(), 1);
    assert_eq!(
        track0.cues.as_ref().map(|c| c.path.clone()),
        Some(dir.path().join("cues.stt-0.1.a0.srt"))
    );

    let track1 = resolve_cues_detailed(&movie, None, None, &cache, true, 0.1, Some(1));
    assert_eq!(track1.origin, CueOrigin::Derived);
    assert_eq!(std::fs::read_to_string(&counter).unwrap().len(), 2);
    assert_eq!(
        track1.cues.as_ref().map(|c| c.path.clone()),
        Some(dir.path().join("cues.stt-0.1.a1.srt"))
    );

    let back = resolve_cues_detailed(&movie, None, None, &cache, true, 0.1, Some(0));
    assert_eq!(back.origin, CueOrigin::Derived);
    assert_eq!(
        std::fs::read_to_string(&counter).unwrap().len(),
        2,
        "switching back must reuse the preserved track cache"
    );

    std::fs::write(&cache, CUE).unwrap();
    let media = InputIdentity::capture(&movie).unwrap();
    write_cache_meta(&cache, "embedded", &movie, Some(&media), None, 0.1, None);
    let embedded = resolve_cues_detailed(&movie, None, None, &cache, true, 0.1, Some(1));
    assert_eq!(embedded.origin, CueOrigin::Embedded);
    assert_eq!(
        std::fs::read_to_string(&counter).unwrap().len(),
        2,
        "embedded subtitle cache must remain reusable across audio track changes"
    );
    std::env::remove_var(ENV_PYTHON);
}

#[cfg(unix)]
#[test]
fn verified_speech_to_text_cache_rebuilds_once_after_same_metadata_content_change() {
    use std::os::unix::fs::PermissionsExt;

    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let dir = tempfile::tempdir().unwrap();
    let movie = dir.path().join("film.mp4");
    std::fs::write(&movie, b"v1").unwrap();
    let mtime = std::fs::metadata(&movie).unwrap().modified().unwrap();
    let counter = dir.path().join("calls.txt");
    let stub = dir.path().join("fake_python.py");
    let script = format!(
        "#!/usr/bin/env python3\n\
         import pathlib, sys\n\
         c = pathlib.Path(r'{}')\n\
         c.write_text((c.read_text() if c.exists() else '') + 'x')\n\
         pathlib.Path(sys.argv[3]).write_text('1\\n00:00:01,000 --> 00:00:02,000\\n[speech]\\n\\n')\n",
        counter.display()
    );
    std::fs::write(&stub, script).unwrap();
    std::fs::set_permissions(&stub, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::env::set_var(ENV_PYTHON, &stub);
    let cache = dir.path().join("cache.srt");

    let media_a = InputIdentity::capture_verified(&movie).unwrap();
    let first =
        resolve_cues_with_media(&movie, Some(&media_a), None, None, &cache, true, 0.1, None);
    assert_eq!(first.origin, CueOrigin::Derived);
    assert_eq!(std::fs::read_to_string(&counter).unwrap().len(), 1);
    let hit =
        resolve_cues_with_media(&movie, Some(&media_a), None, None, &cache, true, 0.1, None);
    assert_eq!(hit.origin, CueOrigin::Derived);
    assert_eq!(std::fs::read_to_string(&counter).unwrap().len(), 1);

    std::fs::write(&movie, b"v2").unwrap();
    let file = std::fs::OpenOptions::new()
        .write(true)
        .open(&movie)
        .unwrap();
    file.set_times(std::fs::FileTimes::new().set_modified(mtime))
        .unwrap();
    let media_b = InputIdentity::capture_verified(&movie).unwrap();
    assert_eq!(media_a.size_bytes, media_b.size_bytes);
    assert_eq!(media_a.modified_unix_ms, media_b.modified_unix_ms);
    let rebuilt =
        resolve_cues_with_media(&movie, Some(&media_b), None, None, &cache, true, 0.1, None);
    assert_eq!(rebuilt.origin, CueOrigin::Derived);
    assert_eq!(std::fs::read_to_string(&counter).unwrap().len(), 2);
    let hit_b =
        resolve_cues_with_media(&movie, Some(&media_b), None, None, &cache, true, 0.1, None);
    assert_eq!(hit_b.origin, CueOrigin::Derived);
    assert_eq!(std::fs::read_to_string(&counter).unwrap().len(), 2);
    std::env::remove_var(ENV_PYTHON);
}

static ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[test]
fn cue_tuning_defaults_match_the_shipped_values() {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let t = resolve_cue_tuning(None, None).unwrap();
    assert_eq!(t, CueTuning::default());
    assert_eq!(t.pad_ms, movie_radio_goap::DEFAULT_DERIVED_CUE_PAD_MS);
    assert_eq!(
        t.evidence_floor,
        movie_radio_goap::DEFAULT_DERIVED_CUE_EVIDENCE_FLOOR
    );
}

#[test]
fn cue_tuning_flags_win_and_ranges_are_enforced() {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    std::env::set_var("MRPLAY_DERIVED_CUE_PAD_MS", "nope");
    assert_eq!(
        resolve_cue_tuning(Some(1_500), Some(0.3)).unwrap(),
        CueTuning {
            pad_ms: 1_500,
            evidence_floor: 0.3
        }
    );
    assert!(resolve_cue_tuning(Some(4_001), None).is_err());
    assert!(resolve_cue_tuning(None, Some(1.5)).is_err());
    assert!(resolve_cue_tuning(None, Some(-0.1)).is_err());
    std::env::remove_var("MRPLAY_DERIVED_CUE_PAD_MS");
}

#[test]
fn cue_tuning_env_empty_values_fall_back_to_defaults() {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    std::env::set_var("MRPLAY_DERIVED_CUE_PAD_MS", "");
    std::env::set_var("MRPLAY_DERIVED_CUE_EVIDENCE_FLOOR", "   ");
    assert_eq!(
        resolve_cue_tuning(None, None).unwrap(),
        CueTuning::default()
    );
    std::env::remove_var("MRPLAY_DERIVED_CUE_PAD_MS");
    std::env::remove_var("MRPLAY_DERIVED_CUE_EVIDENCE_FLOOR");
}

#[test]
fn cue_tuning_env_overrides_are_parsed_and_validated() {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    std::env::set_var("MRPLAY_DERIVED_CUE_PAD_MS", "1200");
    std::env::set_var("MRPLAY_DERIVED_CUE_EVIDENCE_FLOOR", "0.2");
    let t = resolve_cue_tuning(None, None).unwrap();
    assert_eq!(t.pad_ms, 1_200);
    assert!((t.evidence_floor - 0.2).abs() < f32::EPSILON);
    assert_eq!(resolve_cue_tuning(Some(100), None).unwrap().pad_ms, 100);
    std::env::set_var("MRPLAY_DERIVED_CUE_PAD_MS", "nope");
    assert!(resolve_cue_tuning(None, None).is_err());
    std::env::set_var("MRPLAY_DERIVED_CUE_PAD_MS", "9999");
    assert!(resolve_cue_tuning(None, None).is_err());
    std::env::remove_var("MRPLAY_DERIVED_CUE_PAD_MS");
    std::env::remove_var("MRPLAY_DERIVED_CUE_EVIDENCE_FLOOR");
}
