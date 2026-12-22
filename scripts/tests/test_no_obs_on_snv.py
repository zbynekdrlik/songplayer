"""#415: resolume-snv has no OBS any more (the owner, 22.12.2026).

Nothing CI runs on that PC may start OBS, wait for it or talk to it, and the
post-deploy A/V gate gets its own recorder of SP-program from the same run.
PP's workflow (`deploy-pp.yml`) still has a cg OBS and is not covered here.
"""

import re
from pathlib import Path

_REPO = Path(__file__).resolve().parents[2]
_CI = (_REPO / ".github" / "workflows" / "ci.yml").read_text(encoding="utf-8")
_E2E = _REPO / "e2e"

# Every way ci.yml or a post-deploy suite reached OBS until #415.
_REACHES_OBS = re.compile(
    r"obs64|StartOBS|obs-studio|obs_connected|health-obs|obs_websocket_url"
    r"|OBS_WS_URL|\b4455\b",
    re.IGNORECASE,
)


def _job(name: str) -> str:
    """The text of one job of ci.yml."""
    found = re.search(
        rf"^  {name}:\n(.*?)(?=^  [a-z][a-z0-9-]*:\n|\Z)", _CI, re.M | re.S
    )
    assert found, f"ci.yml has a job {name}"
    return found.group(1)


def test_ci_never_starts_or_needs_obs():
    lines = [line.strip() for line in _CI.splitlines() if _REACHES_OBS.search(line)]
    assert lines == []


def test_only_pps_suite_drives_an_obs():
    users = sorted(
        spec.name
        for spec in _E2E.glob("post-deploy*.spec.ts")
        if re.search(
            r"\./obs-driver|obs-websocket-js|env\.OBS_WS_URL",
            spec.read_text(encoding="utf-8"),
        )
    )
    assert users == ["post-deploy-pp.spec.ts"]


def test_the_recorder_is_built_uploaded_and_handed_to_the_gate():
    build = _job("build-windows")
    assert "cargo build --release --locked -p sp-recorder\n" in build
    upload = build.split("name: sp-program-recorder\n")[1]
    assert upload.startswith(
        "          path: target/release/sp_program_recorder.exe\n"
        "          if-no-files-found: error\n"
    )
    e2e = _job("e2e-resolume")
    assert (
        "uses: actions/download-artifact@v4\n"
        "        with:\n"
        "          name: sp-program-recorder\n"
        "          path: sp-recorder\n"
    ) in e2e
    assert (
        r"SP_PROGRAM_RECORDER: ${{ github.workspace }}\sp-recorder\sp_program_recorder.exe"
        in e2e
    )
    gate = (_E2E / "post-deploy-av-sync.spec.ts").read_text(encoding="utf-8")
    assert "process.env.SP_PROGRAM_RECORDER" in gate


def test_one_restart_per_push():
    """#196: the deploy's own fresh start is kept, whatever else runs there."""
    restart = _job("e2e-resolume").split("- name: Restart SongPlayer")[1]
    assert (
        "if (($status.version -eq $DeployedVersion) -and ($uptime -lt 600)) {"
        in restart
    )
