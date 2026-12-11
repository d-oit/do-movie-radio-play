# AGENTS.md

## Named Constants
```bash readonly
DEFAULT_SAMPLE_RATE_HZ=16000
DEFAULT_FRAME_MS=20
MAX_SOURCE_FILE_LOC=500
MAX_LINES_AGENTS_MD=150
```

## Domain Concepts
- **Timeline Segment**: Identified audio interval classified as speech or non-voice (gap) with confidence scores and acoustic tags.
- **GOAP Pipeline**: Goal-Oriented Action Planning for automated radio play production (gap detection, narration generation, TTS synthesis, audio mixing).
- **Active Learning**: SQLite-backed threshold adaptation and profile calibration from user review feedback.
- **Sound Effects**: Optional offline clip library `assets/sfx/<tag>/<clip>.{wav,mp3,flac,ogg}` layered by per-segment `sfx_trigger`; deterministic selection, no library means unchanged pass-through (README "Sound Effects").

## Architecture Decisions
- **Workspace Crates**: Modular Rust workspace separating types, pipeline, TTS voice providers, GOAP planner, learning, verification, render, I/O, validation, and timeline CLI.
- **Single Source of Truth**: Profile configurations drive threshold parameters; `VERSION` file drives versioning.

## Secret Scanning Policy
Gitleaks secret scanning is enforced via `.gitleaks.toml`. Never commit secrets or credentials.

## Version Policy
The `VERSION` file in the root is the single source of truth. Never edit version strings inline in source files.

## Repository Map
| Directory | Purpose |
| ----------- | --------- |
| `crates/movie-radio-types/` | Shared types (Frame, Segment, Metrics, Emotion, AudioOutput) |
| `crates/movie-radio-pipeline/` | VAD, framing, segmentation, features, tags, prompts, decode |
| `crates/movie-radio-voice/` | TTS providers (Kokoro, Orpheus, ElevenLabs, Modal, etc.) |
| `crates/movie-radio-goap/` | GOAP planner, actions, orchestrator, gaps, narrate, assemble |
| `crates/movie-radio-learning/` | Calibration, adaptive thresholds, libsql database |
| `crates/movie-radio-verification/` | Spectral verification, fingerprinting, extractor |
| `crates/movie-radio-render/` | Audio mixing, AGC, spatial panning, reverb, mastering profiles/loudness/true-peak reports |
| `crates/movie-radio-io/` | JSON, EDL, VTT, WAV I/O utilities |
| `crates/movie-radio-validation/` | Validation, comparison, SRT parsing, synthetic fixtures |
| `crates/movie-radio-timeline/` | Binary crate (CLI, handlers, config) |
| `scripts/` | Quality gate, benchmarks, validation, optimization |
| `plans/` | ADRs, roadmaps, and status reports |
| `.agents/skills/` | Reusable skill playbooks |

## Quick Reference
| Task | Command |
| ------ | --------- |
| Dev Env Setup | `bash scripts/setup-dev-env.sh` |
| Build | `cargo build --workspace` |
| Test | `cargo test --workspace` |
| Fast Feedback Loop | `bash scripts/harness-check.sh feedback` |
| Verification Loop | `bash scripts/harness-check.sh verification` |
| Release Preflight | `bash scripts/harness-check.sh release` |
| Quality Gate | `RUSTUP_TOOLCHAIN=stable-x86_64-unknown-linux-gnu bash scripts/quality_gate.sh` |
| Docs Update | `bash scripts/update-all-docs.sh` |
| Commit | `bash scripts/ai-commit.sh` |
| Skill Evals | `make skill-evals` |

## Harness Sensors (`do-harness.toml`)
- **Setup**: `do-harness.toml` defines repo sensor mappings for `feedback`, `verification`, `release`, `benchmarks`, and `audio_integration`.
- **Agent Loop**: Use `scripts/harness-check.sh <signal_set>` (`feedback`, `verification`, `release`) for fast, structured feedback.
- **Recovery**: If a sensor fails or reports missing prerequisites, check fix hints or run `bash scripts/doctor.sh`. CI remains the merge-blocking source of truth.

