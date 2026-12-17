#!/usr/bin/env python3
"""Deterministic, offline skill evaluation for .agents/skills/.

Runs explicit pass/fail assertions from per-skill eval manifests
(`evals/checks.json`) plus universal metadata/structure validation for every
skill. No model API calls, no network access: safe to run in ordinary PR CI.

Check kinds (all deterministic):
  frontmatter          required frontmatter fields exist and are non-empty
  required_sections    markdown headings present in SKILL.md
  files_exist          skill-relative (or repo:-prefixed) paths exist
  commands_exist       path-like tokens inside command strings resolve on disk
  forbidden_patterns   regexes that must NOT match any skill file
  required_patterns    regexes that must match SKILL.md (or listed files)
  eval_manifest_valid  evals/evals.json parses and every case has required fields
  fixtures_exist       declared fixture paths exist relative to evals/
  links_valid          relative markdown links resolve
  line_count_max       SKILL.md stays within a line budget
  model_eval           opt-in model-dependent eval (skipped unless --include-model-evals)

Manifests may declare "stale_reference_allow": [path prefixes] for runtime
output paths that legitimately do not exist in the repository yet.

Usage:
  python3 scripts/eval-skills.py                  # all manifests + universal validation
  python3 scripts/eval-skills.py --skill atomic-commit
  python3 scripts/eval-skills.py --output analysis/validation/skill-evals.json
  python3 scripts/eval-skills.py --strict-warnings  # warnings become failures

Exit codes: 0 = pass, 1 = failures (or warnings under --strict-warnings),
2 = usage or configuration error (including missing/empty skill discovery).
"""

from __future__ import annotations

import argparse
import json
import re
import sys
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parent.parent
SKILLS_DIR = REPO_ROOT / ".agents" / "skills"

FRONTMATTER_RE = re.compile(r"\A---\n(.*?)\n---", re.S)
MD_LINK_RE = re.compile(r"\[[^\]]*\]\(([^)\s]+)\)")
CODE_PATH_RE = re.compile(r"`([A-Za-z0-9_./-]+\.(?:sh|py|toml|rs|md|json|yml|yaml))`")

REQUIRED_EVAL_CASE_FIELDS = ("id", "prompt", "expected_output", "assertions")


class CheckResult:
    __slots__ = ("check_id", "kind", "status", "detail", "location")

    def __init__(self, check_id: str, kind: str, status: str, detail: str, location: str = "") -> None:
        self.check_id = check_id
        self.kind = kind
        self.status = status  # pass | fail | warn | skip
        self.detail = detail
        self.location = location

    def to_dict(self) -> dict:
        return {
            "id": self.check_id,
            "kind": self.kind,
            "status": self.status,
            "detail": self.detail,
            "location": self.location,
        }


def parse_frontmatter(text: str) -> str:
    match = FRONTMATTER_RE.match(text)
    return match.group(1) if match else ""


def skill_md_path(skill_dir: Path) -> Path:
    return skill_dir / "SKILL.md"


def iter_skill_files(skill_dir: Path):
    for path in sorted(skill_dir.rglob("*")):
        if path.is_file():
            yield path


def display_path(path: Path) -> str:
    try:
        return str(path.relative_to(REPO_ROOT))
    except ValueError:
        return str(path)


def resolve_manifest_path(skill_dir: Path, raw: str) -> Path | None:
    """Resolve a manifest path: `repo:` prefix is repo-root relative."""
    if raw.startswith("repo:"):
        candidate = REPO_ROOT / raw[len("repo:"):]
    else:
        candidate = skill_dir / raw
    return candidate if candidate.exists() else None


def is_allowed_missing(token: str, allow: list[str]) -> bool:
    """True when token matches an allow entry exactly or by directory prefix."""
    for entry in allow:
        if token == entry or token.startswith(entry.rstrip("/") + "/"):
            return True
    return False


