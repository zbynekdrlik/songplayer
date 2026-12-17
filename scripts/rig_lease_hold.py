#!/usr/bin/env python3
"""Rig-lease HOLD for SongPlayer's resolume-snv jobs (#314).

`rig_lease_gate.py` only WAITS while another repo holds the dev1 rig lease; it
never takes it, so a camera-box run could start in the middle of our deploy or
E2E. This script makes a SongPlayer job a real holder through camera-box's
write routes (camera-box issues 1432 and 1580, `scripts/rig_lease_write.py`):
camera-box manages the rig, and every holder declares how long it holds it
and why (#370).

  POST /rig-lease/acquire   {repo, run_id, run_url, job, max_hold_s, reason,
                             resources}
       max_hold_s 60..14400 = the WHOLE hold; reason one line, <= 200 chars
       200 {acquired: true, lease_id, ...}
       409 {acquired: false, holder, queue_position, queue, ...} = waiting
           in camera-box's FIFO line (camera-box itself always first); a
           retry every 30 s keeps the place
       403 {error: booking_required, ...} = over SongPlayer's ceiling
           (1800 s) with no camera-box booking: FINAL, never retried
  POST /rig-lease/heartbeat {lease_id}   200 / 404 not_holder / 409 over_hold
       The release is acquire + max_hold_s; a beat never moves it, and a
       beat past it answers 409 over_hold.
  POST /rig-lease/release   {lease_id}   200 {released: bool}, idempotent
  (POST /rig-lease/extend {lease_id, max_hold_s, reason} -> 200 or 403
  extend_not_granted exists; SongPlayer never extends: a job past its
  declared hold is a finding, not something to slide.)
  401 without the bearer token, 400 on a bad field, 503 lease_io.

Three subcommands, one per workflow step:

- `acquire` (the job's first box step, BEFORE the gate: the acquire is the
  wait, so the job holds its place in camera-box's line): takes `resources`
  (resolume-snv) for `--max-hold-s` with `--reason`, waiting while another
  holder answers 409 (every `--poll-seconds`, at most `--max-wait-seconds`,
  then exit 3 like the gate; each waiting line names the holder and our
  `queue_position`; a 5xx or 429 answer counts as no answer). Taken -> the
  lease id and the URL that took it go into `--state-file`. No token in
  `RIG_LEASE_TOKEN`, a server without the write routes (404) or a lease
  service that does not answer (the gate's own outage rule: `OUTAGE_READS`
  reads in a row once a holder was seen, else at once) -> a WARN and exit 0
  with no state file: the job runs unheld, and the gate step right after it
  does the waiting. A 403 -> exit 5 at once, naming camera-box's reason. A
  refused token (401) or a refused field (400) is our own misconfiguration
  -> exit 2, loudly.
- `heartbeat` (started detached by the acquire step, `--log-file`): beats every
  `--interval` (30 s; a silent remote holder is reclaimable after 180 s)
  while the state file exists and still names its lease, at most
  `--max-seconds`. The server refusing
  the beat (404 / 409) while the state file still exists = the lease is lost
  (409 `over_hold`: our declared hold ran out): an `::error::` line and
  exit 4. An unreachable beat is a WARN, the next one is tried.
- `release` (an `always()` last step of the job): releases the state file's
  lease and deletes the file. No file -> nothing to release. A release that
  does not answer is a WARN (the lease goes stale 180 s after the last beat).
  With `--heartbeat-log`, a lease the heartbeat logged as lost (past the
  declared hold, or reclaimed) -> exit 4 after the release: the job ran
  part of its box work unheld, so it fails (#370).

Stdlib only: it runs on resolume-snv's `C:\\Program Files\\Python312`.
"""

from __future__ import annotations

import argparse
import http.client
import json
import os
import re
import sys
import time
import urllib.error
import urllib.request
from collections.abc import Callable, Sequence
from datetime import datetime
from pathlib import Path
from typing import Any

from rig_lease_gate import OUTAGE_READS, is_http_url, one_line

ACQUIRE = "/rig-lease/acquire"
HEARTBEAT = "/rig-lease/heartbeat"
RELEASE = "/rig-lease/release"