## Rules
- **Verification**: `bash scripts/quality_gate.sh` must pass with zero warnings.
- **Lint**: Always run `cargo fmt --check && cargo clippy --workspace --all-targets --all-features -- -D warnings`.
- **Atomic Commits**: Use `bash scripts/ai-commit.sh` or `bash scripts/quality_gate.sh && git add -A && git commit`.
- **No unwrap() or expect()** in `crates/*/src/`. Use `Result` and `?`.
- **MAX_SOURCE_FILE_LOC**: Limit Rust source files to 500 lines.
- **Secret Scanning**: Gitleaks enforcement via `.gitleaks.toml`.
- **Root Cleanliness**: Never commit test fixtures or runtime-output files to the repository root.
- **Deterministic output**: All pipeline stages must produce deterministic output for identical inputs.
- **Pre-existing issues**: Address pre-existing warnings or document in `plans/FOLLOWUPS.md`.
- **LLM providers**: Only OpenRouter, Ollama, or merge.dev. Never add a direct OpenAI/Anthropic endpoint or key; route through `movie_radio_types::llm_policy` (ADR-131).
- **Narration content**: Any code generating narration/gap-filling text must describe actual detected content (grounded in segment tags/context) — never content-free filler (e.g. bare "Stille."/"Pause."). See [ADR-128](plans/adr/0128-audio-description-standards.md) and [`.agents/skills/audio-description-writer/SKILL.md`](.agents/skills/audio-description-writer/SKILL.md).

## Skill Evaluations
- `.agents/skills/*/evals/checks.json` defines deterministic, offline evals run by `scripts/eval-skills.py`; model-dependent evals in `evals.json` are opt-in only. See [`.agents/skills/EVALS.md`](.agents/skills/EVALS.md).

## Skill Activation Policy
- Non-voice segmentation: Load [`.agents/skills/nonvoice-segmentation/SKILL.md`](.agents/skills/nonvoice-segmentation/SKILL.md)
- CPU VAD parameters: Load [`.agents/skills/audio-vad-cpu/SKILL.md`](.agents/skills/audio-vad-cpu/SKILL.md)
- Self-learning calibration: Load [`.agents/skills/self-learning-calibration/SKILL.md`](.agents/skills/self-learning-calibration/SKILL.md)

## Agent Coordination References
- [.agents/ORCHESTRATION.md](.agents/ORCHESTRATION.md)
- [.agents/skills/agent-coordination/SKILL.md](.agents/skills/agent-coordination/SKILL.md)
- [.agents/skills/agent-coordination/PARALLEL.md](.agents/skills/agent-coordination/PARALLEL.md)

## Standard Workflow Loop
All human and agent-driven development must follow this standard "plan → execute → review" loop:
1. **Plan**: Propose/select an issue before editing code using GitHub issue templates.
2. **Execute**: Create/update the plan, then write code in minimal, atomic commits using `scripts/ai-commit.sh`.
3. **Review**: Ensure general correctness and verify code by running `scripts/quality_gate.sh` and workspace tests.

## Active Learning & Calibration Loop
For any calibration/VAD verification task:
- Always check priority review candidates first using active learning filters.
- Ensure profile changes are registered as experiments with unique `profile_id` and incremented `version` fields.

## Triage
Maintain zero open issues/PRs. A weekly reminder workflow (`.github/workflows/triage-reminder.yml`) flags stale items — triage them promptly.

## Template Sync
| Pattern | Status | Notes |
| --------- | ------ | ----- |
| Secret Scanning Enforcement | Adopted | `.gitleaks.toml` present |
| Named Constants | Adopted | `bash readonly` block above |
| `./scripts/ai-commit.sh` Helper | Adopted | Available in `scripts/ai-commit.sh` |
| `agents-docs/VERSION.md` Single-Source | Adopted | Root `VERSION` file is single source of truth |
| `MAX_LINES_AGENTS_MD=150` Guard | Adopted | Enforced at 150 lines (currently <= 115) |
| Skill Frontmatter Rule | Adopted | Verified in all `.agents/skills/*/SKILL.md` |
| Agent Config Dirs | Adopted | `.jules/`, `.opencode/`, `.qwen/` present |
| `update-all-docs.sh` | Adopted | Available in `scripts/update-all-docs.sh` |
