"""#314: the rig-lease HOLD of SongPlayer's resolume-snv jobs (scripts/rig_lease_hold.py).

The acquire's wait / outage / refusal rules on a fake clock, the heartbeat
and the release, and every subcommand end to end over a real local HTTP
server that answers like camera-box's write routes (rig_lease_write.py).
#370: camera-box issue 1580's contract - a declared `max_hold_s` + `reason`,
a final 403, the FIFO line's `queue_position`, `over_hold` past the hold.
"""

from __future__ import annotations

import json
import re
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

import pytest
from rig_lease_hold import (
    EXIT_CONFIG,
    EXIT_LOST,
    EXIT_OK,
    EXIT_REFUSED,
    EXIT_STILL_HELD,
    MAX_HOLD_S,
    MAX_WAIT_TOTAL_S,
    WAIT_PAST_RELEASE_S,
    acquire,
    heartbeat,
    main,
    read_state,
    release,
)

TOKEN = "t0ken"
LEASE = "0123456789abcdef0123456789abcdef"
BODY = {
    "repo": "zbynekdrlik/songplayer",
    "run_id": "43227731000",
    "run_url": "https://github.com/zbynekdrlik/songplayer/actions/runs/43227731000",
    "job": "Deploy to win-resolume",
    "max_hold_s": 900,
    "reason": "SongPlayer deploy to resolume-snv (run 43227731000)",
    "resources": "resolume-snv",
}
HELD = (
    409,
    {
        "acquired": False,
        "holder": {
            "repo": "zbynekdrlik/camera-box",
            "job": "full-path",
            "run_url": "https://github.com/zbynekdrlik/camera-box/actions/runs/1",
            "expected_release_at": "2026-11-12T08:10:40Z",
        },
        "queue_position": 2,
        "queue": [{"repo": "a"}, {"repo": "zbynekdrlik/songplayer"}, {"repo": "b"}],
    },
)
TAKEN = (200, {"acquired": True, "lease_id": LEASE})


class Clock:
    def __init__(self):
        self.now = 0.0
        self.sleeps: list[float] = []

    def __call__(self) -> float:
        return self.now

    def sleep(self, s: float) -> None:
        self.sleeps.append(s)
        self.now += s


def scripted(*replies):
    """A poster answering `replies` in order (None = no answer)."""
    calls: list[tuple[str, dict]] = []
    it = iter(replies)

    def post(path, body):
        calls.append((path, body))
        r = next(it)
        return None if r is None else ("http://dev1:8890", r)

    post.calls = calls
    return post


def run_acquire(post, max_wait=3600.0):
    clock, logs = Clock(), []
    code, state = acquire(post, BODY, 30.0, max_wait, clock, clock.sleep, logs.append)
    return code, state, clock, logs


# ---- acquire -------------------------------------------------------------------


def test_a_free_lease_is_taken_at_once():
    post = scripted(TAKEN)
    code, state, clock, _ = run_acquire(post)
    assert (code, state) == (EXIT_OK, {"lease_id": LEASE, "url": "http://dev1:8890"})
    assert post.calls == [("/rig-lease/acquire", BODY)]
    assert clock.sleeps == []


def test_another_holder_is_waited_out_every_30_s_then_taken():
    post = scripted(HELD, HELD, TAKEN)
    code, state, clock, logs = run_acquire(post)
    assert code == EXIT_OK and state["lease_id"] == LEASE
    assert clock.sleeps == [30.0, 30.0]
    assert any("zbynekdrlik/camera-box (job full-path" in line for line in logs)
    # #370: the place in camera-box's FIFO line is in every waiting line
    waiting = [line for line in logs if "waiting" in line]
    assert len(waiting) == 2
    assert all("queue position 2 of 3" in line for line in waiting)


def test_a_409_without_a_queue_position_still_waits():
    held = (409, {"acquired": False, "holder": HELD[1]["holder"]})
    code, state, clock, logs = run_acquire(scripted(held, TAKEN))
    assert code == EXIT_OK and state["lease_id"] == LEASE
    assert clock.sleeps == [30.0]
    assert not any("queue position" in line for line in logs)


