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


# `from "./x"`, `import "./x"`, `import("./x")`, `require("./x")`.
_RELATIVE_IMPORT = re.compile(
    r"""(?:\bfrom|\bimport|\brequire)\s*\(?\s*["'](\.{1,2}/[^"']+)["']"""
)
_DRIVES_OBS = re.compile(r"obs-websocket-js|env\.OBS_WS_URL")


def _with_imports(spec: Path) -> set[Path]:
    """`spec` and every file of the repo it imports, directly or not."""
    found: set[Path] = set()
    todo = [spec.resolve()]
    while todo:
        file = todo.pop()
        if file in found:
            continue
        found.add(file)
        for name in _RELATIVE_IMPORT.findall(file.read_text(encoding="utf-8")):
            base = (file.parent / name).resolve()
            hits = [
                path
                for path in (base, Path(f"{base}.ts"), Path(f"{base}.mjs"))
                if path.is_file()
            ]
            assert hits, f"{file.name} imports {name}, which is not found"
            todo.append(hits[0])
    return found


def _drives_obs(spec: Path) -> bool:
    return any(
        file.name == "obs-driver.ts"
        or _DRIVES_OBS.search(file.read_text(encoding="utf-8"))
        for file in _with_imports(spec)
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
    specs = sorted(_E2E.glob("post-deploy*.spec.ts"))
    users = [spec.name for spec in specs if _drives_obs(spec)]
    assert users == ["post-deploy-pp.spec.ts"]


def test_an_obs_behind_another_file_is_found(tmp_path):
    (tmp_path / "obs-driver.ts").write_text("export const a = 1;\n")
    (tmp_path / "lib").mkdir()
    (tmp_path / "lib" / "mid.ts").write_text(
        'import {\n  a,\n} from "../obs-driver";\nimport "../spec";\n'
    )
    spec = tmp_path / "spec.ts"
    spec.write_text('const m = await import("./lib/mid");\n')
    assert _drives_obs(spec)
    spec.write_text("// obs-driver is PP's\nimport fs from 'fs';\n")
    assert not _drives_obs(spec)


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
