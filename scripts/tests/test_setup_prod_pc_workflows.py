"""#255 lane 2: the PP deploy applies the production PC profile between
SongPlayer's stop and its start.

`scripts/setup-prod-pc.ps1` applies what SongPlayer's environment check
(lane 1) and the post-deploy gate read: Windows Update, MMCSS, the SoundGrid
adapter, power, Defender and the firewall. SongPlayer itself never changes a
system setting; the script does, while SongPlayer is stopped (an adapter
restart costs nothing then). So in deploy-pp.yml, each time SongPlayer is
started again after a stop, the script ran in between. And a failed or hung
profile step must never leave the box without SongPlayer: the start still
runs, the job still fails. SNV's jobs never call it (#448).

The stop / start vocabulary is the Spout quiesce guard's
(`test_spout_quiesce_workflows.py`): one reading of what a step does to
SongPlayer. A script call is the path with a backslash (how a step calls
it); a message naming `scripts/setup-prod-pc.ps1` is no call.
"""

import re
from pathlib import Path

import check_workflow_ps_ascii as ps_ascii
import test_spout_quiesce_workflows as songplayer

_REPO = Path(__file__).resolve().parents[2]
_WORKFLOWS = _REPO / ".github" / "workflows"
_SCRIPT = _REPO / "scripts" / "setup-prod-pc.ps1"
_PESTER = _REPO / "scripts" / "tests" / "setup-prod-pc.Tests.ps1"
# A run of the script: its path as a step calls it, or the start of the
# process the E2E restart step built from it.
_SETUP = re.compile(r"scripts\\setup-prod-pc\.ps1|::Start\(\$setupRun\)")
# `$Name = "literal"`: a step's plain string variable (`$TaskName`).
_ASSIGN = re.compile(r'^\$(\w+)\s*=\s*"([^"$]*)"\s*$')
_CHILD = (
    "powershell.exe -NoProfile -NonInteractive -ExecutionPolicy Bypass -File "
    '"$env:GITHUB_WORKSPACE\\scripts\\setup-prod-pc.ps1"'
)


def _workflow(name: str) -> str:
    return (_WORKFLOWS / name).read_text(encoding="utf-8")


def _resolved(code: list[tuple[int, str]]) -> list[tuple[int, str]]:
    """The step's code with its plain string variables put in (so
    `schtasks /run /tn $TaskName` reads as the start of SongPlayer)."""
    values: dict[str, str] = {}
    out = []
    for no, line in code:
        for name, value in values.items():
            line = re.sub(
                r"\$" + name + r"\b", lambda _, v=value: v, line, flags=re.IGNORECASE
            )
        assigned = _ASSIGN.match(line)
        if assigned:
            values[assigned.group(1).lower()] = assigned.group(2)
        out.append((no, line))
    return out


def _unprofiled_starts(text: str) -> list[tuple[int, str]]:
    """Every start of SongPlayer, after a stop, with no profile run since
    that stop. The walk goes through every PowerShell step of the workflow
    in order (a stop and its start are often in different steps of one
    job); SongPlayer runs when the walk begins. A stop of what is already
    stopped (the PP start step ends a dead task instance first) changes
    nothing."""
    running = True
    profiled = False
    bad = []
    for _, step in ps_ascii._steps(text.split("\n")):
        if not ps_ascii._is_ps_step(step):
            continue
        for no, line in _resolved(songplayer._code(step)):
            if _SETUP.search(line):
                if not running:
                    profiled = True
            elif songplayer._is_start(line):
                if not running and not profiled:
                    bad.append((no, line))
                running = True
            elif songplayer._is_stop(line) and running:
                running = False
                profiled = False
    return bad


def _step(text: str, name_prefix: str) -> str:
    """The text of the one step whose `- name:` starts with `name_prefix`."""
    lines = text.split("\n")
    starts = [
        i
        for i, line in enumerate(lines)
        if line.strip().startswith(f"- name: {name_prefix}")
    ]
    assert len(starts) == 1, f"one step named {name_prefix!r}, found {len(starts)}"
    start = starts[0]
    indent = len(lines[start]) - len(lines[start].lstrip(" "))
    end = start + 1
    while end < len(lines):
        stripped = lines[end].strip()
        if (
            stripped
            and not stripped.startswith("#")
            and len(lines[end]) - len(lines[end].lstrip(" ")) <= indent
        ):
            break
        end += 1
    return "\n".join(lines[start:end])


def _step_names(text: str) -> list[str]:
    return [
        line.strip()[len("- name: ") :]
        for line in text.split("\n")
        if line.strip().startswith("- name: ")
    ]


def _index(names: list[str], prefix: str) -> int:
    found = [i for i, name in enumerate(names) if name.startswith(prefix)]
    assert len(found) == 1, f"one step named {prefix!r}, found {len(found)}"
    return found[0]


def _ps_step(*lines: str) -> str:
    body = "\n".join(f"          {line}" for line in lines)
    return f"jobs:\n  j:\n    steps:\n      - name: s\n        shell: powershell\n        run: |\n{body}\n"