@pytest.mark.parametrize(
    ("payload", "named"),
    [
        ({"error": "booking_required"}, "booking_required"),
        ({"error": "forbidden", "detail": "x"}, "forbidden"),
        ({}, "no reason given"),
    ],
)
def test_a_403_ends_the_acquire_at_once_naming_the_reason(payload, named):
    # #370: camera-box's 403 is final (over SongPlayer's ceiling, no booking)
    post = scripted((403, payload), TAKEN)
    code, state, clock, logs = run_acquire(post)
    assert (code, state) == (EXIT_REFUSED, None)
    assert len(post.calls) == 1 and clock.sleeps == []
    assert logs[-1].startswith("::error::rig lease hold: camera-box refused")
    assert named in logs[-1]
    assert "token" not in logs[-1]  # never misnamed as our misconfiguration
    # review of fefb0200: only booking_required is explained as a booking
    assert ("booking" in logs[-1].replace(named, "")) == (named == "booking_required")


def test_a_holder_past_the_bound_fails_the_job():
    post = scripted(*([HELD] * 5))
    code, state, clock, logs = run_acquire(post, max_wait=90.0)
    assert (code, state) == (EXIT_STILL_HELD, None)
    assert clock.sleeps == [30.0, 30.0, 30.0]
    assert logs[-1].startswith("::error::")


@pytest.mark.parametrize(
    "reply",
    [None, (503, {"error": "lease_io"}), (500, {}), (502, {}), (429, {})],
)
def test_a_service_that_does_not_answer_runs_the_job_unheld(reply):
    code, state, clock, logs = run_acquire(scripted(reply))
    assert (code, state) == (EXIT_OK, None)
    assert clock.sleeps == []
    assert logs[-1].startswith("::warning::")


def test_a_blip_after_a_holder_keeps_waiting_and_the_third_is_an_outage():
    post = scripted(HELD, None, None, None)
    code, state, clock, logs = run_acquire(post)
    assert (code, state) == (EXIT_OK, None)
    assert clock.sleeps == [30.0, 30.0, 30.0]
    assert logs[-1].startswith("::warning::")


def test_a_blip_then_the_lease_is_taken():
    code, state, _, _ = run_acquire(scripted(HELD, None, TAKEN))
    assert code == EXIT_OK and state["lease_id"] == LEASE


def test_a_server_without_write_routes_runs_the_job_unheld():
    code, state, _, logs = run_acquire(scripted((404, {"error": "not_found"})))
    assert (code, state) == (EXIT_OK, None)
    assert logs[-1].startswith("::warning::")


@pytest.mark.parametrize(
    "reply",
    [
        (401, {"error": "unauthorized"}),
        (400, {"error": "bad_field", "field": "resources"}),
        (200, {"acquired": True, "lease_id": "not-hex"}),
        (200, {"acquired": False}),
    ],
)
def test_a_refused_or_broken_acquire_fails_loudly(reply):
    code, state, _, logs = run_acquire(scripted(reply))
    assert (code, state) == (EXIT_CONFIG, None)
    assert logs[-1].startswith("::error::")


# ---- heartbeat / release ---------------------------------------------------------


def run_heartbeat(post, held_checks, max_seconds=5400.0):
    clock, logs = Clock(), []
    checks = iter(held_checks)
    code = heartbeat(
        post,
        LEASE,
        lambda: next(checks),
        30.0,
        max_seconds,
        clock,
        clock.sleep,
        logs.append,
    )
    return code, clock, logs


def test_the_heartbeat_beats_every_30_s_until_the_state_file_goes():
    ok = (200, {"refreshed": True})
    post = scripted(ok, ok, ok)
    code, clock, _ = run_heartbeat(post, [True, True, True, False])
    assert code == EXIT_OK
    assert post.calls == [("/rig-lease/heartbeat", {"lease_id": LEASE})] * 3
    assert clock.sleeps == [30.0] * 3


def test_an_unanswered_beat_is_tried_again():
    ok = (200, {"refreshed": True})
    post = scripted(None, (503, {}), ok)
    code, _, logs = run_heartbeat(post, [True, True, True, False])
    assert code == EXIT_OK and len(post.calls) == 3
    assert sum(line.startswith("::warning::") for line in logs) == 2


@pytest.mark.parametrize(
    "reply", [(404, {"error": "not_holder"}), (409, {"error": "over_hold"})]
)
def test_a_refused_beat_while_held_is_a_lost_lease(reply):
    code, _, logs = run_heartbeat(scripted(reply), [True, True])
    assert code == EXIT_LOST
    assert logs[-1].startswith("::error::rig lease hold: the lease is lost")


