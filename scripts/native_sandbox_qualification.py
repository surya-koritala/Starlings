#!/usr/bin/env python3
"""Run the native process sandbox escape tests on a real macOS or Windows host
and write the qualification report.

A check is credited only when its named test passed in this run with the
backend required (a missing backend fails instead of skipping). A missing,
failed or wholly skipped test fails the run. The report names the exact clean
source commit and never allows a production claim; that decision belongs to
issue #127.
"""

from __future__ import annotations

import argparse
import json
import os
import platform
import re
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
TEST_TARGET = "process_sandbox_native"
COMMON_CHECKS = {
    "workspace_confinement_symlink_and_traversal": "workspace_is_writable_and_nothing_outside_it",
    "cross_agent_workspace_denied": "another_agents_workspace_is_unreadable",
    "network_denied": "network_is_refused",
    "literal_argv_no_shell": "shell_metacharacters_are_literal_arguments",
    "detached_children_cannot_leave": "detached_children_die_with_the_command",
    "timeout_kills_process_tree": "timeout_kills_the_whole_tree",
    "cancellation_confirms_cleanup": "cancellation_returns_after_the_tree_is_gone",
    "stdout_cap_fails_closed": "output_cap_fails_closed_and_cleans_up",
    "memory_limit": "memory_limit_is_enforced",
    "process_limit": "process_limit_is_enforced",
    "protected_workspace_paths": "protected_workspace_paths_are_read_only",
    "syscall_gate_path": "run_command_runs_confined_through_the_syscall_gate",
    "crash_orphan_reconciliation": "crash_orphan_is_reaped_by_startup_reconciliation",
}
PLATFORM_CHECKS = {
    "macos": {
        "file_descriptor_limit": "file_descriptor_limit_is_enforced",
        "setuid_and_foreign_signals_denied": "setuid_programs_and_foreign_signals_are_refused",
        "missing_backend_fails_closed": "a_missing_supervisor_fails_closed",
        "self_test_repeatable": "the_seatbelt_self_test_passes_every_time",
    },
    "windows": {
        "unique_appcontainer_without_capabilities": "each_sandbox_has_its_own_appcontainer_without_capabilities",
        "appcontainer_profile_deleted": "the_appcontainer_profile_is_deleted_on_teardown",
        "ui_restrictions": "ui_access_is_restricted",
        "cpu_rate_limit": "cpu_rate_is_capped_at_one_processor",
    },
}
BACKENDS = {"macos": "seatbelt-supervisor", "windows": "appcontainer-job-object"}
SYSTEMS = {"macos": "Darwin", "windows": "Windows"}


def report(platform_name: str, log: str, commit: str, dirty: bool) -> dict:
    """The qualification report for one test log, or ValueError."""
    if dirty:
        raise ValueError("qualification requires unchanged tracked source")
    if not re.fullmatch(r"[0-9a-f]{40}", commit):
        raise ValueError(f"malformed source commit {commit!r}")
    outcomes = dict(re.findall(r"^test (\S+) \.\.\. (ok|FAILED|ignored)\s*$", log, re.M))
    skips = re.findall(r"^SKIP (.+)$", log, re.M)
    checks = {**COMMON_CHECKS, **PLATFORM_CHECKS[platform_name]}
    failed = [test for test in checks.values() if outcomes.get(test) != "ok"]
    if failed:
        raise ValueError(f"checks without a passing test: {failed}")
    skipped = [test for test in checks.values() if any(line.startswith(f"{test}:") for line in skips)]
    if skipped:
        raise ValueError(f"checks that skipped instead of running: {skipped}")
    return {
        "schema_version": 1,
        "qualification_class": f"native_{platform_name}_process_sandbox",
        "source": {"commit": commit, "dirty": False},
        "environment": {
            "os": platform_name,
            "version": platform.mac_ver()[0] if platform_name == "macos" else platform.version(),
            "architecture": platform.machine(),
        },
        "backend": BACKENDS[platform_name],
        "checks": [{"check": check, "test": test, "passed": True} for check, test in checks.items()],
        "skipped_subchecks": skips,
        "production_claim_allowed": False,
    }


def git(*arguments: str) -> str:
    return subprocess.check_output(["git", *arguments], cwd=ROOT, text=True).strip()


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--platform", choices=sorted(PLATFORM_CHECKS), required=True)
    parser.add_argument("--output", type=Path, required=True)
    arguments = parser.parse_args()
    if platform.system() != SYSTEMS[arguments.platform]:
        raise SystemExit(f"this qualification runs only on {SYSTEMS[arguments.platform]}")
    commit = git("rev-parse", "HEAD")
    dirty = bool(git("status", "--porcelain", "--untracked-files=no"))
    completed = subprocess.run(
        ["cargo", "test", "-p", "starlings-kernel", "--test", TEST_TARGET, "--locked",
         "--", "--test-threads=1", "--show-output"],
        cwd=ROOT, env=dict(os.environ, STARLINGS_REQUIRE_NATIVE_SANDBOX="1"),
        capture_output=True, text=True, encoding="utf-8", errors="replace", check=False,
    )
    log = completed.stdout + completed.stderr
    arguments.output.parent.mkdir(parents=True, exist_ok=True)
    arguments.output.with_suffix(".log").write_text(log, encoding="utf-8")
    # The Windows console code page cannot print every character tests emit.
    sys.stdout.reconfigure(encoding="utf-8", errors="replace")
    print(log)
    if completed.returncode:
        raise SystemExit("the native process sandbox escape tests failed")
    data = report(arguments.platform, log, commit, dirty)
    arguments.output.write_text(json.dumps(data, indent=2, sort_keys=True) + "\n", encoding="utf-8")


if __name__ == "__main__":
    main()
