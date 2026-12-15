"""#361: the app's exe, installer and Windows task are `MediaPlayer`.

The owner renamed the product (SongPlayer -> MediaPlayer, 9.12.2026). Only
what the operator sees is renamed (comment 7642890380 on #361): the exe, the
installer and its install dir, the task. Machine identifiers a consumer
subscribes to stay: the data dir `C:\\ProgramData\\SongPlayer`, the Tauri
identifier, `sp-audio-host.exe`, the SP-* senders, the Dante device name.

Tauri's NSIS installer keys its install dir and its uninstall entry by the
product name, so the MediaPlayer installer installs BESIDE an old SongPlayer
install. Both deploys therefore stop BOTH names by their exact names (never
a wildcard), and `scripts/product-cutover.ps1` carries a box across (task,
crash-dump key, old install). These tests pin that wiring; the cut-over's
plan is Pester-tested (`scripts/tests/product-cutover.Tests.ps1`).
"""

import json
import re
from pathlib import Path

import check_workflow_ps_ascii as ps_ascii

_REPO = Path(__file__).resolve().parents[2]
_WORKFLOWS = _REPO / ".github" / "workflows"
_CUTOVER = _REPO / "scripts" / "product-cutover.ps1"
_CHILD = "powershell.exe -NoProfile -NonInteractive -ExecutionPolicy Bypass -File "


def _text(rel: str) -> str:
    return (_REPO / rel).read_text(encoding="utf-8")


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


def _code(step: str) -> str:
    """A step's lines without its comments."""
    return "\n".join(
        line for line in step.split("\n") if not line.strip().startswith("#")
    )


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


def _ci() -> str:
    return (_WORKFLOWS / "ci.yml").read_text(encoding="utf-8")


def _pp() -> str:
    return (_WORKFLOWS / "deploy-pp.yml").read_text(encoding="utf-8")


def _job(text: str, name: str, nxt: str) -> str:
    return text.split(f"\n  {name}:", 1)[1].split(f"\n  {nxt}:", 1)[0]


def test_the_exe_installer_and_install_dir_are_mediaplayer():
    conf = json.loads(_text("src-tauri/tauri.conf.json"))
    # The installer, the install dir, the Apps entry and the shortcuts are
    # named after productName.
    assert conf["productName"] == "MediaPlayer"
    # The identifier is no operator's name: WebView2's data dir and the
    # single-instance key are under it, a change would lose both.
    assert conf["identifier"] == "media.newlevel.songplayer"
    cargo = _text("src-tauri/Cargo.toml")
    assert 'default-run = "MediaPlayer"' in cargo
    bins = re.findall(r'\[\[bin\]\]\nname = "([^"]+)"', cargo)
    assert bins == ["MediaPlayer", "sp-audio-host"], bins


def test_ci_checks_and_keeps_the_mediaplayer_build():
    ci = _ci()
    manifest = _step(ci, "Check MediaPlayer.exe and sp-audio-host.exe")
    assert "foreach ($name in @('MediaPlayer.exe', 'sp-audio-host.exe'))" in manifest
    pdb = _step(ci, "Upload MediaPlayer PDB")
    assert "path: src-tauri/target/release/MediaPlayer.pdb" in pdb


def test_no_workflow_names_the_app_by_a_wildcard():
    # A wildcard over task or process names (the old `-like "*ongPlayer*"`)
    # can end another program's task; each name is written out.
    for path in sorted(_WORKFLOWS.glob("*.yml")):
        text = path.read_text(encoding="utf-8")
        assert not re.search(r"\*\w*Player\*?|\w*Player\*", text), path.name
        assert "ongPlayer*" not in text, path.name


def test_every_deploy_stop_stops_both_names_by_their_exact_names():
    deploy = _code(
        _step(_job(_ci(), "deploy-resolume", "e2e-resolume"), "Deploy SongPlayer")
    )
    stop = _code(_step(_pp(), "Stop SongPlayer"))
    for step in (deploy, stop):
        assert 'taskkill /F /IM "MediaPlayer.exe" 2>&1 | Out-Null' in step
        assert 'taskkill /F /IM "SongPlayer.exe" 2>&1 | Out-Null' in step
        # The wait covers both processes.
        assert 'Get-Process -Name "MediaPlayer", "SongPlayer"' in step
    for name in ("MediaPlayer", "SongPlayer"):
        assert (
            f'Stop-ScheduledTask -TaskName "{name}" -ErrorAction SilentlyContinue'
            in stop
        )
    # PP waits for both task instances too.
    assert 'Get-ScheduledTask -TaskName "MediaPlayer"' in stop
    assert 'Get-ScheduledTask -TaskName "SongPlayer"' in stop