def test_a_beat_past_the_declared_hold_names_over_hold():
    # #370: the release is acquire + max_hold_s; past it the beat answers 409
    reply = scripted((409, {"error": "over_hold"}))
    code, _, logs = run_heartbeat(reply, [True, True])
    assert code == EXIT_LOST
    # still a lost lease (the line the #314 test reads), named for what it is
    assert logs[-1].startswith("::error::rig lease hold: the lease is lost")
    assert "the declared hold ran out" in logs[-1] and "over_hold" in logs[-1]


def test_a_refused_beat_right_after_the_release_is_no_loss():
    code, _, logs = run_heartbeat(
        scripted((404, {"error": "not_holder"})), [True, False]
    )
    assert code == EXIT_OK and logs == []


def test_the_heartbeat_stops_at_its_bound():
    ok = (200, {"refreshed": True})
    post = scripted(ok, ok, ok)
    code, _, _ = run_heartbeat(post, [True] * 10, max_seconds=90.0)
    assert code == EXIT_OK and len(post.calls) == 3


@pytest.mark.parametrize(
    ("reply", "line"),
    [
        ((200, {"released": True}), "rig lease hold: released"),
        ((200, {"released": False}), "::warning::rig lease hold: nothing to release"),
        (None, "::warning::rig lease hold: the release failed"),
        ((401, {"error": "unauthorized"}), "::warning::rig lease hold: the release"),
    ],
)
def test_the_release_never_fails_the_job(reply, line):
    logs: list[str] = []
    post = scripted(reply)
    assert release(post, LEASE, logs.append) == EXIT_OK
    assert post.calls == [("/rig-lease/release", {"lease_id": LEASE})]
    assert logs[-1].startswith(line)


# ---- end to end over HTTP ---------------------------------------------------------


class FakeLeaseServer:
    """camera-box's three write routes over one in-memory lease."""

    def __init__(self):
        self.holder: dict | None = None
        self.requests: list[tuple[str, str | None, dict]] = []
        server_self = self

        class Handler(BaseHTTPRequestHandler):
            def log_message(self, *args):
                pass

            def do_POST(self):
                raw = self.rfile.read(int(self.headers.get("Content-Length", "0")))
                body = json.loads(raw)
                auth = self.headers.get("Authorization")
                server_self.requests.append((self.path, auth, body))
                status, payload = server_self.answer(self.path, auth, body)
                data = json.dumps(payload).encode()
                self.send_response(status)
                self.send_header("Content-Type", "application/json")
                self.send_header("Content-Length", str(len(data)))
                self.end_headers()
                self.wfile.write(data)

        self.httpd = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        self.url = f"http://127.0.0.1:{self.httpd.server_address[1]}"
        threading.Thread(target=self.httpd.serve_forever, daemon=True).start()

    def answer(self, path, auth, body):
        if auth != f"Bearer {TOKEN}":
            return 401, {"error": "unauthorized"}
        if path == "/rig-lease/acquire":
            if "expected_secs" in body or not body.get("reason"):
                return 400, {"error": "bad_field", "field": "max_hold_s"}
            if body["max_hold_s"] > 1800:  # SongPlayer's ceiling, no booking
                return 403, {"error": "booking_required"}
            if self.holder is not None:
                return 409, {"acquired": False, "holder": self.holder}
            self.holder = {"repo": body["repo"], "lease_id": LEASE}
            return 200, {"acquired": True, "lease_id": LEASE}
        mine = self.holder is not None and body.get("lease_id") == LEASE
        if path == "/rig-lease/heartbeat":
            return (
                (200, {"refreshed": True}) if mine else (404, {"error": "not_holder"})
            )
        if path == "/rig-lease/release":
            self.holder = None if mine else self.holder
            return 200, {"released": mine}
        return 404, {"error": "not_found"}


@pytest.fixture
def lease_server():
    server = FakeLeaseServer()
    yield server
    server.httpd.shutdown()


def acquire_args(url, state_file, *extra):
    return [
        "acquire",
        "--url",
        url,
        "--repo",
        BODY["repo"],
        "--run-id",
        BODY["run_id"],
        "--run-url",
        BODY["run_url"],
        "--job",
        BODY["job"],
        "--resources",
        "resolume-snv",
        "--max-hold-s",
        str(BODY["max_hold_s"]),
        "--reason",
        BODY["reason"],
        "--state-file",
        str(state_file),
        *extra,
    ]


