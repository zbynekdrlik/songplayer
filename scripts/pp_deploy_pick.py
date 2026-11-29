#!/usr/bin/env python3
"""Which CI run's build the PP site gets (#229, deploy-pp.yml's `resolve` job).

PP (the `resolume-pp` runner) drives a church site's live wall. It takes
main releases only (a `workflow_run` of CI on main), or a build the main
session dispatches on purpose (`workflow_dispatch -f ci_run_id=<run>`).
Either way the build must come from a completed, green `push` run of the
`CI` workflow (`.github/workflows/ci.yml`) of this repository. Refused, before PP is touched: a run whose
Gate went red (a failed test, a surviving mutant), a `pull_request` run (it
builds nothing; a fork's head branch may even be named `main`), a run still
in progress, and another repository's run.

Input: one workflow run as GitHub returns it (`GET
/repos/{owner}/{repo}/actions/runs/{id}`, or a `workflow_run` event's
`workflow_run` object), in a JSON file. Output: the lines `run_id=<id>` and
`head_sha=<sha>` on stdout (the job appends them to `$GITHUB_OUTPUT`) and
one log line on stderr; a refusal is one `FAIL:` line on stderr, nothing on
stdout, exit 1.

One exception, only on an explicit dispatch with `snv_away` (the owner,
29.11.2026, #325: while resolume-snv is dismantled, PP is enough): CI's two
resolume-snv jobs cannot run, so a dev run never ends green. `--snv-away-jobs
JOBS_JSON` (the run's jobs, every page: a list of `GET .../jobs` answers)
takes a dev run cancelled while its SNV deploy still waited for a runner.
Everything else must be as green as ever (`pick_snv_away`); PP's own
post-deploy suite then runs live, but its three tests that read SNV fail
while SNV is off (`peer-exchange.md`, "PP deploy"). Never a main run: main's
required SNV checks stay as they are.

Usage: python3 scripts/pp_deploy_pick.py --repo OWNER/NAME
           [--snv-away-jobs JOBS_JSON] RUN_JSON
"""

from __future__ import annotations

import argparse
import json
import re
import sys
from collections.abc import Sequence
from pathlib import Path
from typing import Any

WORKFLOW = "CI"
WORKFLOW_PATH = ".github/workflows/ci.yml"
_SHA = re.compile(r"[0-9a-f]{40}")


# CI's two jobs on resolume-snv, the only ones `snv_away` may miss.
SNV_DEPLOY = "Deploy to win-resolume"
SNV_E2E = "E2E Tests (win-resolume)"
# The jobs that must have run and passed (a skip is not enough).
MUST_PASS = ("Gate", "Build Tauri (Windows)", "Build WASM (trunk)")


class Refused(Exception):
    """Why a run's build may not go to PP."""


def pick(run: Any, repo: str) -> tuple[int, str]:
    """`(run id, head sha)` of a run whose build PP may take; else `Refused`."""
    return _pick(run, repo, "success")


def pick_snv_away(run: Any, pages: Any, repo: str) -> tuple[int, str]:
    """`pick` for a dev run that misses only its resolume-snv jobs."""
    picked = _pick(run, repo, "cancelled")
    branch = run.get("head_branch")
    if branch != "dev":
        raise Refused(f"snv_away takes a dev run only, not one of {branch!r}")
    # The jobs read are the latest attempt's: a re-run would hide an earlier
    # attempt that reached resolume-snv and failed there. The run's own field:
    # jobs carried over from an earlier attempt get the new number.
    attempt = run.get("run_attempt")
    if isinstance(attempt, bool) or attempt != 1:
        raise Refused(f"snv_away takes a run's first attempt only, not {attempt!r}")
    jobs = _all_jobs(pages)
    for name in (*MUST_PASS, SNV_DEPLOY):
        if name not in jobs:
            raise Refused(f"the run has no job {name!r}")
    for name, job in jobs.items():
        conclusion = job.get("conclusion")
        if name == SNV_DEPLOY:
            # A job a runner took may have stopped SongPlayer on resolume-snv
            # or failed there: that is a result, not an absent PC.
            # An unserved job reads `runner_id` 0 or null and no steps; a
            # missing field proves nothing.
            unserved = job.get("runner_id", -1) in (0, None) and job.get("steps") == []
            if conclusion != "cancelled" or not unserved:
                raise Refused(
                    f"the job {name!r} was not cancelled while it waited for a runner"
                )
        elif name == SNV_E2E:
            ran = job.get("runner_id") or job.get("steps")
            if conclusion not in ("cancelled", "skipped") or ran:
                raise Refused(f"the job {name!r} ran ({conclusion!r})")
        elif name in MUST_PASS:
            if conclusion != "success":
                raise Refused(f"the job {name!r} is {conclusion!r}, not success")
        elif conclusion not in ("success", "skipped"):
            raise Refused(f"the job {name!r} is {conclusion!r}")
    return picked