def universal_checks(skill_dir: Path, allow_missing: list[str] | None = None) -> list[CheckResult]:
    """Structure/metadata validation applied to every skill directory."""
    results: list[CheckResult] = []
    md = skill_md_path(skill_dir)

    if not md.exists():
        return [CheckResult("skill-md-exists", "skill_md_exists", "fail", "SKILL.md is missing", str(md))]

    text = md.read_text(encoding="utf-8")
    fm = parse_frontmatter(text)
    if not fm:
        results.append(CheckResult("frontmatter", "frontmatter", "fail", "SKILL.md missing frontmatter (must start with ---)", str(md)))
        return results

    for field in ("name", "description"):
        if not re.search(rf"^{field}:\s*\S", fm, re.M):
            results.append(CheckResult(f"frontmatter-{field}", "frontmatter", "fail", f"frontmatter field '{field}' missing or empty", str(md)))

    # Relative markdown links must resolve (absolute URLs and anchors are skipped).
    for match in MD_LINK_RE.finditer(text):
        target = match.group(1)
        if target.startswith(("http://", "https://", "mailto:", "#")):
            continue
        resolved = (md.parent / target.split("#", 1)[0]).resolve()
        if not resolved.exists():
            results.append(CheckResult("links-valid", "links_valid", "fail", f"broken relative link: {target}", f"{md}"))

    # Heuristic stale-reference scan: backticked repo paths that no longer exist.
    # Warnings only (heuristic findings must not produce false-positive failures).
    seen: set[str] = set()
    for token in CODE_PATH_RE.findall(text):
        if token in seen or token.startswith(("http", "~")):
            continue
        seen.add(token)
        if (REPO_ROOT / token).exists() or (md.parent / token).exists():
            continue
        if allow_missing and is_allowed_missing(token, allow_missing):
            continue
        results.append(CheckResult("stale-references", "stale_reference", "warn", f"referenced repo path does not exist: {token}", str(md)))

    return results


def check_frontmatter(skill_dir: Path, spec: dict) -> CheckResult:
    md = skill_md_path(skill_dir)
    text = md.read_text(encoding="utf-8")
    fm = parse_frontmatter(text)
    missing = [f for f in spec.get("required_fields", []) if not re.search(rf"^{f}:\s*\S", fm, re.M)]
    if missing:
        return CheckResult(spec["id"], "frontmatter", "fail", f"missing frontmatter fields: {', '.join(missing)}", str(md))
    return CheckResult(spec["id"], "frontmatter", "pass", "all required frontmatter fields present", str(md))


def check_required_sections(skill_dir: Path, spec: dict) -> CheckResult:
    md = skill_md_path(skill_dir)
    text = md.read_text(encoding="utf-8")
    missing = [s for s in spec.get("sections", []) if not any(line.strip() == s or line.strip().startswith(s) for line in text.splitlines())]
    if missing:
        return CheckResult(spec["id"], "required_sections", "fail", f"missing sections: {', '.join(missing)}", str(md))
    return CheckResult(spec["id"], "required_sections", "pass", f"{len(spec.get('sections', []))} required sections present", str(md))


def check_files_exist(skill_dir: Path, spec: dict) -> CheckResult:
    missing = [p for p in spec.get("paths", []) if resolve_manifest_path(skill_dir, p) is None]
    if missing:
        return CheckResult(spec["id"], "files_exist", "fail", f"missing referenced files: {', '.join(missing)}", str(skill_dir))
    return CheckResult(spec["id"], "files_exist", "pass", f"{len(spec.get('paths', []))} referenced files exist", str(skill_dir))


def check_commands_exist(skill_dir: Path, spec: dict) -> CheckResult:
    """Verify path-like tokens inside documented commands resolve on disk."""
    missing: list[str] = []
    for command in spec.get("commands", []):
        for token in re.findall(r"[A-Za-z0-9_./-]+", command):
            if "/" not in token:
                continue  # plain binaries (cargo, gh, ...) are not path checks
            if token.startswith(("repo:", "http")):
                continue
            if (REPO_ROOT / token).exists() or (skill_dir / token).exists():
                continue
            missing.append(f"{command!r} -> {token}")
    if missing:
        return CheckResult(spec["id"], "commands_exist", "fail", f"command paths do not exist: {'; '.join(missing)}", str(skill_dir))
    return CheckResult(spec["id"], "commands_exist", "pass", f"{len(spec.get('commands', []))} commands resolve", str(skill_dir))


def _iter_pattern_targets(skill_dir: Path, files: list[str] | None):
    if files:
        for name in files:
            path = resolve_manifest_path(skill_dir, name)
            if path and path.is_file():
                yield path
        return
    yield skill_md_path(skill_dir)
    for path in iter_skill_files(skill_dir):
        if path.suffix == ".md" and path.name != "SKILL.md":
            yield path


