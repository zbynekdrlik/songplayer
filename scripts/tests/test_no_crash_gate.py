"""#414: the E2E job of each box fails over a build that crashed since its
deploy (e2e/no-crash.mjs): the keeper brings a crashed app back in seconds, so
the suite alone can pass. And SNV's "start the app the box had" is checked.
"""

import http.server
import json
import os
import subprocess
import threading
from pathlib import Path

import pytest
import yaml

_REPO = Path(__file__).resolve().parents[2]
_WORKFLOWS = _REPO / ".github" / "workflows"
_SINCE = 1_800_000_000_000


def _gate(answer, since=str(_SINCE)):
    """The script's exit code and output over an app that answers `answer`."""

    class App(http.server.BaseHTTPRequestHandler):
        def do_GET(self):
            ok = self.path == "/api/v1/crash-restarts" and answer is not None
            self.send_response(200 if ok else 503)
            self.end_headers()
            self.wfile.write(json.dumps(answer).encode())

        def log_message(self, *_):
            pass

    server = http.server.HTTPServer(("127.0.0.1", 0), App)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    env = {
        **os.environ,
        "SONGPLAYER_URL": f"http://127.0.0.1:{server.server_port}",
        "SP_ANSWER_WITHIN_MS": "0",
    }
    try:
        done = subprocess.run(
            ["node", str(_REPO / "e2e" / "no-crash.mjs"), since],
            check=False,
            env=env,
            capture_output=True,
            text=True,
            timeout=60,
        )
    finally:
        server.shutdown()
    return done.returncode, done.stdout


def _answer(kept=True, *ends, error=None):
    ends = [
        {
            "at_ms": at,
            "exit_code": code,
            "ran_s": 9,
            "streak": 1,
            "restart_in_s": 2,
        }
        for at, code in ends
    ]
    return {"kept": kept, "ends": ends, "now_ms": _SINCE + 1, "error": error}


def test_a_watched_app_with_no_crash_since_the_deploy_passes():
    code, out = _gate(_answer(True, (_SINCE - 1, 3)))
    assert code == 0, out


@pytest.mark.parametrize(
    ("answer", "says"),
    [
        (_answer(True, (_SINCE, 0xC0000005)), "0xc0000005"),
        (_answer(True, (_SINCE - 1, 3), (_SINCE + 5, None)), "unknown"),
        (_answer(False), "no keeper"),
        (_answer(None), "no keeper"),
        (None, "does not answer: HTTP 503"),
        (_answer(True, error="crash-restarts.json: refused"), "json: refused"),
        ({"kept": True, "ends": [], "now_ms": _SINCE}, "undefined"),
    ],
)
def test_a_crash_no_keeper_or_no_answer_fails(answer, says):
    code, out = _gate(answer)
    assert code == 1
    assert says in out


def test_a_deploy_with_no_time_fails():
    code, out = _gate(_answer(), since="")
    assert code == 1
    assert "when was the deploy" in out


def _jobs(name):
    text = (_WORKFLOWS / name).read_text(encoding="utf-8")
    return yaml.safe_load(text)["jobs"]


def _step(job, needle):
    (at,) = [i for i, s in enumerate(job["steps"]) if needle in s.get("run", "")]
    return at, job["steps"][at]


@pytest.mark.parametrize(
    ("workflow", "deploy", "e2e", "suite"),
    [
        ("ci.yml", "deploy-resolume", "e2e-resolume", "--config=post-deploy.config.ts"),
        ("deploy-pp.yml", "deploy-pp", "e2e-pp", "--config=post-deploy-pp.config.ts"),
    ],
)
def test_both_e2e_jobs_end_with_the_gate(workflow, deploy, e2e, suite):
    jobs = _jobs(workflow)
    at, gate = _step(jobs[e2e], "no-crash.mjs")
    assert at > _step(jobs[e2e], suite)[0]
    assert "!cancelled()" in gate["if"], "after a failed suite too"
    assert "$LASTEXITCODE" in gate["run"]
    # Its time is taken once the old app and its keeper are gone.
    output = f"needs.{deploy}.outputs.stopped_at_ms"
    assert output in gate["env"]["STOPPED_AT_MS"]
    _, stop = _step(jobs[deploy], "stopped_at_ms=")
    assert jobs[deploy]["outputs"]["stopped_at_ms"] == (
        "${{ steps." + stop["id"] + ".outputs.stopped_at_ms }}"
    )
    assert stop["run"].index("app-gone.ps1") < stop["run"].index("stopped_at_ms=")


def test_snv_sees_the_app_the_box_had_come_back():
    _, launch = _step(
        _jobs("ci.yml")["deploy-resolume"], "starting the app the box had"
    )
    had = launch["run"].split("starting the app the box had", 1)[1]
    had = had.split("# #361: the task is MediaPlayer", 1)[0]
    # Task Scheduler ignores a start while the ended app's instance still reads
    # Running, and `schtasks /run` alone proves nothing.
    order = [
        "Stop-ScheduledTask",
        '-eq "Running"',
        "schtasks.exe /run",
        "$LASTEXITCODE",
        "/api/v1/status",
        "/api/v1/crash-restarts",
        "-eq $true",
        "no keeper",
        "throw",
    ]
    places = [had.index(part) for part in order]
    assert places == sorted(places)
    assert "$back" in had.split("throw", 1)[1], "the error names the result"
