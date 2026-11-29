"""#229: which CI run's build the PP site gets (scripts/pp_deploy_pick.py).

PP's wall takes a build only from a completed, green `push` run of `CI` in
this repository: a release (deploy-pp.yml's `workflow_run`) or a run the
main session dispatches on purpose (`ci_run_id`). Anything else is refused
before PP is touched.
"""

from __future__ import annotations

import json
import re

import pytest
from pp_deploy_pick import Refused, main, pick, pick_snv_away

REPO = "zbynekdrlik/songplayer"
SHA = "0123456789abcdef" * 2 + "01234567"


def run(**over):
    base = {
        "id": 37600000001,
        "name": "CI",
        "path": ".github/workflows/ci.yml",
        "event": "push",
        "status": "completed",
        "conclusion": "success",
        "head_branch": "main",
        "head_sha": SHA,
        "head_repository": {"full_name": REPO},
    }
    base.update(over)
    return base


def test_a_green_push_run_of_ci_gives_its_id_and_commit():
    assert pick(run(), REPO) == (37600000001, SHA)


def test_a_dev_run_is_taken_on_purpose_too():
    assert pick(run(head_branch="dev"), REPO) == (37600000001, SHA)


@pytest.mark.parametrize(
    ("over", "reason"),
    [
        ({"name": "Release"}, "'Release', not 'CI'"),
        (
            {"path": ".github/workflows/other.yml"},
            "'.github/workflows/other.yml', not '.github/workflows/ci.yml'",
        ),
        ({"event": "pull_request"}, "event 'pull_request', not a push"),
        ({"status": "in_progress"}, "status 'in_progress', not completed"),
        ({"conclusion": "failure"}, "conclusion 'failure', not success"),
        ({"conclusion": None}, "conclusion None, not success"),
        (
            {"head_repository": {"full_name": "someone/songplayer"}},
            "'someone/songplayer'",
        ),
        ({"head_repository": None}, "None"),
    ],
)
def test_anything_but_a_green_push_run_of_ci_here_is_refused(over, reason):
    with pytest.raises(Refused, match=re.escape(reason)):
        pick(run(**over), REPO)


@pytest.mark.parametrize("bad_id", [0, -1, True, "37600000001", None, 1.5])
def test_a_run_without_a_positive_integer_id_is_refused(bad_id):
    with pytest.raises(Refused, match="no valid run id"):
        pick(run(id=bad_id), REPO)


def test_the_smallest_run_id_is_taken():
    assert pick(run(id=1), REPO) == (1, SHA)


@pytest.mark.parametrize(
    "bad_sha", ["", SHA[:39], SHA + "0", SHA.upper(), "g" * 40, None]
)
def test_a_run_without_a_full_commit_sha_is_refused(bad_sha):
    with pytest.raises(Refused, match="no valid head_sha"):
        pick(run(head_sha=bad_sha), REPO)


def test_a_non_object_is_refused():
    with pytest.raises(Refused, match="not a JSON object"):
        pick([run()], REPO)


def test_main_prints_the_outputs_and_a_log_line(tmp_path, capsys):
    path = tmp_path / "run.json"
    path.write_text(json.dumps(run()), encoding="utf-8")
    assert main(["--repo", REPO, str(path)]) == 0
    out, err = capsys.readouterr()
    assert out == f"run_id=37600000001\nhead_sha={SHA}\n"
    assert "PP gets CI run 37600000001" in err
    assert "branch 'main'" in err


def test_main_refuses_with_one_line_and_no_output(tmp_path, capsys):
    path = tmp_path / "run.json"
    path.write_text(json.dumps(run(conclusion="failure")), encoding="utf-8")
    assert main(["--repo", REPO, str(path)]) == 1
    out, err = capsys.readouterr()
    assert out == ""
    assert err.startswith("FAIL: ")
    assert err.count("\n") == 1