TOKEN_ENV = "RIG_LEASE_TOKEN"
DEFAULT_POLL_SECONDS = 30.0
DEFAULT_MAX_WAIT_SECONDS = 3600.0
DEFAULT_INTERVAL_SECONDS = 30.0
# camera-box's bounds of `max_hold_s` and `reason` (camera-box issue 1580).
MIN_HOLD_S = 60
MAX_HOLD_S = 14400
# 16.12.2026: the acquire waits until the holder's declared release
# (`expected_release_at`) + this grace, at most MAX_WAIT_TOTAL_S: a holder
# that declared a hold past `--max-wait-seconds` is waited for, never failed
# on (two release deploys did that the same day); only a holder past its own
# declaration fails the job.
WAIT_PAST_RELEASE_S = 600
MAX_WAIT_TOTAL_S = 15000
MAX_REASON_CHARS = 200
POST_TIMEOUT_SECONDS = 10.0
MAX_BODY_BYTES = 65_536
LEASE_ID = re.compile(r"[0-9a-f]{32}")

EXIT_OK = 0
EXIT_CONFIG = 2
EXIT_STILL_HELD = 3
EXIT_LOST = 4
EXIT_REFUSED = 5

Reply = tuple[int, dict[str, Any]]
Post = Callable[[str, dict[str, Any]], "tuple[str, Reply] | None"]
Log = Callable[[str], None]


def post_json(
    url: str,
    body: dict[str, Any],
    token: str,
    timeout: float = POST_TIMEOUT_SECONDS,
) -> Reply | None:
    """POST `body` to `url` with the bearer token; (status, JSON object) or
    None when nothing answered with a JSON object."""
    req = urllib.request.Request(
        url,
        data=json.dumps(body).encode("utf-8"),
        method="POST",
        headers={
            "Content-Type": "application/json",
            "Authorization": f"Bearer {token}",
        },
    )
    try:
        try:
            with urllib.request.urlopen(req, timeout=timeout) as resp:
                status, raw = resp.status, resp.read(MAX_BODY_BYTES + 1)
        except urllib.error.HTTPError as e:
            status, raw = e.code, e.read(MAX_BODY_BYTES + 1)
        if len(raw) > MAX_BODY_BYTES:
            return None
        doc = json.loads(raw)
    except (OSError, ValueError, RecursionError, http.client.HTTPException):
        return None
    if not isinstance(doc, dict):
        return None
    return status, doc


def make_post(bases: Sequence[str], token: str, log: Log) -> Post:
    """A poster over `bases`: the first base that answers wins; its reply and
    the base are returned."""

    def post(path: str, body: dict[str, Any]) -> tuple[str, Reply] | None:
        for base in bases:
            reply = post_json(base.rstrip("/") + path, body, token)
            if reply is not None:
                return base, reply
            log(f"rig lease hold: {base}{path} did not answer with JSON")
        return None

    return post


def describe(payload: dict[str, Any]) -> str:
    holder = payload.get("holder") or {}
    if not isinstance(holder, dict):
        holder = {}
    repo = holder.get("repo") or "an unknown holder"
    job = holder.get("job") or "?"
    run = holder.get("run_url") or holder.get("run_id") or "?"
    eta = holder.get("expected_release_at") or "unknown"
    text = f"{repo} (job {job}, run {run}), expected release {eta}"
    position, queue = payload.get("queue_position"), payload.get("queue")
    if isinstance(position, int) and not isinstance(position, bool):
        length = f" of {len(queue)}" if isinstance(queue, list) else ""
        text += f"; our queue position {position}{length}"
    return one_line(text)


def declared_release(payload: dict[str, Any]) -> float | None:
    """The holder's `expected_release_at` as epoch seconds, None unreadable."""
    holder = payload.get("holder")
    eta = holder.get("expected_release_at") if isinstance(holder, dict) else None
    if not isinstance(eta, str) or not eta:
        return None
    try:
        when = datetime.fromisoformat(eta.replace("Z", "+00:00"))
    except ValueError:
        return None
    if when.tzinfo is None:
        return None
    return when.timestamp()