def check_forbidden_patterns(skill_dir: Path, spec: dict) -> CheckResult:
    hits: list[str] = []
    for path in _iter_pattern_targets(skill_dir, spec.get("files")):
        text = path.read_text(encoding="utf-8", errors="replace")
        for line_no, line in enumerate(text.splitlines(), start=1):
            for pattern in spec.get("patterns", []):
                if re.search(pattern, line):
                    hits.append(f"{display_path(path)}:{line_no} matches {pattern!r}")
    if hits:
        return CheckResult(spec["id"], "forbidden_patterns", "fail", "; ".join(hits[:5]), str(skill_dir))
    return CheckResult(spec["id"], "forbidden_patterns", "pass", "no forbidden patterns matched", str(skill_dir))


def check_required_patterns(skill_dir: Path, spec: dict) -> CheckResult:
    for pattern in spec.get("patterns", []):
        found = False
        for path in _iter_pattern_targets(skill_dir, spec.get("files")):
            if re.search(pattern, path.read_text(encoding="utf-8", errors="replace")):
                found = True
                break
        if not found:
            return CheckResult(spec["id"], "required_patterns", "fail", f"required pattern not found: {pattern!r}", str(skill_dir))
    return CheckResult(spec["id"], "required_patterns", "pass", f"{len(spec.get('patterns', []))} required patterns present", str(skill_dir))


def check_eval_manifest_valid(skill_dir: Path, spec: dict) -> CheckResult:
    path = skill_dir / "evals" / "evals.json"
    if not path.exists():
        return CheckResult(spec["id"], "eval_manifest_valid", "fail", "evals/evals.json is missing", str(path))
    try:
        data = json.loads(path.read_text(encoding="utf-8"))
    except json.JSONDecodeError as exc:
        return CheckResult(spec["id"], "eval_manifest_valid", "fail", f"invalid JSON: {exc}", str(path))
    evals = data.get("evals") if isinstance(data, dict) else data
    if not isinstance(evals, list) or not evals:
        return CheckResult(spec["id"], "eval_manifest_valid", "fail", "evals must be a non-empty array", str(path))
    for case in evals:
        missing = [f for f in REQUIRED_EVAL_CASE_FIELDS if not case.get(f)]
        if missing:
            return CheckResult(spec["id"], "eval_manifest_valid", "fail", f"eval case {case.get('id', '?')} missing fields: {', '.join(missing)}", str(path))
    return CheckResult(spec["id"], "eval_manifest_valid", "pass", f"{len(evals)} eval cases valid", str(path))


def check_fixtures_exist(skill_dir: Path, spec: dict) -> CheckResult:
    evals_dir = skill_dir / "evals"
    missing = [p for p in spec.get("paths", []) if not (evals_dir / p).exists()]
    if missing:
        return CheckResult(spec["id"], "fixtures_exist", "fail", f"missing declared fixtures: {', '.join(missing)}", str(evals_dir))
    return CheckResult(spec["id"], "fixtures_exist", "pass", f"{len(spec.get('paths', []))} fixtures exist", str(evals_dir))


def check_links_valid(skill_dir: Path, spec: dict) -> CheckResult:
    scope = spec.get("scope", "all_md")
    paths = [skill_md_path(skill_dir)] if scope == "skill_md" else [p for p in iter_skill_files(skill_dir) if p.suffix == ".md"]
    broken: list[str] = []
    for path in paths:
        text = path.read_text(encoding="utf-8", errors="replace")
        for match in MD_LINK_RE.finditer(text):
            target = match.group(1)
            if target.startswith(("http://", "https://", "mailto:", "#")):
                continue
            if not (path.parent / target.split("#", 1)[0]).resolve().exists():
                broken.append(f"{display_path(path)} -> {target}")
    if broken:
        return CheckResult(spec["id"], "links_valid", "fail", "; ".join(broken[:5]), str(skill_dir))
    return CheckResult(spec["id"], "links_valid", "pass", f"all relative links resolve ({len(paths)} files scanned)", str(skill_dir))