def test_main_names_only_the_position_of_bad_json(tmp_path, capsys):
    path = tmp_path / "run.json"
    path.write_text('{"name": "CI",\n "id": }', encoding="utf-8")
    assert main(["--repo", REPO, str(path)]) == 1
    out, err = capsys.readouterr()
    assert out == ""
    assert "line 2 column 8" in err


def test_a_branch_name_cannot_start_a_workflow_command(tmp_path, capsys):
    # The log line goes to the job log: a branch name is printed quoted, so
    # a line break in it can never begin a `::` workflow command.
    path = tmp_path / "run.json"
    path.write_text(json.dumps(run(head_branch="x\n::error::boom")), encoding="utf-8")
    assert main(["--repo", REPO, str(path)]) == 0
    _, err = capsys.readouterr()
    assert "\n::error::" not in err


# --- snv_away (#325, the owner 29.11.2026): resolume-snv is dismantled ---


def jobs(**over):
    """A dev run's jobs, cancelled while the SNV deploy waited for a runner."""
    base = {
        "Gate": {"conclusion": "success", "runner_id": 7},
        "Build Tauri (Windows)": {"conclusion": "success", "runner_id": 8},
        "Build WASM (trunk)": {"conclusion": "success", "runner_id": 9},
        "Version Check": {"conclusion": "skipped", "runner_id": 0},
        "Mutation Testing (0/4)": {"conclusion": "success", "runner_id": 10},
        "Deploy to win-resolume": {
            "conclusion": "cancelled",
            "runner_id": 0,
            "steps": [],
        },
        "E2E Tests (win-resolume)": {"conclusion": "skipped", "runner_id": 0},
    }
    for name, change in over.pop("change", {}).items():
        if change is None:
            del base[name]
        else:
            base[name] = {**base.get(name, {}), **change}
    listed = [{"name": name, **job} for name, job in base.items()]
    # Two pages, as `gh api --paginate … | jq -s .` gives them.
    return [
        {"total_count": len(listed), "jobs": listed[:3]},
        {"total_count": len(listed), "jobs": listed[3:]},
    ]


def away(**over):
    return run(
        **{"head_branch": "dev", "conclusion": "cancelled", "run_attempt": 1, **over}
    )


def test_snv_away_takes_a_dev_run_that_misses_only_the_snv_jobs():
    assert pick_snv_away(away(), jobs(), REPO) == (37600000001, SHA)
    e2e = {"E2E Tests (win-resolume)": {"conclusion": "cancelled"}}
    assert pick_snv_away(away(), jobs(change=e2e), REPO) == (37600000001, SHA)
    none = {"E2E Tests (win-resolume)": None}
    assert pick_snv_away(away(), jobs(change=none), REPO) == (37600000001, SHA)


def test_without_snv_away_such_a_run_is_still_refused():
    with pytest.raises(Refused, match="conclusion 'cancelled', not success"):
        pick(away(), REPO)


@pytest.mark.parametrize(
    ("over", "reason"),
    [
        ({"head_branch": "main"}, "a dev run only, not one of 'main'"),
        ({"conclusion": "failure"}, "conclusion 'failure', not cancelled"),
        ({"status": "in_progress"}, "status 'in_progress', not completed"),
        ({"event": "pull_request"}, "event 'pull_request', not a push"),
    ],
)
def test_snv_away_still_checks_the_run_itself(over, reason):
    with pytest.raises(Refused, match=re.escape(reason)):
        pick_snv_away(away(**over), jobs(), REPO)


