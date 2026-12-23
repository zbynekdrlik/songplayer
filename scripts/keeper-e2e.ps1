# Issue 414: the real installer, app and keeper on the hosted Windows runner
# (ci.yml "Build Tauri (Windows)"; never on a production PC: it installs the
# app, registers its task and kills it).
#
# The app is started by a scheduled task, as on the PCs. Then:
#   1. killed, it is back with a new process and tells the crash;
#   2. killed again, with a helper process of it still alive: it waits for that
#      one's end and is back;
#   3. killed after a planned end was announced (what tray Exit does first): it
#      stays down;
#   4. stopped as the deploys stop it: it stays down;
#   5. running while the installer runs: it is ended and stays down.
#
# Usage: powershell -File scripts\keeper-e2e.ps1 -Installer <setup.exe>

param([Parameter(Mandatory = $true)][string]$Installer)

$ErrorActionPreference = "Stop"

$dir = "C:\Program Files\MediaPlayer"
$exe = "$dir\MediaPlayer.exe"
$data = "C:\ProgramData\SongPlayer"
$api = "http://127.0.0.1:8920/api/v1"
$task = "MediaPlayer"
# Longer than the first two waits before a restart (2 s, 5 s) and the start.
$quietSec = 20

function Get-App { @(Get-Process -Name "MediaPlayer" -ErrorAction SilentlyContinue) }

function Assert-That([bool]$Holds, [string]$What) {
    if (-not $Holds) { throw "FAIL: $What" }
    Write-Host "ok: $What"
}

# The one running app other than $Not, once its API answers.
function Wait-App([int]$Not = 0, [int]$Sec = 90) {
    $clock = [System.Diagnostics.Stopwatch]::StartNew()
    while ($clock.Elapsed.TotalSeconds -lt $Sec) {
        $app = @(Get-App | Where-Object { $_.Id -ne $Not })
        if ($app.Count -gt 1) { throw "FAIL: $($app.Count) apps run" }
        if ($app.Count -eq 1) {
            try {
                $status = Invoke-RestMethod -Uri "$api/status" -TimeoutSec 5
                Write-Host "MediaPlayer $($status.version) answers, process $($app[0].Id), after $([int]$clock.Elapsed.TotalSeconds) s"
                return $app[0]
            } catch {
                Write-Verbose "not yet: $($_.Exception.Message)"
            }
        }
        Start-Sleep -Milliseconds 250
    }
    throw "FAIL: MediaPlayer does not answer after $Sec s"
}

function Start-App {
    schtasks.exe /run /tn $task | Out-Null
    if ($LASTEXITCODE -ne 0) { throw "schtasks /run exited $LASTEXITCODE" }
    Wait-App
}

function Assert-StaysDown([string]$After) {
    $clock = [System.Diagnostics.Stopwatch]::StartNew()
    while ($clock.Elapsed.TotalSeconds -lt $quietSec) {
        if ((Get-App).Count -ne 0) { throw "FAIL: MediaPlayer came back after $After" }
        Start-Sleep -Milliseconds 250
    }
    Assert-That (@(Get-Process -Name "sp-keeper" -ErrorAction SilentlyContinue).Count -eq 0) "nothing came back for $quietSec s after $After, and no keeper is left"
}

function Install-App {
    $setup = Start-Process -FilePath $Installer -ArgumentList "/S" -Wait -PassThru
    Assert-That ($setup.ExitCode -eq 0) "the installer exited $($setup.ExitCode)"
}