def test_snv_installs_mediaplayer_and_registers_its_task_with_the_old_settings():
    deploy = _job(_ci(), "deploy-resolume", "e2e-resolume")
    install = _code(_step(deploy, "Deploy SongPlayer"))
    assert '$InstallDir = "C:\\Program Files\\MediaPlayer"' in install
    assert "Program Files\\SongPlayer" not in install
    launch = _code(_step(deploy, "Configure auto-start and launch"))
    assert '$ExePath = "C:\\Program Files\\MediaPlayer\\MediaPlayer.exe"' in launch
    assert '$TaskName = "MediaPlayer"' in launch
    # Both old tasks by their exact names, then MediaPlayer anew, with every
    # setting the SongPlayer task had (#147 r11: Highest; priority 4).
    assert 'foreach ($old in @("MediaPlayer", "SongPlayer"))' in launch
    assert "Get-ScheduledTask -TaskName $old -ErrorAction SilentlyContinue" in launch
    assert 'New-ScheduledTaskTrigger -AtLogon -User "Resolume"' in launch
    assert (
        'New-ScheduledTaskPrincipal -UserId "Resolume" -LogonType Interactive -RunLevel Highest'
        in launch
    )
    assert (
        "New-ScheduledTaskSettingsSet -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries "
        "-StartWhenAvailable -ExecutionTimeLimit 0 -Priority 4"
    ) in launch
    # The cut-over runs as a child process before the start, and its
    # failure fails the step only AFTER the start (never a dark box).
    cutover = launch.index(
        _CHILD
        + '"$env:GITHUB_WORKSPACE\\scripts\\product-cutover.ps1" -Product MediaPlayer'
    )
    register = launch.index("Register-ScheduledTask -TaskName $TaskName")
    start = launch.index("schtasks.exe /run /tn $TaskName")
    failed = launch.index("if ($cutoverExit -ne 0) { throw")
    assert register < cutover < start < failed
    assert "$cutoverExit = $LASTEXITCODE" in launch


def test_snv_checks_the_mediaplayer_process_and_restarts_its_task():
    deploy = _job(_ci(), "deploy-resolume", "e2e-resolume")
    health = _code(_step(deploy, "Health checks"))
    assert 'Get-Process -Name "MediaPlayer"' in health
    assert "SongPlayer" not in health.split("CHECK 2")[0].split("CHECK 1")[1]
    # The deploy job cut the box over: the E2E restart knows one name.
    restart = _code(_step(_ci(), "Restart SongPlayer"))
    assert "Stop-ScheduledTask -TaskName MediaPlayer" in restart
    assert "schtasks.exe /run /tn MediaPlayer" in restart
    assert "Start-ScheduledTask -TaskName MediaPlayer" in restart
    assert restart.count('taskkill /F /IM "MediaPlayer.exe"') == 2
    assert "SongPlayer.exe" not in restart
    assert "-TaskName SongPlayer" not in restart


def test_pp_takes_its_box_scripts_from_the_workflows_commit():
    # A dispatched rollback to a pre-rename build checks out a tree whose
    # quiesce knows only SongPlayer.exe and that has no cut-over.
    job = _job(_pp(), "deploy-pp", "e2e-pp")
    step = _step(job, "Check out the workflow's own box scripts")
    assert "uses: actions/checkout@v4" in step
    assert "ref: ${{ github.sha }}" in step
    assert "path: wf" in step
    assert "scripts/product-cutover.ps1" in step
    assert "scripts/spout-quiesce.ps1" in step
    names = _step_names(job)
    assert _index(names, "Check out the workflow's own box scripts") < _index(
        names, "Stop SongPlayer"
    )
    stop = _code(_step(job, "Stop SongPlayer"))
    assert '& "$env:GITHUB_WORKSPACE\\wf\\scripts\\spout-quiesce.ps1"' in stop