def test_acquire_heartbeat_release_end_to_end(lease_server, tmp_path, monkeypatch):
    monkeypatch.setenv("RIG_LEASE_TOKEN", TOKEN)
    state_file = tmp_path / "lease.json"
    dead = "http://127.0.0.1:9"  # nothing listens: the next URL is tried
    assert main(acquire_args(dead, state_file, "--url", lease_server.url)) == EXIT_OK
    assert read_state(state_file) == {"lease_id": LEASE, "url": lease_server.url}
    path, auth, body = lease_server.requests[0]
    assert (path, auth) == ("/rig-lease/acquire", f"Bearer {TOKEN}")
    assert body == BODY

    hb = ["heartbeat", "--state-file", str(state_file), "--max-seconds", "0.05"]
    assert main([*hb, "--interval", "0.01"]) == EXIT_OK
    assert ("/rig-lease/heartbeat", f"Bearer {TOKEN}", {"lease_id": LEASE}) in (
        lease_server.requests
    )

    assert main(["release", "--state-file", str(state_file)]) == EXIT_OK
    assert lease_server.holder is None
    assert not state_file.exists()


def test_a_lease_taken_from_us_ends_the_heartbeat_as_lost(
    lease_server, tmp_path, monkeypatch
):
    monkeypatch.setenv("RIG_LEASE_TOKEN", TOKEN)
    state_file = tmp_path / "lease.json"
    assert main(acquire_args(lease_server.url, state_file)) == EXIT_OK
    lease_server.holder = None  # reclaimed as stale by someone else
    log_file = tmp_path / "heartbeat.log"
    hb = ["heartbeat", "--state-file", str(state_file), "--interval", "0.01"]
    assert main([*hb, "--log-file", str(log_file)]) == EXIT_LOST
    # detached, it has no console: the loss is in its own log for the release
    assert "::error::rig lease hold: the lease is lost" in log_file.read_text()


def test_a_wrong_token_fails_the_acquire(lease_server, tmp_path, monkeypatch):
    monkeypatch.setenv("RIG_LEASE_TOKEN", "wrong")
    state_file = tmp_path / "lease.json"
    assert main(acquire_args(lease_server.url, state_file)) == EXIT_CONFIG
    assert not state_file.exists()


def test_no_token_runs_unheld_and_never_calls_the_server(
    lease_server, tmp_path, monkeypatch, capsys
):
    monkeypatch.delenv("RIG_LEASE_TOKEN", raising=False)
    state_file = tmp_path / "lease.json"
    state_file.write_text('{"lease_id": "%s", "url": "http://x"}' % LEASE)  # stale
    assert main(acquire_args(lease_server.url, state_file)) == EXIT_OK
    assert lease_server.requests == []
    assert not state_file.exists()
    assert "no RIG_LEASE_TOKEN" in capsys.readouterr().out
    assert main(["release", "--state-file", str(state_file)]) == EXIT_OK
    assert main(["heartbeat", "--state-file", str(state_file)]) == EXIT_OK


def test_a_held_lease_past_the_bound_fails_end_to_end(
    lease_server, tmp_path, monkeypatch
):
    monkeypatch.setenv("RIG_LEASE_TOKEN", TOKEN)
    lease_server.holder = {"repo": "zbynekdrlik/camera-box", "job": "full-path"}
    state_file = tmp_path / "lease.json"
    args = acquire_args(lease_server.url, state_file, "--max-wait-seconds", "0")
    assert main(args) == EXIT_STILL_HELD
    assert not state_file.exists()


def test_a_hold_over_the_ceiling_is_refused_end_to_end(
    lease_server, tmp_path, monkeypatch
):
    monkeypatch.setenv("RIG_LEASE_TOKEN", TOKEN)
    state_file = tmp_path / "lease.json"
    args = acquire_args(lease_server.url, state_file)
    args[args.index("--max-hold-s") + 1] = "1801"
    assert main(args) == EXIT_REFUSED
    assert len(lease_server.requests) == 1  # final: never retried
    assert not state_file.exists()


@pytest.mark.parametrize("secs", ["59", "14401"])
def test_max_hold_s_outside_the_contracts_bounds_is_refused(tmp_path, secs):
    args = acquire_args("http://dev1:8890", tmp_path / "s.json")
    args[args.index("--max-hold-s") + 1] = secs
    with pytest.raises(SystemExit):
        main(args)