def acquire(
    post: Post,
    body: dict[str, Any],
    poll_seconds: float,
    max_wait_seconds: float,
    clock: Callable[[], float],
    sleep: Callable[[float], None],
    log: Log,
    wall: Callable[[], float] = time.time,
) -> tuple[int, dict[str, str] | None]:
    """Take the lease (the module doc); (exit code, state to keep or None).

    The wait ends at `max_wait_seconds`, or later at the holder's declared
    release + WAIT_PAST_RELEASE_S, never past MAX_WAIT_TOTAL_S from the start.
    """
    start = clock()
    bound = start + max_wait_seconds
    deadline = bound
    until: float | None = None
    ceiling = start + MAX_WAIT_TOTAL_S
    held: dict[str, Any] | None = None  # the last 409 payload
    unreachable = 0
    while True:
        answer = post(ACQUIRE, body)
        status = answer[1][0] if answer else None
        # 503 lease_io, any other 5xx or a 429 (a proxy, a restart) = the
        # service is not answering usefully: the outage rule, never our fault
        if answer is None or status == 429 or status >= 500:
            unreachable += 1
            if held is None or unreachable >= OUTAGE_READS:
                log(
                    "::warning::rig lease hold: the lease service does not answer -"
                    " this job runs without holding the lease"
                )
                return EXIT_OK, None
            log(
                f"rig lease hold: no answer ({unreachable} of {OUTAGE_READS} in a row)"
                " right after it was held - still treating it as held"
            )
        else:
            unreachable = 0
            base, (status, payload) = answer
            lease_id = payload.get("lease_id")
            if status == 200 and payload.get("acquired") is True:
                if not isinstance(lease_id, str) or not LEASE_ID.fullmatch(lease_id):
                    log(
                        "::error::rig lease hold: the acquire answered no valid"
                        " lease_id - not holding"
                    )
                    return EXIT_CONFIG, None
                log(
                    f"rig lease hold: taken at {base} for {body['resources']}"
                    f" (declared hold {body['max_hold_s']} s:"
                    f" {one_line(body['reason'])})"
                )
                return EXIT_OK, {"lease_id": lease_id, "url": base}
            if status == 404:
                log(
                    f"::warning::rig lease hold: {base} has no write routes (404) -"
                    " this job runs without holding the lease"
                )
                return EXIT_OK, None
            if status == 403:
                why = one_line(payload.get("error") or "no reason given")
                hint = ""
                if payload.get("error") == "booking_required":
                    hint = (
                        f" - a hold of {body['max_hold_s']} s needs a camera-box"
                        " booking"
                    )
                log(
                    f"::error::rig lease hold: camera-box refused the acquire (403"
                    f" {why}){hint}; not retried"
                )
                return EXIT_REFUSED, None
            if status != 409:
                error = one_line(payload.get("error", ""))
                field = one_line(payload.get("field", ""))
                log(
                    f"::error::rig lease hold: the acquire was refused ({status}"
                    f" {error} {field}) - our token or request is wrong"
                )
                return EXIT_CONFIG, None
            held = payload
            # every 409 judged on its OWN holder's declaration: a later holder
            # with no readable release falls back to the plain bound
            release_at = declared_release(payload)
            until = None
            if release_at is not None:
                until = clock() + (release_at - wall()) + WAIT_PAST_RELEASE_S
            ceiling = start + MAX_WAIT_TOTAL_S
            deadline = bound if until is None else max(bound, min(until, ceiling))
        remaining = deadline - clock()
        if remaining <= 0:
            waited = (clock() - start) / 60
            if until is not None and until > ceiling:
                why = f"our {MAX_WAIT_TOTAL_S // 60} min ceiling reached"
            elif until is not None and clock() >= until:
                why = "the holder is past its declared release"
            else:
                why = f"still held after {waited:.0f} min"
            log(
                f"::error::rig lease hold: {why} - held by {describe(held or {})}"
                f" (waited {waited:.0f} min) - not touching resolume-snv"
            )
            return EXIT_STILL_HELD, None
        pause = min(poll_seconds, remaining)
        log(
            f"rig lease hold: held by {describe(held or {})} - waiting; next try in"
            f" {pause:.0f} s, giving up in {remaining / 60:.1f} min"
        )
        sleep(pause)


