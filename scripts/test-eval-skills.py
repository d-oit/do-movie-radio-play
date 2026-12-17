#!/usr/bin/env python3
"""Unit tests for scripts/eval-skills.py (offline, deterministic)."""

import contextlib
import importlib.util
import io
import json
import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parent.parent
EVAL_SCRIPT = REPO_ROOT / "scripts" / "eval-skills.py"
AGENT_VALIDATOR = REPO_ROOT / "scripts" / "validate-agent-entrypoints.sh"

FORBIDDEN_PATTERN = r"chmod 777 /"

VALID_SKILL_MD = """---
name: sample-skill
description: A valid sample skill used by the evaluator tests.
category: testing
---

# Sample Skill

## When to use

- When the sample fixture is needed.

## Rationalizations

None documented.

## Red Flags

- Ignoring the fixture contract.

See [the reference](references/guide.md).
"""

VALID_CHECKS = {
    "schema_version": 1,
    "skill_name": "sample-skill",
    "timeout_seconds": 30,
    "checks": [
        {"id": "frontmatter-required", "kind": "frontmatter", "required_fields": ["name", "description"]},
        {"id": "required-sections", "kind": "required_sections", "sections": ["## Red Flags"]},
        {"id": "entrypoint-exists", "kind": "files_exist", "paths": ["references/guide.md", "repo:AGENTS.md"]},
        {"id": "no-unsafe-guidance", "kind": "forbidden_patterns", "patterns": [FORBIDDEN_PATTERN]},
        {"id": "naming-documented", "kind": "required_patterns", "patterns": ["fixture"]},
        {"id": "eval-manifest-valid", "kind": "eval_manifest_valid"},
    ],
}

VALID_EVALS = {
    "skill_name": "sample-skill",
    "evals": [
        {
            "id": 1,
            "prompt": "Run the sample task",
            "expected_output": "The agent follows the documented workflow",
            "files": ["evals/fixtures/input.json"],
            "assertions": ["The agent uses the fixture"],
        }
    ],
}


def run_eval(*cli_args: str) -> subprocess.CompletedProcess:
    return subprocess.run(
        [sys.executable, str(EVAL_SCRIPT), *cli_args],
        capture_output=True,
        text=True,
        cwd=REPO_ROOT,
    )