@pytest.mark.parametrize("secs", ["60", "14400"])
def test_max_hold_s_at_the_contracts_bounds_is_sent(
    lease_server, tmp_path, monkeypatch, secs
):
    monkeypatch.setenv("RIG_LEASE_TOKEN", TOKEN)
    args = acquire_args(lease_server.url, tmp_path / "s.json")
    args[args.index("--max-hold-s") + 1] = secs
    main(args)
    assert lease_server.requests[0][2]["max_hold_s"] == int(secs)


@pytest.mark.parametrize("reason", ["", "   ", "a\nb", "x" * 201])
def test_a_reason_that_is_not_one_line_of_200_is_refused(tmp_path, reason):
    args = acquire_args("http://dev1:8890", tmp_path / "s.json")
    args[args.index("--reason") + 1] = reason
    with pytest.raises(SystemExit):
        main(args)


def test_a_reason_of_exactly_200_is_sent(lease_server, tmp_path, monkeypatch):
    monkeypatch.setenv("RIG_LEASE_TOKEN", TOKEN)
    args = acquire_args(lease_server.url, tmp_path / "s.json")
    args[args.index("--reason") + 1] = "y" * 200
    assert main(args) == EXIT_OK
    assert lease_server.requests[0][2]["reason"] == "y" * 200


@pytest.mark.parametrize("text", ['{"lease_id": "x", "url": "http://dev1:8890"}', "{"])
def test_a_corrupt_state_file_releases_nothing_and_never_fails(tmp_path, capsys, text):
    # review of d07029c3: a ValueError here failed the always() step
    state_file = tmp_path / "lease.json"
    state_file.write_text(text)
    assert main(["release", "--state-file", str(state_file)]) == EXIT_OK
    assert not state_file.exists()
    assert "::warning::" in capsys.readouterr().out
    state_file.write_text(text)
    assert main(["heartbeat", "--state-file", str(state_file)]) == EXIT_OK


LOST_LINE = (
    "10:00:00Z ::error::rig lease hold: the lease is lost - the declared hold"
    " ran out (409 over_hold): this job is past its max_hold_s\n"
)


@pytest.mark.parametrize(
    ("log_text", "code"),
    [
        (None, EXIT_OK),
        ("10:00:00Z rig lease hold: released\n", EXIT_OK),
        (LOST_LINE, EXIT_LOST),
    ],
)
def test_the_release_fails_the_job_that_lost_its_lease_mid_job(
    lease_server, tmp_path, monkeypatch, capsys, log_text, code
):
    # review of fefb0200: a job past its declared hold (or reclaimed) ran part
    # of its box work unheld; the detached heartbeat's exit code is read by
    # nobody, so the release step reads its log and fails the job
    monkeypatch.setenv("RIG_LEASE_TOKEN", TOKEN)
    state_file = tmp_path / "lease.json"
    log_file = tmp_path / "heartbeat.log"
    if log_text is not None:
        log_file.write_text(log_text)
    assert main(acquire_args(lease_server.url, state_file)) == EXIT_OK
    args = [
        "release",
        "--state-file",
        str(state_file),
        "--heartbeat-log",
        str(log_file),
    ]
    assert main(args) == code
    assert lease_server.holder is None  # released either way
    out = capsys.readouterr().out
    assert ("::error::rig lease hold: this job lost its lease" in out) == (
        code == EXIT_LOST
    )


@pytest.mark.parametrize("state_text", [None, "{"])
def test_a_lost_lease_fails_the_release_with_no_or_a_corrupt_state_file(
    tmp_path, state_text
):
    log_file = tmp_path / "heartbeat.log"
    log_file.write_text(LOST_LINE)
    state_file = tmp_path / "state.json"
    if state_text is not None:
        state_file.write_text(state_text)
    args = ["release", "--state-file", str(state_file)]
    assert main([*args, "--heartbeat-log", str(log_file)]) == EXIT_LOST