def _all_jobs(pages: Any) -> dict[str, dict[str, Any]]:
    """The jobs of every page by name; `Refused` when one could be missing."""
    if not isinstance(pages, list) or not pages:
        raise Refused("the run's jobs are not a list of pages")
    jobs: dict[str, dict[str, Any]] = {}
    count = 0
    for page in pages:
        listed = page.get("jobs") if isinstance(page, dict) else None
        if not isinstance(listed, list):
            raise Refused("a page of the run's jobs has no job list")
        for job in listed:
            name = job.get("name") if isinstance(job, dict) else None
            if not isinstance(name, str) or name in jobs:
                raise Refused(f"a job without a name of its own ({name!r})")
            jobs[name] = job
            count += 1
    total = pages[0].get("total_count")
    if total != count:
        raise Refused(f"the run has {total!r} jobs, {count} were read")
    return jobs


def _pick(run: Any, repo: str, wanted: str) -> tuple[int, str]:
    if not isinstance(run, dict):
        raise Refused("the run is not a JSON object")
    name = run.get("name")
    if name != WORKFLOW:
        raise Refused(f"the run is the workflow {name!r}, not {WORKFLOW!r}")
    # The name alone could be another workflow's: the file is the identity.
    path = run.get("path")
    if path != WORKFLOW_PATH:
        raise Refused(f"the run's workflow file {path!r}, not {WORKFLOW_PATH!r}")
    event = run.get("event")
    if event != "push":
        raise Refused(f"the run's event {event!r}, not a push: it built nothing for PP")
    status = run.get("status")
    if status != "completed":
        raise Refused(f"the run's status {status!r}, not completed")
    conclusion = run.get("conclusion")
    if conclusion != wanted:
        raise Refused(f"the run's conclusion {conclusion!r}, not {wanted}")
    head_repo = run.get("head_repository")
    head_name = head_repo.get("full_name") if isinstance(head_repo, dict) else None
    if head_name != repo:
        raise Refused(f"the run's commit comes from {head_name!r}, not {repo!r}")
    run_id = run.get("id")
    if not isinstance(run_id, int) or isinstance(run_id, bool) or run_id < 1:
        raise Refused(f"no valid run id ({run_id!r})")
    head_sha = run.get("head_sha")
    if not isinstance(head_sha, str) or not _SHA.fullmatch(head_sha):
        raise Refused(f"no valid head_sha ({head_sha!r})")
    return run_id, head_sha


def _read(path: Path, what: str) -> Any:
    try:
        return json.loads(path.read_text(encoding="utf-8"))
    except json.JSONDecodeError as e:
        # The position only: the text could be anything.
        raise Refused(f"{what} not JSON (line {e.lineno} column {e.colno})") from None


def main(argv: Sequence[str]) -> int:
    parser = argparse.ArgumentParser(description=__doc__.split("\n", 1)[0])
    parser.add_argument("--repo", required=True, help="OWNER/NAME of this repository")
    parser.add_argument(
        "--snv-away-jobs",
        type=Path,
        metavar="JOBS_JSON",
        help="resolume-snv is away: the run's jobs, as a JSON list of pages",
    )
    parser.add_argument("run_json", type=Path, help="the workflow run, as JSON")
    args = parser.parse_args(argv)
    try:
        run = _read(args.run_json, "the run is")
        if args.snv_away_jobs is None:
            run_id, head_sha = pick(run, args.repo)
        else:
            pages = _read(args.snv_away_jobs, "the run's jobs are")
            run_id, head_sha = pick_snv_away(run, pages, args.repo)
            print(
                "::warning::resolume-snv is away: this build was NOT deployed "
                "or tested there; PP's three tests that read SNV will fail",
                file=sys.stderr,
            )
    except Refused as e:
        print(f"FAIL: {e}", file=sys.stderr)
        return 1
    branch = run.get("head_branch")
    # !r keeps a branch name on one line: a line break in it could start a
    # `::` workflow command in the job log.
    print(
        f"PP gets CI run {run_id} (commit {head_sha}, branch {branch!r})",
        file=sys.stderr,
    )
    print(f"run_id={run_id}")
    print(f"head_sha={head_sha}")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