def check_line_count_max(skill_dir: Path, spec: dict) -> CheckResult:
    md = skill_md_path(skill_dir)
    lines = len(md.read_text(encoding="utf-8").splitlines())
    maximum = int(spec.get("max", 500))
    if lines > maximum:
        return CheckResult(spec["id"], "line_count_max", "fail", f"SKILL.md has {lines} lines (max {maximum})", str(md))
    return CheckResult(spec["id"], "line_count_max", "pass", f"SKILL.md has {lines} lines (max {maximum})", str(md))


def check_model_eval(skill_dir: Path, spec: dict, include_model_evals: bool) -> CheckResult:
    if not include_model_evals:
        return CheckResult(spec["id"], "model_eval", "skip", "model-dependent eval is opt-in (run with --include-model-evals)", str(skill_dir))
    # Model output is subjective; it can never be a deterministic pass/fail here,
    # so it is reported as skipped even in opt-in mode. The manifest keeps the
    # prompt/assertions version-controlled for human or agent review.
    return CheckResult(spec["id"], "model_eval", "skip", f"recorded model eval for review: {spec.get('description', 'n/a')}", str(skill_dir))


CHECK_RUNNERS = {
    "frontmatter": check_frontmatter,
    "required_sections": check_required_sections,
    "files_exist": check_files_exist,
    "commands_exist": check_commands_exist,
    "forbidden_patterns": check_forbidden_patterns,
    "required_patterns": check_required_patterns,
    "eval_manifest_valid": check_eval_manifest_valid,
    "fixtures_exist": check_fixtures_exist,
    "links_valid": check_links_valid,
    "line_count_max": check_line_count_max,
}


def run_manifest(skill_dir: Path, manifest: dict, include_model_evals: bool) -> list[CheckResult]:
    results: list[CheckResult] = []
    for spec in manifest.get("checks", []):
        kind = spec.get("kind", "")
        check_id = spec.get("id", kind or "unnamed")
        if kind == "model_eval":
            results.append(check_model_eval(skill_dir, spec, include_model_evals))
        elif kind in CHECK_RUNNERS:
            results.append(CHECK_RUNNERS[kind](skill_dir, spec))
        else:
            results.append(CheckResult(check_id, kind or "unknown", "fail", f"unknown check kind: {kind!r}", str(skill_dir)))
    return results


def load_manifest(skill_dir: Path) -> dict | None:
    path = skill_dir / "evals" / "checks.json"
    if not path.exists():
        return None
    try:
        manifest = json.loads(path.read_text(encoding="utf-8"))
    except json.JSONDecodeError as exc:
        return {"checks": [{"id": "checks-json-parses", "kind": "checks_json", "error": str(exc)}]}
    return manifest


def evaluate_skill(skill_dir: Path, include_model_evals: bool, strict_warnings: bool) -> dict:
    skill_name = skill_dir.name
    manifest = load_manifest(skill_dir)
    manifest_meta: dict = {}
    allow_missing = manifest.get("stale_reference_allow", []) if isinstance(manifest, dict) else []
    results = universal_checks(skill_dir, allow_missing)

    if manifest is None:
        results.append(CheckResult("eval-manifest", "eval_manifest", "skip", "no evals/checks.json manifest (deterministic evals not declared)", str(skill_dir)))
    elif manifest.get("checks") and isinstance(manifest["checks"][0], dict) and "error" in manifest["checks"][0]:
        results.append(CheckResult("checks-json-parses", "checks_json", "fail", f"evals/checks.json is invalid JSON: {manifest['checks'][0]['error']}", str(skill_dir / "evals" / "checks.json")))
    else:
        if isinstance(manifest.get("timeout_seconds"), int) and manifest["timeout_seconds"] > 0:
            manifest_meta["timeout_seconds"] = manifest["timeout_seconds"]
        if manifest.get("model_dependent"):
            manifest_meta["model_dependent"] = True
        results.extend(run_manifest(skill_dir, manifest, include_model_evals))

    failed = [r for r in results if r.status == "fail"]
    warned = [r for r in results if r.status == "warn"]
    status = "fail" if failed or (strict_warnings and warned) else ("warn" if warned else "pass")
    return {
        "skill": skill_name,
        "status": status,
        "manifest": manifest_meta,
        "checks": [r.to_dict() for r in results],
        "summary": {"pass": len(results) - len(failed) - len(warned), "fail": len(failed), "warn": len(warned), "skip": sum(1 for r in results if r.status == "skip")},
    }