def test_a_heartbeat_stops_quietly_when_the_state_file_holds_another_lease(
    lease_server, tmp_path, monkeypatch
):
    # review round 2: a beater that outlived its job (the deploy's) saw the
    # E2E job's new state file at the same path and beat its OLD lease id:
    # 404 while "held" wrote a lost-lease line into the E2E job's log
    monkeypatch.setenv("RIG_LEASE_TOKEN", TOKEN)
    state_file = tmp_path / "lease.json"
    assert main(acquire_args(lease_server.url, state_file)) == EXIT_OK
    log_file = tmp_path / "heartbeat.log"
    hb = ["heartbeat", "--state-file", str(state_file), "--interval", "0.05"]
    hb += ["--max-seconds", "3", "--log-file", str(log_file)]
    result: list[int] = []
    beater = threading.Thread(target=lambda: result.append(main(hb)))
    beater.start()
    for _ in range(200):  # the first beat of lease A
        if any(r[0] == "/rig-lease/heartbeat" for r in lease_server.requests):
            break
        threading.Event().wait(0.01)
    # lease A is gone (released by its job) and the next job wrote lease B
    lease_server.holder = None
    state_file.write_text(json.dumps({"lease_id": "f" * 32, "url": lease_server.url}))
    beater.join(timeout=10)
    assert result == [EXIT_OK]
    assert not log_file.exists() or "lost" not in log_file.read_text()


def test_the_release_deletes_the_state_file_before_it_posts(
    lease_server, tmp_path, monkeypatch
):
    # review of d07029c3: a beat between the release and the delete logged a
    # false "lease is lost"; with the file gone first the heartbeat stops
    monkeypatch.setenv("RIG_LEASE_TOKEN", TOKEN)
    state_file = tmp_path / "lease.json"
    assert main(acquire_args(lease_server.url, state_file)) == EXIT_OK
    seen = []
    answer = lease_server.answer

    def spy(path, auth, body):
        if path == "/rig-lease/release":
            seen.append(state_file.exists())
        return answer(path, auth, body)

    lease_server.answer = spy
    assert main(["release", "--state-file", str(state_file)]) == EXIT_OK
    assert seen == [False]
    assert lease_server.holder is None


# ---- the wiring in ci.yml ------------------------------------------------------------


def ci_jobs() -> dict[str, list[str]]:
    """Each ci.yml job's steps, as text blocks (the Eval job has no YAML lib)."""
    ci = (
        Path(__file__).resolve().parents[2] / ".github" / "workflows" / "ci.yml"
    ).read_text(encoding="utf-8")
    body = ci.split("\njobs:\n", 1)[1]
    jobs: dict[str, list[str]] = {}
    for chunk in re.split(r"\n(?=  [A-Za-z0-9_-]+:\n)", "\n" + body):
        head, _, rest = chunk.strip("\n").partition("\n")
        if not head.startswith("  ") or head.startswith("   "):
            continue
        jobs[head.strip().rstrip(":")] = re.split(r"\n(?=      - )", rest)[1:]
    return jobs


def test_every_job_that_takes_the_lease_releases_it_always_last():
    holders = {
        job: steps
        for job, steps in ci_jobs().items()
        if any("rig_lease_hold.py acquire" in s for s in steps)
    }
    assert set(holders) == {"deploy-resolume", "e2e-resolume"}, set(holders)
    for job, steps in holders.items():
        acquire_at = next(i for i, s in enumerate(steps) if "hold.py acquire" in s)
        gate_at = next(
            i for i, s in enumerate(steps) if "rig_lease_gate.py --own-repo" in s
        )
        # #370: the acquire IS the wait (its 409 retries keep our place in
        # camera-box's FIFO line); the gate right after it reads our own
        # hold, or still waits when the job runs unheld (no token, 404,
        # an outage)
        assert gate_at == acquire_at + 1, job
        assert "secrets.RIG_LEASE_TOKEN" in steps[acquire_at], job
        assert "Start-Process" in steps[acquire_at], job
        assert "-Redirect" not in steps[acquire_at], job  # would hang the step
        last = steps[-1]
        if "upload-artifact" in last:  # failure-only report after it is fine
            last = steps[-2]
        assert "rig_lease_hold.py release" in last, job
        assert "--heartbeat-log $hblog" in last, job  # a lost lease fails it
        assert "if: always()" in last, job
        assert "secrets.RIG_LEASE_TOKEN" in last, job


# SongPlayer's ceiling at camera-box (camera-box issue 1580); more needs a booking
CEILING_S = 1800


