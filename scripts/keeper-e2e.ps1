# Issue 414: the real installer, app and keeper on the hosted Windows runner
# (ci.yml "Build Tauri (Windows)"; never on a production PC: it installs the
# app, registers its task and kills it).
#
# The app is started by a scheduled task, as on the PCs. Then:
#   1. killed, it is back with a new process and tells the crash; a program it
#      had started ends with it (#418), the keeper lives on;
#   2. killed again, with a helper process of it still alive: it waits for that
#      one's end and is back;
#   3. killed after a planned end was announced (what tray Exit does first): it
#      stays down;
#   4. stopped as the deploys stop it: it stays down, and app-gone.ps1 ends a
#      program that runs from our tools folder, but not one of another folder;
#   5. running while the installer runs: it is ended and stays down.
#
# Usage: powershell -File scripts\keeper-e2e.ps1 -Installer <setup.exe>

param([Parameter(Mandatory = $true)][string]$Installer)

$ErrorActionPreference = "Stop"

$dir = "C:\Program Files\MediaPlayer"
$exe = "$dir\MediaPlayer.exe"
$data = "C:\ProgramData\SongPlayer"
$tools = "$data\cache\tools"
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

# The program the app started from its tools folder: a stand-in for deno.exe,
# which it asks for its version at every start and which never answers.
function Wait-Tool([int]$Of) {
    $clock = [System.Diagnostics.Stopwatch]::StartNew()
    while ($clock.Elapsed.TotalSeconds -lt 60) {
        $found = @(Get-CimInstance Win32_Process -Filter "ParentProcessId=$Of AND Name='deno.exe'")
        if ($found.Count -gt 0) { return Get-Process -Id $found[0].ProcessId }
        Start-Sleep -Milliseconds 250
    }
    throw "FAIL: the app started no program from $tools"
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
$stray = $null
$foreign = $null
try {
    Assert-That (-not (Test-Path $exe)) "a runner without the app"
    Install-App
    $me = [Security.Principal.WindowsIdentity]::GetCurrent().Name
    $action = New-ScheduledTaskAction -Execute $exe -WorkingDirectory $dir
    $principal = New-ScheduledTaskPrincipal -UserId $me -LogonType Interactive -RunLevel Highest
    $settings = New-ScheduledTaskSettingsSet -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries -StartWhenAvailable -ExecutionTimeLimit 0 -Priority 4
    Register-ScheduledTask -TaskName $task -Action $action -Principal $principal -Settings $settings -Force | Out-Null

    # A program that does nothing and never ends, under the tools' names: the
    # app takes them for its own and downloads nothing.
    $sleeper = Join-Path $env:TEMP "sleeper.exe"
    Add-Type -OutputType WindowsApplication -OutputAssembly $sleeper -TypeDefinition "class P { static void Main() { System.Threading.Thread.Sleep(-1); } }"
    New-Item -ItemType Directory -Force $tools | Out-Null
    foreach ($name in @("yt-dlp.exe", "ffmpeg.exe", "deno.exe", "python.exe")) {
        Copy-Item $sleeper "$tools\$name" -Force
    }

    Write-Host "=== 1. killed ==="
    $app = Start-App
    $tool = Wait-Tool $app.Id
    $keeper = Get-Process -Name "sp-keeper"
    $window = @(Get-CimInstance Win32_Process -Filter "ParentProcessId=$($app.Id) AND Name='msedgewebview2.exe'")
    Assert-That ($window.Count -gt 0) "the app's window has its browser"
    $said = Invoke-RestMethod -Uri "$api/crash-restarts"
    Assert-That ($said.kept -eq $true) "a keeper watches the app"
    Assert-That (@($said.ends).Count -eq 0) "no crash is told"
    $down = [System.Diagnostics.Stopwatch]::StartNew()
    Stop-Process -Id $app.Id -Force
    Assert-That $tool.WaitForExit(5000) "the program the app had started ended with it"
    $app = Wait-App -Not $app.Id
    Assert-That (-not $keeper.HasExited) "the keeper lived on"
    Assert-That ($down.Elapsed.TotalSeconds -lt 30) "it answers again $([int]$down.Elapsed.TotalSeconds) s after the kill"
    $said = Invoke-RestMethod -Uri "$api/crash-restarts"
    $ends = @($said.ends)
    Assert-That ($said.kept -eq $true) "the keeper watches the new one"
    $runs = @($keeper.Id, $app.Id | ForEach-Object {
        [regex]::Match((Get-CimInstance Win32_Process -Filter "ProcessId=$_").CommandLine, "--run (\d{13})").Groups[1].Value
    })
    Assert-That ($runs[0] -and $runs[0] -eq $runs[1]) "the restart is of the same run: $runs"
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
    $tool = Wait-Tool $app.Id
    Stop-Process -Id $app.Id -Force
    Assert-That $tool.WaitForExit(5000) "the program of an app the keeper started ended with it"
    # Stop-Process does not wait: the app itself may be listed a moment longer.
    Assert-That $app.WaitForExit(5000) "the app ended"
    Assert-StaysDown "a planned end"

    Write-Host "=== 4. a deploy's stop ==="
    $app = Start-App
    # One of ours that is no child of this app, and one that is not ours.
    $stray = Start-Process -FilePath "$tools\python.exe" -PassThru
    Copy-Item $sleeper "$env:TEMP\python.exe" -Force
    $foreign = Start-Process -FilePath "$env:TEMP\python.exe" -PassThru
    # As the deploys: the keeper, the app, then the wait for all of ours.
    Stop-Process -Name "sp-keeper" -Force
    Stop-Process -Id $app.Id -Force
    & "$PSScriptRoot\app-gone.ps1"
    Assert-That ($LASTEXITCODE -eq 0) "app-gone.ps1 finds nothing left"
    Assert-That $stray.HasExited "app-gone.ps1 ended the program from our tools folder"
    Assert-That (-not $foreign.HasExited) "and left the one of the same name elsewhere"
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
    foreach ($started in @($standIn, $stray, $foreign)) {
        if ($started -and -not $started.HasExited) { $started.Kill() }
    }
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