def heartbeat(
    post: Post,
    lease_id: str,
    still_held: Callable[[], bool],
    interval: float,
    max_seconds: float,
    clock: Callable[[], float],
    sleep: Callable[[float], None],
    log: Log,
) -> int:
    """Beat while `still_held()` (the state file exists), at most
    `max_seconds`; the exit code."""
    end = clock() + max_seconds
    while still_held() and clock() < end:
        answer = post(HEARTBEAT, {"lease_id": lease_id})
        if answer is None or answer[1][0] == 503:
            log("::warning::rig lease hold: a heartbeat got no answer - trying again")
        elif answer[1][0] != 200:
            if not still_held():
                return EXIT_OK  # released between the check and the beat
            status, payload = answer[1]
            if status == 409 and payload.get("error") == "over_hold":
                log(
                    "::error::rig lease hold: the lease is lost - the declared"
                    " hold ran out (409 over_hold): this job is past its"
                    " max_hold_s and another run may take resolume-snv now"
                )
                return EXIT_LOST
            log(
                f"::error::rig lease hold: the lease is lost ({status}"
                f" {one_line(payload.get('error', ''))}) - another run may take"
                " resolume-snv now"
            )
            return EXIT_LOST
        sleep(interval)
    return EXIT_OK


def release(post: Post, lease_id: str, log: Log) -> int:
    answer = post(RELEASE, {"lease_id": lease_id})
    if answer is None or answer[1][0] != 200:
        status = answer[1][0] if answer else "no answer"
        log(
            f"::warning::rig lease hold: the release failed ({status}) - the lease"
            " goes stale 180 s after its last heartbeat"
        )
        return EXIT_OK
    if answer[1][1].get("released") is True:
        log("rig lease hold: released")
    else:
        log(
            "::warning::rig lease hold: nothing to release - the lease was no longer"
            " ours (lost or reclaimed during the job)"
        )
    return EXIT_OK


LOST_MARK = "::error::rig lease hold: the lease is lost"


def lost_mid_job(heartbeat_log: Path | None, log: Log) -> int:
    """EXIT_LOST when the detached heartbeat logged a lost lease (its own exit
    code is read by nobody), else EXIT_OK."""
    if heartbeat_log is None:
        return EXIT_OK
    try:
        text = heartbeat_log.read_text(encoding="utf-8", errors="replace")
    except FileNotFoundError:
        return EXIT_OK
    if LOST_MARK not in text:
        return EXIT_OK
    log(
        "::error::rig lease hold: this job lost its lease before its end (past"
        " its declared hold, or reclaimed) - part of its box work ran unheld;"
        " the heartbeat log above names why"
    )
    return EXIT_LOST


def read_state(path: Path) -> dict[str, str] | None:
    try:
        state = json.loads(path.read_text(encoding="utf-8"))
    except FileNotFoundError:
        return None
    if (
        not isinstance(state, dict)
        or not isinstance(state.get("lease_id"), str)
        or not LEASE_ID.fullmatch(state["lease_id"])
        or not isinstance(state.get("url"), str)
        or not is_http_url(state["url"])
    ):
        raise ValueError(f"{path} is not a rig lease state file")
    return state