def test_each_job_declares_a_real_hold_and_a_reason_naming_it():
    jobs = ci_jobs()
    expected = {"deploy-resolume": ("900", "deploy"), "e2e-resolume": ("1800", "E2E")}
    for job, (hold, word) in expected.items():
        step = next(s for s in jobs[job] if "rig_lease_hold.py acquire" in s)
        assert "--expected-secs" not in step, job
        declared = re.search(r"--max-hold-s (\d+)", step)
        assert declared and declared.group(1) == hold, job
        assert 60 <= int(hold) <= CEILING_S, job
        reason = re.search(r'--reason "([^"]+)"', step)
        assert reason, job
        assert word in reason.group(1) and "resolume-snv" in reason.group(1), job
        assert "github.run_id" in reason.group(1), job
        # review of fefb0200: the detached heartbeat ends shortly after the
        # declared hold, so no beater outlives it by hours - but beats past it
        # (three 30 s beats) so a job still running reads 409 over_hold
        beat = re.search(r'"heartbeat",.*"--max-seconds", "(\d+)"', step)
        assert beat and int(beat.group(1)) == int(hold) + 90, job


def test_a_deploy_that_lost_its_lease_still_runs_the_e2e_and_fails_the_run():
    # review round 2: failing the deploy job at its release skipped the E2E
    # job (its post-deploy suite and the #308 transport restore); the deploy
    # reports the loss as an output and the E2E job's release fails on it
    jobs = ci_jobs()
    deploy_release = jobs["deploy-resolume"][-1]
    assert "id: lease_release" in deploy_release
    assert "lease_lost=true" in deploy_release
    assert "GITHUB_OUTPUT" in deploy_release
    ci = (
        Path(__file__).resolve().parents[2] / ".github" / "workflows" / "ci.yml"
    ).read_text(encoding="utf-8")
    deploy = ci.split("\n  deploy-resolume:", 1)[1].split("\n  e2e-resolume:", 1)[0]
    assert "lease_lost: ${{ steps.lease_release.outputs.lease_lost }}" in deploy
    e2e_release = [s for s in jobs["e2e-resolume"] if "hold.py release" in s][0]
    assert "needs.deploy-resolume.outputs.lease_lost" in e2e_release


# ---- the wait follows the holder's declared release (16.12.2026) -------------
# Two release deploys failed "still held after 60 min" while camera-box held
# the lease to a release it had DECLARED past our 60 min. The acquire waits
# until the holder's `expected_release_at` + WAIT_PAST_RELEASE_S, at most
# MAX_WAIT_TOTAL_S, and fails only on a holder past its own declaration.

EPOCH_0 = 1_797_407_200.0  # 2026-12-16T07:46:40Z, the fake clock's 0 on the wall


def held_until(iso: str):
    payload = json.loads(json.dumps(HELD[1]))
    payload["holder"]["expected_release_at"] = iso
    return (409, payload)


def run_acquire_at(post, max_wait=3600.0):
    clock, logs = Clock(), []
    code, state = acquire(
        post,
        BODY,
        30.0,
        max_wait,
        clock,
        clock.sleep,
        logs.append,
        wall=lambda: EPOCH_0 + clock.now,
    )
    return code, state, clock, logs


def test_a_holder_declaring_a_release_past_the_bound_is_waited_for():
    # declared release 90 min after the start: our 60 min bound must not end it
    release = "2026-12-16T09:16:40Z"
    post = scripted(*([held_until(release)] * 200), TAKEN)
    code, state, clock, logs = run_acquire_at(post)
    assert code == EXIT_OK and state["lease_id"] == LEASE
    assert clock.now == 200 * 30.0  # 100 min, past 60, inside 90 + 10


def test_a_holder_past_its_declared_release_and_grace_fails_naming_the_overrun():
    release = "2026-12-16T09:16:40Z"  # 90 min after the start
    post = scripted(*([held_until(release)] * 400))
    code, state, clock, logs = run_acquire_at(post)
    assert (code, state) == (EXIT_STILL_HELD, None)
    # 90 min + WAIT_PAST_RELEASE_S (10 min), exactly
    assert clock.now == 100 * 60.0
    assert logs[-1].startswith("::error::")
    assert "past its declared release" in logs[-1]


def test_a_declared_release_inside_the_bound_keeps_the_bound():
    release = "2026-12-16T08:06:40Z"  # 20 min after the start
    post = scripted(*([held_until(release)] * 400))
    code, _, clock, _ = run_acquire_at(post)
    assert code == EXIT_STILL_HELD
    assert clock.now == 3600.0


