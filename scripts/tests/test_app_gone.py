"""#414: a deploy ends the keeper before the app, and waits until the app and
every helper process of ours are gone (scripts/app-gone.ps1).

`sp-keeper.exe` starts the app again after an unplanned end. Killed after the
app, it could start the old app in the middle of an install. A helper stuck in
a driver keeps its exe locked: the installer would leave the old one in place.
"""

import re
from pathlib import Path

import test_spout_quiesce_workflows as stops

_REPO = Path(__file__).resolve().parents[2]
_WORKFLOWS = _REPO / ".github" / "workflows"
_SCRIPT = (_REPO / "scripts" / "app-gone.ps1").read_text(encoding="utf-8")
_KEEPER = 'taskkill /F /IM "sp-keeper.exe" 2>&1 | Out-Null'
_INSTALL = "Start-Process -FilePath $installer.FullName"
# How a step of each workflow calls the script: deploy-pp runs the copy of the
# workflow's own commit, so a dispatched older build is stopped by it too.
_CALLS = {
    "ci.yml": r'& "$env:GITHUB_WORKSPACE\scripts\app-gone.ps1"',
    "deploy-pp.yml": r'& "$env:GITHUB_WORKSPACE\wf\scripts\app-gone.ps1"',
}


def _steps(name: str) -> list[list[str]]:
    text = (_WORKFLOWS / name).read_text(encoding="utf-8")
    return [[line for _, line in step] for step in stops._killing_steps(text)]


def _faults(code: list[str], call: str) -> list[str]:
    """What is wrong with a step that stops the app."""
    bad = []
    keeper = stopped = False
    for line in code:
        if line == _KEEPER:
            keeper = True
        elif stops._is_stop(line):
            stopped = True
            if not keeper:
                bad.append(f"the keeper lives at: {line}")
        elif line == call:
            stopped = False
        elif stops._is_start(line) or _INSTALL in line:
            if stopped:
                bad.append(f"not waited for before: {line}")
            keeper = False
    if stopped:
        bad.append("not waited for at the end")
    return bad


def test_the_rule_reads_a_step_as_the_deploys_run_it():
    call = _CALLS["ci.yml"]
    kill = 'taskkill /F /IM "MediaPlayer.exe" 2>&1 | Out-Null'
    start = "schtasks.exe /run /tn MediaPlayer"
    assert _faults([_KEEPER, kill, call, start], call) == []
    assert len(_faults([kill, _KEEPER, call, start], call)) == 1
    assert len(_faults([_KEEPER, kill, start, call], call)) == 1
    assert len(_faults([_KEEPER, kill], call)) == 1
    again = [_KEEPER, kill, call, start, kill, call]
    assert len(_faults(again, call)) == 1, "the started app has a new keeper"


def test_every_step_that_stops_the_app_ends_the_keeper_first_and_waits_for_all():
    for name, call in _CALLS.items():
        for code in _steps(name):
            assert _faults(code, call) == [], name
            waits = [i for i, line in enumerate(code) if line == call]
            for i in waits[:1]:
                assert "$LASTEXITCODE" in code[i + 1], "what still runs is not ignored"


def test_nothing_is_installed_over_a_running_process():
    snv = next(c for c in _steps("ci.yml") if any(_INSTALL in line for line in c))
    at = snv.index(_CALLS["ci.yml"])
    assert snv[at + 1] == "if ($LASTEXITCODE -ne 0) {"
    # Not "0": the launch step starts the app the box had, and fails.
    assert "install_exit=not installed" in snv[at + 2]
    assert snv[at + 3] == "exit 0"
    (pp,) = _steps("deploy-pp.yml")
    at = pp.index(_CALLS["deploy-pp.yml"])
    assert pp[at + 1] == "if ($LASTEXITCODE -ne 0) {"
    assert pp[at + 3] == "exit 1"


def test_deploy_pp_checks_the_script_out():
    text = (_WORKFLOWS / "deploy-pp.yml").read_text(encoding="utf-8")
    checkout = text.split("Check out the workflow's own box scripts", 1)[1]
    assert "scripts/app-gone.ps1" in checkout.split("- name:", 1)[0]


def test_the_script_waits_for_every_helper_the_keeper_waits_for():
    keeper = (_REPO / "crates/sp-keeper/src/lib.rs").read_text(encoding="utf-8")
    helpers = re.search(
        r"HELPERS: \[&str; \d+\] = \[(.*?)\];", keeper, re.DOTALL
    ).group(1)
    names = re.findall(r'"([\w-]+)\.exe"', helpers)
    assert "sp-audio-host" in names and "sp-web-host" in names
    waited = re.search(r"\$helpers = @\((.*?)\)", _SCRIPT).group(1)
    assert re.findall(r'"([\w-]+)"', waited) == names
    assert '$keeper = "sp-keeper"' in _SCRIPT
    assert '$apps = @("MediaPlayer", "SongPlayer")' in _SCRIPT
    assert "$names = @($keeper) + $helpers + $apps" in _SCRIPT


def test_the_script_waits_for_the_tools_by_their_folder_never_by_a_bare_name():
    """#418: a download that outlived the app held its Dante ports. ffmpeg or
    python of another program is not ours to end."""
    assert '$tools = "C:\\ProgramData\\SongPlayer\\cache\\tools\\"' in _SCRIPT
    code = [ln for ln in _SCRIPT.splitlines() if not ln.lstrip().startswith("#")]
    assert any("$_.Path.StartsWith($tools" in line for line in code)
    for tool in ["yt-dlp", "ffmpeg", "deno", "python"]:
        assert not any(tool in line for line in code), tool


def test_windows_powershell_reads_the_script():
    assert all(ord(ch) < 128 for ch in _SCRIPT), "Windows PowerShell 5.1 reads cp1252"


def test_the_installer_ends_the_keeper_before_its_own_check_for_the_app():
    hooks = (_REPO / "src-tauri/keeper.nsh").read_text(encoding="utf-8")
    for hook in ["NSIS_HOOK_PREINSTALL", "NSIS_HOOK_PREUNINSTALL"]:
        body = hooks.split(f"!macro {hook}", 1)[1].split("!macroend", 1)[0]
        assert "/F /IM sp-keeper.exe" in body, hook