class EvalSkillsTestCase(unittest.TestCase):
    def setUp(self) -> None:
        self._tmp = tempfile.TemporaryDirectory()
        self.root = Path(self._tmp.name) / ".agents" / "skills"
        (self.root / "sample-skill" / "references").mkdir(parents=True)
        (self.root / "sample-skill" / "evals" / "fixtures").mkdir(parents=True)
        skill_dir = self.root / "sample-skill"
        (skill_dir / "SKILL.md").write_text(VALID_SKILL_MD, encoding="utf-8")
        (skill_dir / "references" / "guide.md").write_text("# Guide\n", encoding="utf-8")
        (skill_dir / "evals" / "evals.json").write_text(json.dumps(VALID_EVALS), encoding="utf-8")
        (skill_dir / "evals" / "checks.json").write_text(json.dumps(VALID_CHECKS), encoding="utf-8")
        (skill_dir / "evals" / "fixtures" / "input.json").write_text("{}\n", encoding="utf-8")

    def tearDown(self) -> None:
        self._tmp.cleanup()

    def patch_skills_dir(self) -> None:
        spec = importlib.util.spec_from_file_location("eval_skills", EVAL_SCRIPT)
        module = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(module)
        module.SKILLS_DIR = self.root
        self.module = module

    def report_for(self, *cli_args: str) -> dict:
        out = Path(self._tmp.name) / "latest-report.json"
        self.module.main([*cli_args, "--output", str(out)])
        return json.loads(out.read_text(encoding="utf-8"))

    def sample(self, report: dict) -> dict:
        return next(s for s in report["skills"] if s["skill"] == "sample-skill")

    def test_valid_skill_passes(self) -> None:
        self.patch_skills_dir()
        self.assertEqual(self.sample(self.report_for())["status"], "pass")

    def test_malformed_frontmatter_fails(self) -> None:
        skill_dir = self.root / "sample-skill"
        text = (skill_dir / "SKILL.md").read_text(encoding="utf-8")
        (skill_dir / "SKILL.md").write_text(text.replace("name: sample-skill\n", ""), encoding="utf-8")
        self.patch_skills_dir()
        sample = self.sample(self.report_for())
        self.assertEqual(sample["status"], "fail")
        self.assertTrue(any(c["kind"] == "frontmatter" and c["status"] == "fail" for c in sample["checks"]))

    def test_missing_referenced_file_fails(self) -> None:
        (self.root / "sample-skill" / "references" / "guide.md").unlink()
        self.patch_skills_dir()
        sample = self.sample(self.report_for())
        self.assertEqual(sample["status"], "fail")
        self.assertTrue(any(c["kind"] == "files_exist" and c["status"] == "fail" for c in sample["checks"]))

    def test_broken_relative_link_fails(self) -> None:
        skill_dir = self.root / "sample-skill"
        text = (skill_dir / "SKILL.md").read_text(encoding="utf-8")
        (skill_dir / "SKILL.md").write_text(text.replace("(references/guide.md)", "(references/missing.md)"), encoding="utf-8")
        self.patch_skills_dir()
        sample = self.sample(self.report_for())
        self.assertEqual(sample["status"], "fail")
        self.assertTrue(any(c["kind"] == "links_valid" and c["status"] == "fail" for c in sample["checks"]))

    def test_failing_required_section_fails(self) -> None:
        skill_dir = self.root / "sample-skill"
        text = (skill_dir / "SKILL.md").read_text(encoding="utf-8")
        (skill_dir / "SKILL.md").write_text(text.replace("## Red Flags", "## Dropped Section"), encoding="utf-8")
        self.patch_skills_dir()
        sample = self.sample(self.report_for())
        self.assertEqual(sample["status"], "fail")
        self.assertTrue(any(c["kind"] == "required_sections" and c["status"] == "fail" for c in sample["checks"]))

    def test_stale_reference_allow_suppresses_expected_absent_paths(self) -> None:
        skill_dir = self.root / "sample-skill"
        text = (skill_dir / "SKILL.md").read_text(encoding="utf-8")
        (skill_dir / "SKILL.md").write_text(
            text + "\nRuntime outputs: `analysis/learnings/latest.json` and `scripts/does-not-exist.sh`.\n",
            encoding="utf-8",
        )
        checks = dict(VALID_CHECKS)
        checks["stale_reference_allow"] = ["analysis/learnings/"]
        (skill_dir / "evals" / "checks.json").write_text(json.dumps(checks), encoding="utf-8")
        self.patch_skills_dir()
        sample = self.sample(self.report_for())
        self.assertEqual(sample["status"], "warn")
        warnings = [c for c in sample["checks"] if c["kind"] == "stale_reference" and c["status"] == "warn"]
        self.assertEqual(len(warnings), 1)
        self.assertIn("does-not-exist.sh", warnings[0]["detail"])

    def test_stale_reference_is_warning_not_failure(self) -> None:
        skill_dir = self.root / "sample-skill"
        text = (skill_dir / "SKILL.md").read_text(encoding="utf-8")
        (skill_dir / "SKILL.md").write_text(text + "\nSee `scripts/does-not-exist.sh`.\n", encoding="utf-8")
        self.patch_skills_dir()
        sample = self.sample(self.report_for())
        self.assertEqual(sample["status"], "warn")
        self.assertTrue(any(c["kind"] == "stale_reference" and c["status"] == "warn" for c in sample["checks"]))

    def test_strict_warnings_turns_warning_into_failure(self) -> None:
        skill_dir = self.root / "sample-skill"
        text = (skill_dir / "SKILL.md").read_text(encoding="utf-8")
        (skill_dir / "SKILL.md").write_text(text + "\nSee `scripts/does-not-exist.sh`.\n", encoding="utf-8")
        self.patch_skills_dir()
        sample = self.sample(self.report_for("--strict-warnings"))
        self.assertEqual(sample["status"], "fail")

    def test_forbidden_pattern_fails(self) -> None:
        skill_dir = self.root / "sample-skill"
        text = (skill_dir / "SKILL.md").read_text(encoding="utf-8")
        (skill_dir / "SKILL.md").write_text(text.replace("- When the sample fixture is needed.", "- Never do `chmod 777 /`; it is unsafe."), encoding="utf-8")
        self.patch_skills_dir()
        sample = self.sample(self.report_for())
        self.assertEqual(sample["status"], "fail")
        self.assertTrue(any(c["kind"] == "forbidden_patterns" and c["status"] == "fail" for c in sample["checks"]))

    def test_missing_declared_fixture_fails(self) -> None:
        (self.root / "sample-skill" / "evals" / "fixtures" / "input.json").unlink()
        checks = dict(VALID_CHECKS)
        checks["checks"] = list(VALID_CHECKS["checks"]) + [
            {"id": "declared-fixtures-exist", "kind": "fixtures_exist", "paths": ["fixtures/input.json"]}
        ]
        (self.root / "sample-skill" / "evals" / "checks.json").write_text(json.dumps(checks), encoding="utf-8")
        self.patch_skills_dir()
        sample = self.sample(self.report_for())
        self.assertEqual(sample["status"], "fail")
        self.assertTrue(any(c["kind"] == "fixtures_exist" and c["status"] == "fail" for c in sample["checks"]))

    def test_model_eval_skipped_by_default_and_never_blocks(self) -> None:
        checks = dict(VALID_CHECKS)
        checks["checks"] = list(VALID_CHECKS["checks"]) + [
            {"id": "live-behavior", "kind": "model_eval", "description": "LLM-judged run", "prompt": "x", "assertions": ["y"]}
        ]
        (self.root / "sample-skill" / "evals" / "checks.json").write_text(json.dumps(checks), encoding="utf-8")
        self.patch_skills_dir()
        sample = self.sample(self.report_for())
        self.assertEqual(sample["status"], "pass")
        self.assertEqual(next(c for c in sample["checks"] if c["id"] == "live-behavior")["status"], "skip")
        sample_optin = self.sample(self.report_for("--include-model-evals"))
        self.assertEqual(sample_optin["status"], "pass")

    def test_unknown_check_kind_fails_loudly(self) -> None:
        checks = dict(VALID_CHECKS)
        checks["checks"] = list(VALID_CHECKS["checks"]) + [{"id": "mystery", "kind": "telepathy"}]
        (self.root / "sample-skill" / "evals" / "checks.json").write_text(json.dumps(checks), encoding="utf-8")
        self.patch_skills_dir()
        sample = self.sample(self.report_for())
        self.assertEqual(sample["status"], "fail")

    def test_json_report_is_stable_and_complete(self) -> None:
        self.patch_skills_dir()
        out = Path(self._tmp.name) / "report.json"
        self.module.main(["--output", str(out)])
        report = json.loads(out.read_text(encoding="utf-8"))
        self.assertIn("mode", report)
        self.assertIn("summary", report)
        self.assertIn("skills", report)
        for skill in report["skills"]:
            self.assertIn("skill", skill)
            self.assertIn("status", skill)
            for check in skill["checks"]:
                self.assertEqual(set(check), {"id", "kind", "status", "detail", "location"})
        out2 = Path(self._tmp.name) / "report2.json"
        self.module.main(["--output", str(out2)])
        self.assertEqual(out.read_text(encoding="utf-8"), out2.read_text(encoding="utf-8"))

    def test_cli_rejects_unknown_skill(self) -> None:
        proc = run_eval("--skill", "no-such-skill")
        self.assertEqual(proc.returncode, 2)
        self.assertIn("Unknown skill", proc.stderr)

    def test_exit_codes_distinguish_pass_and_failure(self) -> None:
        self.patch_skills_dir()
        self.assertEqual(self.module.main([]), 0)
        skill_dir = self.root / "sample-skill"
        text = (skill_dir / "SKILL.md").read_text(encoding="utf-8")
        (skill_dir / "SKILL.md").write_text(
            text.replace("## Red Flags", "## Red Herrings"), encoding="utf-8"
        )
        self.assertEqual(self.module.main([]), 1)

    def assert_invalid_discovery(self) -> dict:
        self.patch_skills_dir()
        out = Path(self._tmp.name) / "invalid-report.json"
        self.assertEqual(self.module.main(["--output", str(out)]), 3)
        report = json.loads(out.read_text(encoding="utf-8"))
        self.assertFalse(report["valid"])
        self.assertIn("no skills discovered", report["error"])
        self.assertEqual(report["skills"], [])
        return report

    def test_missing_skills_root_is_a_configuration_error(self) -> None:
        self.patch_skills_dir()
        self.module.SKILLS_DIR = Path(self._tmp.name) / "absent" / "skills"
        out = Path(self._tmp.name) / "missing-root.json"
        stdout, stderr = io.StringIO(), io.StringIO()
        with contextlib.redirect_stdout(stdout), contextlib.redirect_stderr(stderr):
            code = self.module.main(["--output", str(out)])
        self.assertEqual(code, 3)
        self.assertIn("no skills discovered", stderr.getvalue())
        self.assertIn("RESULT: INVALID", stdout.getvalue())
        self.assertFalse(json.loads(out.read_text(encoding="utf-8"))["valid"])

    def test_empty_skills_root_is_a_configuration_error(self) -> None:
        for entry in (self.root).iterdir():
            shutil.rmtree(entry)
        self.assert_invalid_discovery()

    def test_hidden_only_skills_root_is_a_configuration_error(self) -> None:
        for entry in (self.root).iterdir():
            shutil.rmtree(entry)
        (self.root / ".hidden").mkdir()
        (self.root / "_private").mkdir()
        self.assert_invalid_discovery()

    def test_valid_report_is_marked_valid(self) -> None:
        self.patch_skills_dir()
        self.assertTrue(self.report_for()["valid"])

    def test_invalid_run_replaces_a_previous_passing_report(self) -> None:
        self.patch_skills_dir()
        out = Path(self._tmp.name) / "previous-pass.json"
        self.assertEqual(self.module.main(["--output", str(out)]), 0)
        self.assertTrue(json.loads(out.read_text(encoding="utf-8"))["valid"])
        for entry in (self.root).iterdir():
            shutil.rmtree(entry)
        self.assertEqual(self.module.main(["--output", str(out)]), 3)
        self.assertFalse(json.loads(out.read_text(encoding="utf-8"))["valid"])

    def test_real_repo_catalog_has_no_failures(self) -> None:
        proc = run_eval()
        self.assertEqual(proc.returncode, 0, proc.stdout)