def test_the_wait_never_passes_the_ceiling_whatever_the_holder_declares():
    release = "2026-12-17T07:46:40Z"  # 24 h after the start
    post = scripted(*([held_until(release)] * 2000))
    code, _, clock, _ = run_acquire_at(post)
    assert code == EXIT_STILL_HELD
    assert clock.now == MAX_WAIT_TOTAL_S


@pytest.mark.parametrize("eta", [None, "", "unknown", "2026-13-40T99:00:00Z", 7])
def test_an_unreadable_declared_release_keeps_the_bound(eta):
    held = (409, {"acquired": False, "holder": dict(HELD[1]["holder"])})
    held[1]["holder"]["expected_release_at"] = eta
    code, _, clock, _ = run_acquire_at(scripted(*([held] * 400)))
    assert code == EXIT_STILL_HELD
    assert clock.now == 3600.0


def test_the_ceiling_is_camera_boxs_longest_hold_plus_the_grace():
    assert WAIT_PAST_RELEASE_S == 600
    assert MAX_WAIT_TOTAL_S == MAX_HOLD_S + WAIT_PAST_RELEASE_S


def test_the_hold_steps_and_the_deploy_job_outlast_the_longest_wait():
    # 16.12.2026: the wait now runs up to MAX_WAIT_TOTAL_S; a step or job
    # bound under it would cut the wait in GitHub instead of in the script
    ci = (
        Path(__file__).resolve().parents[2] / ".github" / "workflows" / "ci.yml"
    ).read_text(encoding="utf-8")
    for job, steps in ci_jobs().items():
        for step in steps:
            if "rig_lease_hold.py acquire" in step:
                bound = re.search(r"timeout-minutes: (\d+)", step)
                assert bound, job
                assert int(bound.group(1)) * 60 > MAX_WAIT_TOTAL_S, job
                assert "--max-wait-seconds 3600" in step, job
    deploy = ci.split("\n  deploy-resolume:\n", 1)[1].split("\n    steps:\n", 1)[0]
    job_bound = re.search(r"\n    timeout-minutes: (\d+)", deploy)
    assert job_bound and int(job_bound.group(1)) * 60 > MAX_WAIT_TOTAL_S + 1200


def test_the_ceiling_names_our_own_bound_never_the_holders_overrun():
    release = "2026-12-17T07:46:40Z"  # 24 h out: the holder is inside it
    code, _, clock, logs = run_acquire_at(scripted(*([held_until(release)] * 2000)))
    assert code == EXIT_STILL_HELD
    assert "our 250 min ceiling" in logs[-1]
    assert "past its declared release" not in logs[-1]


def test_a_holder_past_a_release_declared_inside_the_bound_is_named_so():
    release = "2026-12-16T08:06:40Z"  # 20 min out, still held at 60 min
    code, _, _, logs = run_acquire_at(scripted(*([held_until(release)] * 400)))
    assert code == EXIT_STILL_HELD
    assert "past its declared release" in logs[-1]


def test_a_later_holder_with_no_readable_release_ends_at_the_bound():
    # A declares 200 min, releases at 100 min; B takes it and declares nothing:
    # B is waited for under the plain 60 min rule from then on, never A's 210
    a = held_until("2026-12-16T11:06:40Z")
    b = (409, {"acquired": False, "holder": {"repo": "x/y", "job": "j"}})
    code, _, clock, logs = run_acquire_at(scripted(*([a] * 200), *([b] * 400)))
    assert code == EXIT_STILL_HELD
    assert clock.now == 200 * 30.0
    assert "still held after 100 min" in logs[-1]


def test_the_deploy_job_and_the_e2e_job_outlast_the_acquire_plus_their_gates():
    # review of 7dc59d1a: unheld after a long acquire (an outage), each gate
    # step may still wait its 60 min before the box work
    ci = (
        Path(__file__).resolve().parents[2] / ".github" / "workflows" / "ci.yml"
    ).read_text(encoding="utf-8")
    for job in ("deploy-resolume", "e2e-resolume"):
        head = ci.split(f"\n  {job}:\n", 1)[1].split("\n    steps:\n", 1)[0]
        bound = re.search(r"\n    timeout-minutes: (\d+)", head)
        assert bound, job
        gates = sum(r"scripts\rig_lease_gate.py --" in s for s in ci_jobs()[job])
        need = MAX_WAIT_TOTAL_S + gates * 3600 + 1800
        assert int(bound.group(1)) * 60 >= need, (job, need / 60)
