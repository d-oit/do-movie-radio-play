# Skill Evaluations

Executable, offline evaluation layer for the skill catalog in this directory.
Model-free checks run in ordinary PR CI; model-dependent behavior is opt-in and
never blocks PR CI.

## Layout

Per skill:

- `SKILL.md` — the skill playbook.
- `evals/evals.json` — model-dependent eval cases (`id`, `prompt`,
  `expected_output`, `files`, `assertions`). Human/agent review only; never run
  in ordinary CI.
- `evals/checks.json` — deterministic, offline assertion manifest. This is what
  CI runs.
- `evals/fixtures/` — fixture files declared by `checks.json` or `evals.json`.

## Running

```bash
python3 scripts/eval-skills.py                     # full catalog
python3 scripts/eval-skills.py --skill atomic-commit
python3 scripts/eval-skills.py --output analysis/validation/skill-evals.json
python3 scripts/eval-skills.py --strict-warnings     # warnings become failures
python3 scripts/eval-skills.py --include-model-evals # opt-in only
python3 scripts/test-eval-skills.py                  # evaluator unit tests
make skill-evals
```

Exit codes: `0` pass, `1` failures (or warnings under `--strict-warnings`),
`2` usage or configuration error (including missing, empty, or hidden-only
skill directories). A configuration error overwrites `--output` with an
invalid report (`"valid": false`, `"status": "error"`) so stale passing
reports cannot be mistaken for current results. Successful reports carry
`"valid": true`, so a report predating this marker is never read as a pass.

## Check kinds

| Kind | Assertion |
| ---- | --------- |
| `frontmatter` | Required frontmatter fields exist and are non-empty |
| `required_sections` | Markdown headings present in `SKILL.md` |
| `files_exist` | Skill-relative paths exist; prefix `repo:` for repo-root paths |
| `commands_exist` | Path-like tokens inside documented commands resolve on disk |
| `forbidden_patterns` | Regexes must NOT match any skill file |
| `required_patterns` | Regexes must match `SKILL.md` (or listed files) |
| `eval_manifest_valid` | `evals/evals.json` parses; every case has `id`, `prompt`, `expected_output`, non-empty `assertions` |
| `fixtures_exist` | Declared fixture paths exist relative to `evals/` |
| `links_valid` | Relative markdown links resolve (`scope: skill_md` restricts to `SKILL.md`) |
| `line_count_max` | `SKILL.md` stays within a line budget |
| `model_eval` | Opt-in, model-dependent; recorded, never executed in CI |

Universal validation (always on): `SKILL.md` exists, frontmatter with non-empty
`name`/`description`, relative links resolve, and backticked repo paths exist.
The path heuristic is reported as warnings so genuine stale references surface
without false-positive hard failures. Runtime output paths that legitimately do
not exist in the repository yet (e.g. `analysis/learnings/`) can be declared in
`evals/checks.json` via `"stale_reference_allow": [path prefixes]`; matching
references are then exempt from the stale-path warning.

## Adding an evaluation

1. Pick a high-impact skill (code changes, testing, maintenance, release
   workflows). Do not add generic skills without a repository use case.
2. Add `evals/checks.json` with explicit pass/fail assertions (see table above).
3. Add `evals/evals.json` for model-dependent behavior; keep it out of CI paths.
4. Place fixture files under `evals/fixtures/` and declare them in
   `checks.json` (`fixtures_exist`) and/or `evals.json` (`files`).
5. Run `python3 scripts/eval-skills.py --skill <name>` and
   `python3 scripts/test-eval-skills.py` locally before committing.

## Updating when a skill changes

When a skill's sections, scripts, commands, or referenced paths change, update
its `evals/checks.json` in the same PR. CI runs the fast skill checks whenever
`.agents/skills/**` or `scripts/eval-skills.py` change (`Quality Gate`
workflow, `Skill Evaluations` job). The scheduled `Validation Sweep` workflow
runs the full catalog with `--include-model-evals` and uploads
`analysis/validation/skill-evals-full.json`.