def discover_skills() -> list[Path]:
    if not SKILLS_DIR.is_dir():
        return []
    return sorted(d for d in SKILLS_DIR.iterdir() if d.is_dir() and not d.name.startswith(("_", ".")))


def discovery_diagnostic() -> str:
    if not SKILLS_DIR.exists():
        return f"skills directory is missing: {SKILLS_DIR}"
    if not SKILLS_DIR.is_dir():
        return f"skills path is not a directory: {SKILLS_DIR}"
    entries = sorted(SKILLS_DIR.iterdir())
    if not entries:
        return f"skills directory is empty: {SKILLS_DIR}"
    dirs = [p for p in entries if p.is_dir()]
    ignored = [p.name for p in dirs if p.name.startswith(("_", "."))]
    if dirs and len(ignored) == len(dirs):
        return f"skills directory contains only hidden/ignored directories: {', '.join(ignored)} ({SKILLS_DIR})"
    return f"no eligible skill directories discovered in {SKILLS_DIR}"


def write_report(output: Path, report: dict) -> None:
    output.parent.mkdir(parents=True, exist_ok=True)
    output.write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")


def print_summary(report: dict) -> None:
    print("Skill Evaluation Summary")
    print("=" * 60)
    for skill in report["skills"]:
        marker = {"pass": "[PASS]", "warn": "[WARN]", "fail": "[FAIL]"}[skill["status"]]
        print(f"  {marker} {skill['skill']}: {skill['summary']['pass']} pass, {skill['summary']['fail']} fail, {skill['summary']['warn']} warn")
        for check in skill["checks"]:
            if check["status"] in ("fail", "warn"):
                loc = f" ({check['location']})" if check["location"] else ""
                print(f"        {check['status'].upper()}: {check['id']}: {check['detail']}{loc}")
    print("=" * 60)
    s = report["summary"]
    print(f"  Skills: {s['skills_evaluated']}  Pass: {s['passed']}  Warn: {s['warned']}  Fail: {s['failed']}")


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description="Deterministic, offline skill evaluation")
    parser.add_argument("--skill", action="append", default=[], help="evaluate only this skill (repeatable)")
    parser.add_argument("--output", type=Path, default=None, help="write machine-readable JSON report to PATH")
    parser.add_argument("--strict-warnings", action="store_true", help="treat warnings as failures")
    parser.add_argument("--include-model-evals", action="store_true", help="include opt-in model-dependent evals (never blocks CI)")
    args = parser.parse_args(argv)

    skills = discover_skills()
    if args.skill:
        known = {d.name for d in skills}
        unknown = [s for s in args.skill if s not in known]
        if unknown:
            print(f"Unknown skill(s): {', '.join(unknown)}", file=sys.stderr)
            return 2
        skills = [d for d in skills if d.name in set(args.skill)]
    elif not skills:
        diagnostic = discovery_diagnostic()
        invalid_report = {
            "mode": "deterministic-offline",
            "include_model_evals": args.include_model_evals,
            "valid": False,
            "status": "error",
            "error": diagnostic,
            "skills": [],
            "summary": {
                "skills_evaluated": 0,
                "passed": 0,
                "warned": 0,
                "failed": 1,
                "errors": 1,
            },
        }
        if args.output is not None:
            write_report(args.output, invalid_report)
        print(f"Configuration error: {diagnostic}", file=sys.stderr)
        return 2

    report = {
        "mode": "deterministic-offline",
        "valid": True,
        "include_model_evals": args.include_model_evals,
        "skills": [evaluate_skill(d, args.include_model_evals, args.strict_warnings) for d in skills],
    }
    report["summary"] = {
        "skills_evaluated": len(report["skills"]),
        "passed": sum(1 for s in report["skills"] if s["status"] == "pass"),
        "warned": sum(1 for s in report["skills"] if s["status"] == "warn"),
        "failed": sum(1 for s in report["skills"] if s["status"] == "fail"),
    }

    if args.output is not None:
        write_report(args.output, report)

    print_summary(report)
    if report["summary"]["failed"] > 0:
        print("RESULT: FAIL")
        return 1
    if report["summary"]["warned"] > 0:
        print("RESULT: PASS WITH WARNINGS")
        return 0 if not args.strict_warnings else 1
    print("RESULT: PASS")
    return 0


if __name__ == "__main__":
    sys.exit(main())