$standIn = $null
try {
    Assert-That (-not (Test-Path $exe)) "a runner without the app"
    Install-App
    $me = [Security.Principal.WindowsIdentity]::GetCurrent().Name
    $action = New-ScheduledTaskAction -Execute $exe -WorkingDirectory $dir
    $principal = New-ScheduledTaskPrincipal -UserId $me -LogonType Interactive -RunLevel Highest
    $settings = New-ScheduledTaskSettingsSet -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries -StartWhenAvailable -ExecutionTimeLimit 0 -Priority 4
    Register-ScheduledTask -TaskName $task -Action $action -Principal $principal -Settings $settings -Force | Out-Null

    Write-Host "=== 1. killed ==="
    $app = Start-App
    $said = Invoke-RestMethod -Uri "$api/crash-restarts"
    Assert-That ($said.kept -eq $true) "a keeper watches the app"
    Assert-That (@($said.ends).Count -eq 0) "no crash is told"
    $down = [System.Diagnostics.Stopwatch]::StartNew()
    Stop-Process -Id $app.Id -Force
    $app = Wait-App -Not $app.Id
    Assert-That ($down.Elapsed.TotalSeconds -lt 30) "it answers again $([int]$down.Elapsed.TotalSeconds) s after the kill"
    $said = Invoke-RestMethod -Uri "$api/crash-restarts"
    $ends = @($said.ends)
    Assert-That ($said.kept -eq $true) "the keeper watches the new one"
    Assert-That ($ends.Count -eq 1 -and $ends[0].exit_code -eq 4294967295 -and $ends[0].streak -eq 1 -and $ends[0].restart_in_s -eq 2) "one crash with its code: $(ConvertTo-Json -InputObject $ends -Compress)"
    $faults = Invoke-WebRequest -Uri "$api/audio/faults?hours=1" -UseBasicParsing
    Assert-That ($faults.Content -match '"path":"app"' -and $faults.Content -match '"crash"') "the fault ledger holds it"

    Write-Host "=== 2. killed again, a helper still alive ==="
    # A program that runs on, under a helper's name.
    $fake = Join-Path $env:TEMP "uxplay.exe"
    Copy-Item "$env:SystemRoot\System32\PING.EXE" $fake -Force
    $standIn = Start-Process -FilePath $fake -ArgumentList "-n 600 127.0.0.1" -WindowStyle Hidden -PassThru
    Start-Sleep -Seconds 1
    Assert-That (-not $standIn.HasExited) "the helper's stand-in runs"
    $old = $app.Id
    Stop-Process -Id $old -Force
    $clock = [System.Diagnostics.Stopwatch]::StartNew()
    while (@(Get-App | Where-Object { $_.Id -ne $old }).Count -eq 0) {
        if ($clock.Elapsed.TotalSeconds -gt 60) { throw "FAIL: it did not come back" }
        Start-Sleep -Milliseconds 100
    }
    Assert-That ($standIn.HasExited) "it started after the helper's end, $([int]$clock.Elapsed.TotalSeconds) s after the kill"
    $app = Wait-App -Not $old
    $ends = @((Invoke-RestMethod -Uri "$api/crash-restarts").ends)
    Assert-That ($ends.Count -eq 2 -and $ends[1].streak -eq 2 -and $ends[1].restart_in_s -eq 5) "the second crash in a row waits longer"

    Write-Host "=== 3. a planned end ==="
    $announce = [System.Threading.EventWaitHandle]::OpenExisting("Local\media.newlevel.songplayer.planned-end.$($app.Id)")
    [void]$announce.Set()
    $announce.Dispose()
    Stop-Process -Id $app.Id -Force
    Assert-StaysDown "a planned end"

    Write-Host "=== 4. a deploy's stop ==="
    $app = Start-App
    # As the deploys: the keeper, the app, then the wait for all of ours.
    Stop-Process -Name "sp-keeper" -Force
    Stop-Process -Id $app.Id -Force
    & "$PSScriptRoot\app-gone.ps1"
    Assert-That ($LASTEXITCODE -eq 0) "app-gone.ps1 finds nothing left"
    Assert-StaysDown "a deploy's stop"

    Write-Host "=== 5. the installer over the running app ==="
    $app = Start-App
    Install-App
    Assert-That $app.HasExited "the installer ended the app"
    Assert-StaysDown "the installer"
    $record = @(Get-Content "$data\crash-restarts.json" -Raw | ConvertFrom-Json)
    Assert-That (@($record | ForEach-Object { $_ }).Count -eq 2) "only the two crashes are recorded"
} finally {
    # The keeper first, and nothing of it stays for the job's next steps.
    foreach ($name in @("sp-keeper", "MediaPlayer")) {
        Stop-Process -Name $name -Force -ErrorAction SilentlyContinue
    }
    if ($standIn -and -not $standIn.HasExited) { $standIn.Kill() }
    if (Test-Path "$data\sp-keeper.log") {
        Write-Host "=== sp-keeper.log ==="
        Get-Content "$data\sp-keeper.log"
    }
    $log = Get-ChildItem "$data\songplayer*.log" -ErrorAction SilentlyContinue | Sort-Object LastWriteTime | Select-Object -Last 1
    if ($log) {
        Write-Host "=== $($log.Name), its warnings and errors ==="
        Get-Content $log.FullName | Select-String -Pattern " (WARN|ERROR) " | Select-Object -Last 60 | ForEach-Object { $_.Line }
    }
}
Write-Host "all five hold"
