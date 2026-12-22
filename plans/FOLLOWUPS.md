# Followup Issues

Pre-existing issues encountered during implementation runs that could not be fixed in scope.
Each entry includes file path, description, priority, and suggested approach.

**Created:** 2026-06-23
**Updated:** 2026-12-21 — Demucs separation veto holdout-confirmed; calibrated policy opt-in (#531)

## Open

| Path | Description | Priority |
|------|-------------|----------|
| `crates/movie-radio-voice/src/voice/openai_compatible_sidecar.rs` | Resolved 2026-11-30 (#485): renamed from `openai.rs`; provider id/registry key `openai` → `openai_compatible_sidecar`, env prefix `OPENAI_TTS_BASE_URL` → `OPENAI_COMPATIBLE_TTS_BASE_URL` (legacy prefix still read during a one-release compat window, new name wins). A bare `OPENAI_API_KEY` enables nothing (ADR-131). | Low |
| `Cargo.lock` (`qwen_tts` -> `candle-core` -> `zip 7.4.0`) | **RUSTSEC-2026-0429 (high), accepted risk with a documented ignore** in `deny.toml` and `.cargo/audit.toml` (2026-11-02). The advisory is `ZipArchive::extract` aborting on a symlink entry with a large declared size; fixed in `zip >= 9.0.0`. No upgrade path exists: `zip` is a non-optional `^7.2.0` dependency of `candle-core 0.9.2` (the newest 0.9.x), only `candle-core >= 0.11` accepts `zip ^9.1.3`, and `qwen_tts 0.1.1` (newest) requires `candle ^0.9`. The vulnerable entry point is not reachable: candle-core opens archives only through `ZipArchive::new` + `by_index`, never `extract()`, and this workspace never opens untrusted archives. **Remove the ignore once `qwen_tts` allows `candle-core 0.11`.** | Medium |
| `crates/movie-radio-goap/src/narrate/` | Resolved 2026-11-30 (#489, ADR-130 addendum): the structured LLM path is now the default whenever a provider credential is configured per ADR-131 (OpenRouter key present, or `ollama_local` backend) — no separate `narrator.llm.enabled` opt-in. Without a credential the template path is unchanged; provider failure falls back to labelled acoustic text with per-window provenance in `.llm-narration.json`. | Low |
| `crates/movie-radio-render/src/sfx/` | Resolved 2026-12-11 (#484): assembly layers clips from the optional `assets/sfx/<tag>/` library via per-segment `sfx_trigger`; selection order is pinned by tests (path-sorted index, stable candidate order), no library keeps the byte-identical pass-through (regression test), and the README documents layout, triggers and the `sound_effects` config. | Low |
| `config/profiles/*.json` | Resolved 2026-11-30 (#486, ADR-0133): the energy-fitted profiles (`legacy-optimized.json`, `modern-optimized.json`) were retired to `plans/research/profiles/` as archived sweep artifacts; sweep scripts read/write the archive location. Default config + Silero is the only supported production configuration. | Low |
| `crates/movie-radio-validation` / weekly sweep | The gate scores the detector alone; for films without subtitles the shipped path also applies whisper cues (leak 2-4% of narratable time vs 3-12% for the detector). `scripts/evaluate_cue_path.py` now measures detector + cues end to end, but the model sweep is opt-in (`run_cue_eval`) because faster-whisper adds ~3 min per film. | Low |
| `scripts/transcribe_cues.py` | Measured on the shipped path (detector + cues, pad 0.8 s, floor 0.1), derived cues leak 2.3-3.1% on the three films that informed tuning but **8.5% on the unseen Sprite Fright** in the earlier sweep report (7.99% on the current duration-gated path), above the 5% floor; only 289 s of that 630 s film is even narratable to Silero. The duration-blind evidence gate was one cause and is fixed, but the rest is dialogue that *both* signals missed: the shipped rule already requires detector and cues to agree on non-speech (`subtract_cues`), and a second, more sensitive Silero pass adds at most 0.4 pp (`scripts/research/double_veto.py`). Every dependency-free lever is now measured and exhausted: operating point (36-setting sweep), a second more sensitive model pass (0.4 pp, `scripts/research/double_veto.py`), integer pad (reaches 4.3% only at 4 s, for 15 pp of coverage, and only by fitting the holdout — `scripts/research/pad_curve.py`), and gap-filling between cues (leaks more than uniform padding). Closing the gap needs an independent signal — a different ASR model or a dialogue/music separator — not another operating point of the current two. Leak is coupled to coverage (narrating less always lowers the ratio), so any target must be read against retained narratable time. Top quality lever for unsubtitled films. Opt-in separation veto exists (#481): `scripts/research/demucs_vocals.py` writes a Demucs vocals-stem activity track, `radio-play --separation-track` removes its speech spans from gaps, and `evaluate_cue_path.py film --separation-track` scores `detector_cues_separation`. **Measured 2026-12-18 (#529):** on the current path the baseline is 7.99% leak / 156.07 s retained; default `htdemucs` at -40 dB drops leak to 0.99% (0.68 s) but retains only 67.94 s (23.55% of narratable) after vetoing 101.0 s. An exploratory threshold sweep found -25 dB is the most permissive sweep point under 5% leak (4.29%, 105.16 s retained, 59.74 s vetoed); -30 dB gives 2.52% / 89.03 s retained. The veto closes the leak gap at a heavy retention cost, and a threshold chosen on Sprite Fright would fit the holdout. Details: `analysis/validation/cue-path-separation-sprite.json`. **Dev per-span loss (2026-12-18, #531):** on Elephants Dream, Demucs at -40 dB vetoed 39.96 s of 322.46 s candidate narration: 3.77 s useful dialogue veto, 36.19 s non-dialogue bleed (11.49% of baseline retained); 143 loss spans, 17.81 s of bleed >5 s from any cue and 12.85 s at peak >= -20 dB. **Non-binary policy sweep (2026-12-19, #531, dev):** 40 policies evaluated on Elephants Dream; best dev efficiency is `min_peak_-20dB + max_cue_gap_10s` (leak 1.28%, retained 307.47 s vs binary 278.80 s, vetoed 11.00 s, useful 3.48 s, bleed 7.52 s); single-feature alternatives retain 300.57 s (`min_peak_-20dB`) and 308.97 s (`max_cue_gap_1s`). **Dev-only calibration (2026-12-20, #531):** fine-grid calibration (330 policies) selected `min_peak_db=-18` + `max_cue_gap_s=10` + `edge_trim_ms=0` (median of a 5-point plateau over gap 6-15 s): leak 1.28%, retained 308.25 s (+29.45 s vs binary), vetoed 10.22 s = 3.48 s useful + 6.74 s bleed; medium/high-retention operating points retained 311.19 s and 314.62 s; selected policy dominated binary on 5/5 temporal folds. **Holdout confirmation (2026-12-21, #531):** on Sprite Fright, calibrated balanced gives 0.39% leak / 66.34 s retained vs binary 0.44% / 54.90 s and no-veto 8.45% / 117.59 s (51.25 s bleed still lost); medium 75.11 s at 2.83%, high-retention 72.87 s at 2.92%, shortlist gap 1 s 77.35 s at 3.43%. The calibrated policy is exposed only via explicit `radio-play --separation-policy calibrated` (env `MRPLAY_SEPARATION_POLICY`); `--separation-track` stays opt-in and the default policy remains `binary`. Details: `plans/research/separation-loss-dev.md`, `analysis/validation/separation-loss-elephants-dream-dev.json`, `plans/research/separation-policy-dev.md`, `analysis/validation/separation-policy-elephants-dream-dev.json`, `plans/research/separation-calibration-dev.md`, `analysis/validation/separation-calibration-elephants-dream-dev.json`, `plans/research/separation-holdout-confirmation.md`, `analysis/validation/separation-confirmation-sprite-holdout.json`. | High |
| `scripts/evaluate_cue_path.py` | Fixed a measurement flaw (2026-11-02): it credited the whole non-dialogue timeline as narratable, ignoring that the pipeline only narrates detector non-voice minus cues, which overstated leakage (Sprite Fright 11.3% -> 8.5% at the same pad). It now takes `--detector-timeline` and labels rows `detector_plus_cues` or `cue_only_upper_bound`; every quoted figure must name its mode, because the dev-selected pad itself moved (0.8 s -> 0.3 s) when the denominator changed. | Medium |
| `scripts/fetch_test_assets.sh` | Resolved 2026-11-30 (#487): the script takes `--profile test|coverage|bench|all` (default `all`); per-profile asset lists and per-asset criticality mean only assets a job actually consumes can abort it (`Test` → `test`, `Code Coverage` → `coverage`, `Benchmarks` → `bench`, validation sweeps keep `all`). The sintel SRT truth row in `plans/040-validation/MOVIES.md` remains marked manual-only (no public truth source exists). | Low |
| `crates/movie-radio-pipeline/src/pipeline/decode/symphonia.rs` | Resolved 2026-11-30 (#488): a stateful sinc `StreamingResampler` (persistent rubato kernel, 4096-frame working block) now serves `high-quality-resample` builds, and the incremental symphonia chunk path is enabled in all builds — chunked and whole-buffer output agree because the sinc window slides over one continuous input history. | Low |
| `crates/movie-radio-goap/src/actions/assemble_action.rs` | Assembly now streams the mix to a temp raw `f32` file, masters from it with `master_file_to_wav`, and verifies preservation through `RawF32Source` windows, so the stage no longer holds a full-length mix. Measured with `bash scripts/benchmark-memory.sh`: at a 30 min mono 16 kHz source, peak RSS is 237 MB buffered versus 134 MB streaming — the remaining buffer is the decoded `ctx.original_audio`, plus the SFX track when effects exist. Update 2026-12-11 (#418): the decoded source is already file-backed (`OriginalAudio`), and `tag`/`validate` tagging, checkpoint restore of the decoded source and assembled mix, and the output decode check in `verify_quality` now read windows or spool to disk instead of decoding whole tracks. Resolved 2026-12-16 (#524): SFX is summed per streaming chunk instead of materializing a full-length track, synthesized narration is spooled to temporary raw-f32 sources, checkpoint WAVs are written from the spool, and restored runs keep narration metadata and file paths instead of loading every clip. | Medium |
## Resolved

| File/Path | Description | Resolution |
|-----------|-------------|------------|
| `crates/movie-radio-goap/src/actions.rs` / `handlers/cues.rs` | Cue tuning was advisory only: `DERIVED_CUE_PAD_MS = 800` hardcoded and no evidence floor passed, so the sweep's selected config could never ship | Pad and floor are now config: `--derived-cue-pad-ms` / `--derived-cue-evidence-floor` (or `MRPLAY_DERIVED_CUE_PAD_MS` / `MRPLAY_DERIVED_CUE_EVIDENCE_FLOOR`), defaults unchanged (800 ms / 0.1); the sweep emits a paste-ready snippet (#482) |
| `crates/movie-radio-voice/src/voice/orpheus.rs` | llama-cpp-2 0.1.158 (PR #373) removed `model.str_to_token`/`AddBos`/`is_eog_token`, failing Clippy and Local TTS CI | Migrated to `model.vocab().tokenize(.., add_special=true, parse_special=true)` and `vocab.is_eog`; flags verified against 0.1.157; `clippy` + `test --features local-tts` pass (2026-10-10) |
| `crates/movie-radio-pipeline/src/voice_clone.rs` | Reference clips were picked with the energy engine, which finds no speech on Sintel: 0% speech references, runaway XTTS takes, 12/41 narrations dropped | Candidate extraction uses the preferred (Silero) detector; XTTS shim trims references to speech and bounds/reseeds takes (PR #379) |
| `crates/movie-radio-validation/src/compare.rs` | `timeline validate` speech metrics were vacuous (0/0 = 1.0) | Speech derived from the film length when neither side has speech segments (PR #374) |
| `crates/movie-radio-pipeline/src/pipeline/speech_evidence.rs:43-47` | Slice-index panic when a segment timestamp exceeds the decoded frame count: `end_idx` became `start_idx + 1 > frames.len()` before slicing | Clamped like twin impl in `pipeline/segmenter/confidence.rs:53-58`; regression tests added (PR #223, 3efca37). Briefly reverted by stale-base direct push; re-restored in #229 |
| `crates/movie-radio-pipeline/src/pipeline/chunked.rs` | Chunked extraction segmented each chunk independently, so spans crossing a boundary were re-derived and results depended on `chunk_duration_sec` | Streams decode/VAD and accumulates per-frame state, then runs the shared post-VAD stages once over the full timeline; `chunk_equivalence` is now a live test (#418) |
| `crates/movie-radio-voice/src/voice/openai.rs:91` | Sole library-code `.expect()` in the workspace (`last_err.expect("retry loop runs at least once")`) | Match on `last_err`: `Some(err)` chains transport error with endpoint context; `None` arm bails typed (PR #228) |
| `crates/movie-radio-voice/src/voice/modal.rs:54-63` | Response parsed as WAV via blind 44-byte header skip; no container validation | RIFF chunk-table parser: magic + fmt (PCM/mono/16-bit) validation, bounds-checked data chunk, padding tolerance; malformed responses fall through provider chain (PR #228) |
| `crates/movie-radio-goap/src/gaps.rs:48,149,165` | `segments.len() - 1` underflow on empty slices; u64 duration subtraction underflow on inverted segments | Index bounds guard in dialogue-proximity/environment helpers; `saturating_sub` durations (PR #228) |
| `crates/movie-radio-verification/src/verification/analysis.rs` | 505 LOC, exceeded `MAX_SOURCE_FILE_LOC=500` (introduced by #204 perf fusion) | Resolved by #224 spectral-flux rewrite (now 464 LOC, 2026-08-26) |
| `.agents/skills/dora-report/generate.sh:15` | shellcheck SC2038 (`find \| xargs` without `-print0/-0`) blocked quality gate | Fixed with `-print0 \| xargs -0` (2026-08-26) |
| Local workspace builds | `llama-cpp-sys-2` bindgen failed: `'stdbool.h' file not found` (libclang present without resource headers); `alsa-sys` failed without system ALSA headers — blocked local voice/goap/timeline builds and full quality gate | Env-only fix, no repo change: `LIBCLANG_PATH=/usr/lib/llvm-18/lib BINDGEN_EXTRA_CLANG_ARGS="-isystem /usr/lib/gcc/x86_64-linux-gnu/13/include" PKG_CONFIG_PATH=<user-dir with extracted alsa.pc>` (2026-08-26) |
| `tests/` (repo root) | Orphaned integration tests from pre-workspace layout (`voice_integration_tests.rs` references the nonexistent `movie_nonvoice_timeline` package). Not compiled by any workspace member; misleading and unbuildable. | Deleted (13 files); stale CI `paths-filter` globs (`src/**`, `tests/**`) removed; broken `arch` sensor (referenced nonexistent `tests/arch_fitness.rs`) dropped from `scripts/harness-check.sh` |
| `src/` (repo root) | Dead legacy tree from pre-workspace layout (`main.rs`, `lib.rs`, `pipeline/`, `voice/`, `verification/`, …). Referenced by **no** package manifest — workspace members are `crates/*` + `benchmarks`. Contains stale duplicates of live logic (e.g. old `compute_rms`/`compute_zcr`). | Deleted (70 files, ~12k LOC); verified no references in scripts/, CI, benchmarks, docs |
| `movie-radio-goap/src/actions.rs` all-skipped semantics | All narrations failing returned `Ok(())` → exit-0 narration-less output | Bail when scripts exist and every synthesis failed |
| `movie-radio-goap/src/actions.rs:279` zip misalignment | Script→audio pairing shifted after middle-item failure | `narration_audio: Vec<Option<_>>` aligned with scripts by construction; assemble skips `None` |
| `movie-radio-voice` per-provider text caps | Global 10k cap exceeded provider capabilities, failing late inside providers | Orchestrator checks `capabilities().max_text_length` pre-dispatch and falls through the chain; goap direct-dispatch caller guards too |
| `crates/movie-radio-timeline/src/config.rs` env rate validation | `TIMELINE_SAMPLE_RATE` accepted any non-zero value; out-of-range surfaced only per-request later | Range-checked 8_000..=48_000 in `apply_env_overrides` |
| `crates/movie-radio-goap/src/narrate.rs` (now `narrate/mod.rs`) | Narration generator emitted content-free filler ("Stille."/"Pause.") for most gaps: `extract_context` never read the gap segment's own detected tags (only unrelated neighbouring gaps in the persisted, inversion-only timeline), and the filler phrases were double-weighted in the old hash-selected template pool | Grounded `generate_text` in the gap's own tags per German ARD/MDR audio-description + DCMP/W3C standards; added a runtime guardrail (`reject_banned_filler`) that substitutes a safe fallback if text ever collapses to a banned filler phrase; regression tests. See [ADR-128](adr/0128-audio-description-standards.md) (PR #345, issue #344) |
| `crates/movie-radio-pipeline/src/voice_clone.rs` | `voice samples` returned zero candidates on real movies: a dialogue span had to fit entirely within `[min_sample_seconds, 15s]`, so any continuous scene longer than 15s (the norm) was dropped outright | Tile every span into consecutive ≤15s clips instead of requiring the whole span to fit in one window; regression test (PR #343, issue #342) |

## Resolved (historical)

All 4 LOC violations have been resolved by splitting files into submodules:

| Original File | Lines | Resolution | New Files |
|---------------|-------|------------|-----------|
| `movie-radio-learning/src/database.rs` | 810 | Split into module directory | `mod.rs` (96), `types.rs` (74), `queries.rs` (237), `migration.rs` (92), `tests.rs` (334) |
| `movie-radio-verification/src/verification/mod.rs` | 565 | Extracted determine.rs + tests | `mod.rs` (407), `determine.rs` (89), `tests.rs` (80) |
| `movie-radio-pipeline/src/pipeline/segmenter.rs` | 541 | Split into module directory | `mod.rs` (182), `speech.rs` (171), `nonvoice.rs` (150), `merge.rs` (62) |
| `movie-radio-pipeline/src/pipeline/mod.rs` | 527 | Extracted filters.rs + benchmark.rs | `mod.rs` (475), `filters.rs` (41), `benchmark.rs` (25) |

Also fixed: `scripts/quality_gate.sh` LOC scan updated from `src/` to `crates/` (post-restructure).

## Intermittent CI tests (2026-12-02 audit)

Scope: 500 recent Quality Gate and sweep runs contained 48 failures. No run had been
re-run (every attempt was 1), so flakiness was identified by matching failing job names
across commits, then each candidate was stress-tested locally. Reproductions below were
run against the pre-fix code and repeated against the merged code under the same
conditions.

### Fixed (#500, squash `0cec50b`)

- `planner::tests::test_radio_play_pipeline_plan`
  (`crates/movie-radio-goap/src/planner.rs`)
  - Root cause: asserted `duration.as_millis() < 10`. The goal search is deterministic;
    only the wall-clock bound depends on machine load, so a correct search fails on a
    busy runner.
  - Reproduced: 10 of 40 runs failed at `--test-threads=128` with background CPU load,
    panicking at `planner.rs:155` with `Planning overhead should be < 10ms`; 2 of 25 at
    default parallelism.
  - Fix: assert plan contents and that a repeated search returns the identical plan.
    After: 0 of 40 under the same stress.

- `scripts/test-quality-gate-fix.sh` (test 5)
  - Root cause: the self-test ran the real `quality_gate.sh` with the repository root as
    its working directory. That gate enforces repository-wide invariants, notably the
    500-line source cap, so the test failed whenever any unrelated source file grew past
    the limit, which it never intended to cover.
  - Reproduced: passes on a clean tree; with one 520-line file present it prints
    `❌ 5. Successful fix and recheck: expected exit code 0, got 1` and
    `[FAIL] LOC: 1 files exceed 500 lines`. The same signature appears in 12 recent runs
    (41713305021, 41803631230, 42096504181, 43575440476, 46496325392, 46512541384 and
    six more).
  - Fix: build a minimal fixture tree and run the gate there. After: passes on a clean
    tree and with the same 520-line file present.

No retries, skips, `#[ignore]` markers, or serialization crates were added; the change is
two files (+33/−19).

### Could not reproduce (left unchanged)

- `narrate::visual::tests::provider_timeout_falls_back` (1 s timeout against a 1.5 s
  provider): never failed in 20 runs, including single-core starvation via `taskset`.
- Environment-variable tests in `handlers/cues.rs`, `production/manifest`, the VAD
  engines, Freesound, and the voice sidecars: 12 repeated parallel runs per crate, all
  green. No cross-test interference: each uses a distinct variable name, and `redact()`
  is only reached from its own test.

### Ruled out as non-flakes

- `items_after_test_module` (clippy) and the markdown-lint findings were genuine defects
  on their branches, not timing-dependent.
- Missing media fixtures and `cargo run could not determine which binary to run` in the
  validation/optimization sweeps were already fixed upstream (per-job asset fetching,
  `--bin timeline` in `scripts/benchmark.sh`).
- `install-system-deps` apt timeouts were runner infrastructure, not test logic.