def main(argv: Sequence[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__.split("\n", 1)[0])
    sub = parser.add_subparsers(dest="command", required=True)
    acq = sub.add_parser("acquire")
    acq.add_argument("--url", action="append", required=True, help="a lease base URL")
    acq.add_argument("--repo", required=True)
    acq.add_argument("--run-id", required=True)
    acq.add_argument("--run-url", required=True)
    acq.add_argument("--job", required=True)
    acq.add_argument("--resources", required=True)
    acq.add_argument("--max-hold-s", type=int, required=True)
    acq.add_argument("--reason", required=True)
    acq.add_argument("--poll-seconds", type=float, default=DEFAULT_POLL_SECONDS)
    acq.add_argument("--max-wait-seconds", type=float, default=DEFAULT_MAX_WAIT_SECONDS)
    for p in (acq, sub.add_parser("heartbeat"), sub.add_parser("release")):
        p.add_argument("--state-file", required=True, type=Path)
    hb = sub.choices["heartbeat"]
    hb.add_argument("--interval", type=float, default=DEFAULT_INTERVAL_SECONDS)
    hb.add_argument("--max-seconds", type=float, default=float(MAX_HOLD_S))
    # The acquire step starts the heartbeat detached, with no redirection (a
    # redirected child inherits the step's output pipe and the runner waits for
    # it), so the heartbeat writes its own log; the release step prints it.
    hb.add_argument("--log-file", type=Path)
    # the release step hands it the heartbeat's log: a lease lost mid-job
    # fails the job there, after the release
    sub.choices["release"].add_argument("--heartbeat-log", type=Path)
    args = parser.parse_args(argv)

    log_file = getattr(args, "log_file", None)

    def log(message: str) -> None:
        if log_file is None:
            print(message, flush=True)
            return
        stamp = time.strftime("%H:%M:%SZ", time.gmtime())
        with log_file.open("a", encoding="utf-8", errors="backslashreplace") as f:
            f.write(f"{stamp} {message}\n")

    token = os.environ.get(TOKEN_ENV, "").strip()

    if args.command == "acquire":
        if not MIN_HOLD_S <= args.max_hold_s <= MAX_HOLD_S:
            parser.error(f"--max-hold-s must be {MIN_HOLD_S}..{MAX_HOLD_S}")
        reason = args.reason.strip()
        if not reason or len(reason) > MAX_REASON_CHARS or one_line(reason) != reason:
            parser.error(
                f"--reason must be one line of 1..{MAX_REASON_CHARS} characters"
            )
        if args.poll_seconds <= 0 or args.max_wait_seconds < 0:
            parser.error("--poll-seconds must be > 0 and --max-wait-seconds >= 0")
        for url in args.url:
            if not is_http_url(url):
                parser.error(f"--url {url!r} is not an http(s) URL with a host")
        args.state_file.unlink(missing_ok=True)
        if not token:
            log(
                f"::warning::rig lease hold: no {TOKEN_ENV} - this job runs without"
                " holding the lease (the gate's wait still ran)"
            )
            return EXIT_OK
        body = {
            "repo": args.repo,
            "run_id": args.run_id,
            "run_url": args.run_url,
            "job": args.job,
            "max_hold_s": args.max_hold_s,
            "reason": reason,
            "resources": args.resources,
        }
        code, state = acquire(
            make_post(args.url, token, log),
            body,
            args.poll_seconds,
            args.max_wait_seconds,
            time.monotonic,
            time.sleep,
            log,
        )
        if state is not None:
            args.state_file.write_text(json.dumps(state), encoding="utf-8")
        return code

    try:
        state = read_state(args.state_file)
    except ValueError as e:
        # never fail the always() release on it: the lease, if any, goes stale
        log(f"::warning::rig lease hold: {one_line(e)} - treated as no lease")
        if args.command == "release":
            args.state_file.unlink(missing_ok=True)
            return lost_mid_job(args.heartbeat_log, log)
        return EXIT_OK
    if state is None:
        if args.command == "release":
            log("rig lease hold: this job holds no lease - nothing to release")
            return lost_mid_job(args.heartbeat_log, log)
        return EXIT_OK
    post = make_post([state["url"]], token, log)
    if args.command == "heartbeat":
        if args.interval <= 0 or args.max_seconds <= 0:
            parser.error("--interval and --max-seconds must be > 0")
        lease_id = state["lease_id"]

        def still_ours() -> bool:
            # the file exists AND still names this beater's lease: a beater
            # that outlived its job must never beat (or report lost) the next
            # job's lease written to the same path (review round 2)
            try:
                now = read_state(args.state_file)
            except ValueError:
                return False
            return now is not None and now["lease_id"] == lease_id

        return heartbeat(
            post,
            lease_id,
            still_ours,
            args.interval,
            args.max_seconds,
            time.monotonic,
            time.sleep,
            log,
        )
    # the file goes first: the heartbeat checks it before every beat, so no
    # beat lands after the release (it would read as a lost lease)
    args.state_file.unlink(missing_ok=True)
    release(post, state["lease_id"], log)  # never fails: always EXIT_OK
    return lost_mid_job(args.heartbeat_log, log)


if __name__ == "__main__":
    if hasattr(sys.stdout, "reconfigure"):
        sys.stdout.reconfigure(errors="backslashreplace")
    sys.exit(main())