@pytest.mark.parametrize(
    ("name", "change"),
    [
        ("Gate", {"conclusion": "failure"}),
        ("Gate", {"conclusion": "skipped"}),
        ("Gate", None),
        ("Build Tauri (Windows)", {"conclusion": "skipped"}),
        ("Build Tauri (Windows)", None),
        ("Build WASM (trunk)", {"conclusion": "cancelled"}),
        ("Build WASM (trunk)", None),
        ("Mutation Testing (0/4)", {"conclusion": "failure"}),
        ("Mutation Testing (0/4)", {"conclusion": "cancelled"}),
        ("Version Check", {"conclusion": None}),
        # A runner took the SNV deploy: a result on resolume-snv, not absence.
        ("Deploy to win-resolume", {"runner_id": 3}),
        ("Deploy to win-resolume", {"steps": [{"name": "Set up job"}]}),
        ("Deploy to win-resolume", {"conclusion": "failure"}),
        ("Deploy to win-resolume", {"conclusion": "skipped"}),
        ("Deploy to win-resolume", None),
        ("E2E Tests (win-resolume)", {"conclusion": "failure"}),
        ("E2E Tests (win-resolume)", {"conclusion": "cancelled", "runner_id": 3}),
    ],
)
def test_snv_away_refuses_any_other_gap(name, change):
    with pytest.raises(Refused, match=re.escape(repr(name))):
        pick_snv_away(away(), jobs(change={name: change}), REPO)


@pytest.mark.parametrize("attempt", [2, 0, None, True, "1"])
def test_snv_away_takes_a_first_attempt_only(attempt):
    # A re-run's jobs hide the earlier attempt's: one may have failed on SNV.
    with pytest.raises(Refused, match="first attempt"):
        pick_snv_away(away(run_attempt=attempt), jobs(), REPO)


def test_snv_away_takes_both_unserved_runner_ids():
    for unserved in (0, None):
        change = {"Deploy to win-resolume": {"runner_id": unserved}}
        picked = pick_snv_away(away(), jobs(change=change), REPO)
        assert picked == (37600000001, SHA)


@pytest.mark.parametrize("field", ["runner_id", "steps"])
def test_snv_away_needs_the_proof_that_no_runner_took_the_deploy(field):
    pages = jobs()
    for page in pages:
        for job in page["jobs"]:
            if job["name"] == "Deploy to win-resolume":
                del job[field]
    with pytest.raises(Refused, match="'Deploy to win-resolume'"):
        pick_snv_away(away(), pages, REPO)


def test_snv_away_refuses_an_e2e_with_steps():
    change = {"E2E Tests (win-resolume)": {"steps": [{"name": "Set up job"}]}}
    with pytest.raises(Refused, match=re.escape("'E2E Tests (win-resolume)'")):
        pick_snv_away(away(), jobs(change=change), REPO)


def test_snv_away_refuses_jobs_it_could_not_read_whole():
    with pytest.raises(Refused, match="7 jobs, 3 were read"):
        pick_snv_away(away(), jobs()[:1], REPO)
    for bad in ([], {}, None):
        with pytest.raises(Refused, match="not a list of pages"):
            pick_snv_away(away(), bad, REPO)
    with pytest.raises(Refused, match="no job list"):
        pick_snv_away(away(), [{"total_count": 0}], REPO)
    twice = jobs()
    twice[1]["jobs"].append(dict(twice[0]["jobs"][0]))
    with pytest.raises(Refused, match="without a name of its own"):
        pick_snv_away(away(), twice, REPO)


def test_main_with_snv_away_says_that_snv_was_not_tested(tmp_path, capsys):
    run_json = tmp_path / "run.json"
    run_json.write_text(json.dumps(away()), encoding="utf-8")
    jobs_json = tmp_path / "jobs.json"
    jobs_json.write_text(json.dumps(jobs()), encoding="utf-8")
    args = ["--repo", REPO, "--snv-away-jobs", str(jobs_json), str(run_json)]
    assert main(args) == 0
    out, err = capsys.readouterr()
    assert out == f"run_id=37600000001\nhead_sha={SHA}\n"
    assert "::warning::resolume-snv is away" in err
    jobs_json.write_text("{", encoding="utf-8")
    assert main(args) == 1
    out, err = capsys.readouterr()
    assert out == ""
    assert "the run's jobs are not JSON" in err