class AgentEntrypointValidatorTestCase(unittest.TestCase):
    def setUp(self) -> None:
        self._tmp = tempfile.TemporaryDirectory()
        self.root = Path(self._tmp.name)
        adapter = "Canonical project rules live in AGENTS.md\n@AGENTS.md\n"
        for name in ["CLAUDE.md", "GEMINI.md", "QWEN.md"]:
            (self.root / name).write_text(adapter, encoding="utf-8")
        for name in [
            ".claude/rules.md",
            ".cursor/rules.md",
            ".gemini/rules.md",
            ".qwen/rules.md",
            ".opencode/rules/rust-rules.md",
        ]:
            path = self.root / name
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text(adapter, encoding="utf-8")
        self.write_agents(150)

    def tearDown(self) -> None:
        self._tmp.cleanup()

    def write_agents(self, lines: int) -> None:
        content = ["# AGENTS.md", "MAX_LINES_AGENTS_MD=150"]
        content.extend(f"line {i}" for i in range(lines - len(content)))
        (self.root / "AGENTS.md").write_text("\n".join(content) + "\n", encoding="utf-8")

    def run_validator(self) -> subprocess.CompletedProcess:
        return subprocess.run(
            ["bash", str(AGENT_VALIDATOR)],
            capture_output=True,
            text=True,
            cwd=self.root,
        )

    def test_accepts_exactly_150_lines_and_rejects_151(self) -> None:
        ok = self.run_validator()
        self.assertEqual(ok.returncode, 0, ok.stdout + ok.stderr)
        self.write_agents(151)
        too_long = self.run_validator()
        self.assertNotEqual(too_long.returncode, 0, too_long.stdout)
        self.assertIn("too long", too_long.stdout)

    def test_missing_reference_in_nested_adapter_fails(self) -> None:
        path = self.root / ".claude" / "rules.md"
        path.write_text("Canonical project rules live in AGENTS.md\n", encoding="utf-8")
        proc = self.run_validator()
        self.assertNotEqual(proc.returncode, 0, proc.stdout)
        self.assertIn(".claude/rules.md", proc.stdout)

    def test_missing_documented_limit_fails(self) -> None:
        (self.root / "AGENTS.md").write_text("# AGENTS.md\n", encoding="utf-8")
        proc = self.run_validator()
        self.assertNotEqual(proc.returncode, 0, proc.stdout)
        self.assertIn("MAX_LINES_AGENTS_MD", proc.stdout)


if __name__ == "__main__":
    unittest.main()