def test_the_walk_finds_a_start_with_no_profile_since_the_stop():
    gap = _ps_step(
        'taskkill /F /IM "SongPlayer.exe" 2>&1 | Out-Null',
        "schtasks.exe /run /tn SongPlayer",
    )
    assert [line for _, line in _unprofiled_starts(gap)] == [
        "schtasks.exe /run /tn SongPlayer"
    ]
    covered = _ps_step(
        'taskkill /F /IM "SongPlayer.exe" 2>&1 | Out-Null',
        _CHILD,
        '$TaskName = "SongPlayer"',
        "schtasks.exe /run /tn $TaskName",
    )
    assert _unprofiled_starts(covered) == []
    # A profile run BEFORE the stop covers nothing; a relaunched process
    # stopped again needs its own; a message naming the script is no call.
    early = _ps_step(
        _CHILD,
        'Stop-ScheduledTask -TaskName "SongPlayer"',
        'Write-Host "scripts/setup-prod-pc.ps1 ran"',
        "Start-ScheduledTask -TaskName SongPlayer",
    )
    assert len(_unprofiled_starts(early)) == 1
    again = _ps_step(
        'Stop-ScheduledTask -TaskName "SongPlayer"',
        _CHILD,
        "schtasks.exe /run /tn SongPlayer",
        'taskkill /F /IM "SongPlayer.exe" 2>&1 | Out-Null',
        "Start-ScheduledTask -TaskName SongPlayer",
    )
    assert [line for _, line in _unprofiled_starts(again)] == [
        "Start-ScheduledTask -TaskName SongPlayer"
    ]
    # Ending a task instance that is already stopped resets nothing.
    dead = _ps_step(
        'Stop-ScheduledTask -TaskName "SongPlayer"',
        _CHILD,
        'Stop-ScheduledTask -TaskName "SongPlayer"',
        'schtasks.exe /run /tn "SongPlayer"',
    )
    assert _unprofiled_starts(dead) == []


def test_no_snv_job_touches_the_windows_settings():
    # #448: songs-snv's Windows settings are dasio's: the profile would switch
    # MMCSS on there and set the network card its sound runs on.
    ci = _workflow("ci.yml")
    box = ci.split("\n  deploy-resolume:", 1)[1]
    assert not _SETUP.findall(box)


def test_every_start_after_a_stop_at_pp_runs_the_profile_first():
    text = _workflow("deploy-pp.yml")
    assert _unprofiled_starts(text) == []
    assert len(_SETUP.findall(text)) == 1


def test_the_old_workflow_would_fail_the_walk():
    # The walk is no tautology: without the profile step PP's start is a gap.
    text = _workflow("deploy-pp.yml")
    stripped = "\n".join(line for line in text.split("\n") if not _SETUP.search(line))
    assert len(_unprofiled_starts(stripped)) >= 1


def test_pp_starts_songplayer_after_a_failed_profile_step():
    text = _workflow("deploy-pp.yml")
    names = _step_names(text)
    install = _index(names, "Install SongPlayer")
    profile = _index(names, "Apply the production PC profile")
    start = _index(names, "Start SongPlayer")
    assert install < profile < start
    step = _step(text, "Apply the production PC profile")
    assert _CHILD in step
    assert "timeout-minutes: 5" in step
    assert "$LASTEXITCODE" in step and "exit 1" in step
    # #361 review: it runs once the install worked, even after a failed
    # cut-over step between them (the default success() skipped it).
    assert "if: ${{ !cancelled() && steps.install.outcome == 'success' }}" in step
    assert "if: always()" in _step(text, "Start SongPlayer")


def test_the_script_is_tested_by_pester_and_planned_on_windows():
    ci = _workflow("ci.yml")
    job = ci.split("\n  setup-prod-pc:", 1)[1].split("\n\n  ", 1)[0]
    assert "runs-on: ubuntu-latest" in job
    assert "scripts/tests/setup-prod-pc.Tests.ps1" in job
    assert "if ($result.PassedCount -lt 1) { throw 'Pester: no test ran' }" in job
    assert "$result.SkippedCount -gt 0 -or $result.NotRunCount -gt 0" in job
    assert "Invoke-ScriptAnalyzer -Path $path -Severity Error" in job
    assert "PSUseCompatibleSyntax" in job and "'5.1'" in job
    assert "continue-on-error" not in job
    gate = ci.split("\n  gate:", 1)[1].split("    steps:", 1)[0]
    assert "      - setup-prod-pc\n" in gate
    windows = ci.split("\n  build-windows:", 1)[1].split("\n  test-integrity:", 1)[0]
    plan = _step(windows, "Plan the production PC profile on the runner")
    assert "shell: powershell" in plan, "Windows PowerShell 5.1, the boxes' shell"
    assert "scripts\\setup-prod-pc.ps1 -Plan" in plan
    assert "Read-ProdPcAdapters" in plan and "Get-ProdPcUserAppData" in plan
    assert ps_ascii.violations(ci) == []
    assert ps_ascii.violations(_workflow("deploy-pp.yml")) == []


def test_the_script_and_its_tests_exist_and_the_script_is_ascii_and_strict():
    text = _SCRIPT.read_text(encoding="utf-8")
    assert all(ord(ch) < 128 for ch in text), "Windows PowerShell 5.1 reads cp1252"
    assert "$ErrorActionPreference = 'Stop'" in text
    assert "Set-StrictMode -Version Latest" in text
    assert (
        "irm https://raw.githubusercontent.com/zbynekdrlik/songplayer/main/scripts/setup-prod-pc.ps1 | iex"
        in text
    )
    assert "function Get-ProdPcPlan" in text
    pester = _PESTER.read_text(encoding="utf-8")
    assert "Get-ProdPcPlan" in pester
    for fixture in ("pp", "snv", "fresh"):
        assert (
            _REPO / "scripts" / "tests" / "fixtures" / "prod-pc" / f"{fixture}.json"
        ).is_file(), fixture