def test_pp_moves_to_the_installed_product_between_the_install_and_the_start():
    job = _job(_pp(), "deploy-pp", "e2e-pp")
    names = _step_names(job)
    install = _index(names, "Install SongPlayer")
    cutover = _index(names, "Move PP to the installed product")
    profile = _index(names, "Apply the production PC profile")
    start = _index(names, "Start SongPlayer")
    assert install < cutover < profile < start
    step = _step(job, "Move PP to the installed product")
    assert "timeout-minutes: 5" in step
    assert "if:" not in step, "it never runs after a failed install"
    code = _code(step)
    assert (
        _CHILD
        + '"$env:GITHUB_WORKSPACE\\wf\\scripts\\product-cutover.ps1" -Product $product -CopyTask'
        in code
    )
    assert "$code = $LASTEXITCODE" in code and "exit 1" in code
    # The product is the installer's (a rollback runs it the other way).
    for name in ("Check the build", "Install SongPlayer", "Move PP to"):
        body = _code(_step(job, name))
        assert "-split '_')[0]" in body, name
        assert '@("MediaPlayer", "SongPlayer") -cnotcontains $product' in body, name
    assert '$distTarget = "C:\\Program Files\\$product\\dist"' in _code(
        _step(job, "Install SongPlayer")
    )


def test_pp_checks_and_starts_the_task_of_either_name_mediaplayer_first():
    job = _job(_pp(), "deploy-pp", "e2e-pp")
    check = _code(_step(job, "Check the build"))
    assert (
        '@(Get-ScheduledTask -TaskName "MediaPlayer" -ErrorAction SilentlyContinue) + '
        '@(Get-ScheduledTask -TaskName "SongPlayer" -ErrorAction SilentlyContinue)'
    ) in check
    start = _code(_step(job, "Start SongPlayer"))
    first = start.index('$taskName = "MediaPlayer"')
    fallback = start.index('$taskName = "SongPlayer"')
    run = start.index("schtasks.exe /run /tn $taskName")
    assert first < fallback < run
    assert 'Get-Process -Name "MediaPlayer", "SongPlayer"' in start
    health = _code(_step(job, "Health checks"))
    assert "Get-Process -Name $product" in health


def test_the_quiesce_and_the_profile_know_both_names():
    quiesce = _text("scripts/spout-quiesce.ps1")
    assert 'Get-Process -Name "MediaPlayer", "SongPlayer"' in quiesce
    setup = _text("scripts/setup-prod-pc.ps1")
    first = setup.index("$taskName = 'MediaPlayer'")
    fallback = setup.index("$taskName = 'SongPlayer'")
    assert first < fallback
    assert "@('MediaPlayer.exe', 'SongPlayer.exe') -contains" in setup


def test_the_cutover_script_is_ascii_strict_and_tested():
    text = _CUTOVER.read_text(encoding="utf-8")
    assert all(ord(ch) < 128 for ch in text), "Windows PowerShell 5.1 reads cp1252"
    assert "$ErrorActionPreference = 'Stop'" in text
    assert "Set-StrictMode -Version Latest" in text
    assert "function Get-CutoverPlan" in text
    code = "\n".join(
        line for line in text.split("\n") if not line.strip().startswith("#")
    )
    # The data dir is never touched; the only recursive delete is the old
    # install's dir, after its own uninstaller, guarded by the two names.
    assert "ProgramData" not in code
    assert code.count("Remove-Item") == 1
    remove = code.split("function Remove-CutoverInstall", 1)[1].split("\nfunction ", 1)[
        0
    ]
    assert "Remove-Item -LiteralPath $dir -Recurse -Force" in remove
    assert "(Get-CutoverProducts) -cnotcontains $Name" in remove
    assert '-ArgumentList "/S _?=$dir" -Wait -PassThru' in remove
    # The task is a COPY of the other name's: every setting kept.
    register = code.split("function Register-CutoverTask", 1)[1].split(
        "\nfunction ", 1
    )[0]
    for kept in (
        "Principal = $source.Principal",
        "Settings = $source.Settings",
        "$register.Trigger = @($source.Triggers)",
        "TaskPath = $source.TaskPath",
    ):
        assert kept in register, kept
    ci = _ci()
    job = _job(ci, "setup-prod-pc", "build-wasm")
    assert "'scripts/tests/product-cutover.Tests.ps1'" in job
    assert "'scripts/product-cutover.ps1')) {" in job
    assert (_REPO / "scripts" / "tests" / "product-cutover.Tests.ps1").is_file()


def test_both_workflows_stay_ascii():
    assert ps_ascii.violations(_ci()) == []
    assert ps_ascii.violations(_pp()) == []
