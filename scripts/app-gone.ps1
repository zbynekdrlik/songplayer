# Issue 414: run by every workflow step that stopped the app, before anything
# is installed or started again.
#
# The app's helper processes (sp-audio-host.exe: ASIO, the GPU clocks, NVAPI;
# sp-web-host.exe: the web pages; uxplay.exe: AirPlay) end by themselves once
# the app is gone, but one of them can be stuck in a driver. It would keep its
# exe locked during the install, and its ASIO driver, port or surface away
# from the next app. So: wait for all of them, end what is left after
# $GraceSec seconds, and say what still runs after $TimeoutSec.
#
# The programs in the app's tools folder (yt-dlp, ffmpeg, deno, the lyrics
# python) end with the app too (#418), but one left behind can hold a port of
# the app's Dante output or a file. They are found by the FOLDER they run from:
# another program's ffmpeg or python is not ours. A venv's python.exe there
# ends the base python it started.
#
# sp-keeper.exe starts the app again after an unplanned end, so each step ends
# it BEFORE it stops the app; one still here is ended at once.
#
# Exit code: 0 = nothing of ours runs, 1 = something does (named).
#
# Usage (in a `shell: powershell` step):
#   & "$env:GITHUB_WORKSPACE\scripts\app-gone.ps1"
#   if ($LASTEXITCODE -ne 0) { ... }

param(
    [int]$TimeoutSec = 30,
    [int]$GraceSec = 5
)

$ErrorActionPreference = "Stop"

$keeper = "sp-keeper"
$helpers = @("sp-audio-host", "sp-web-host", "uxplay")
$apps = @("MediaPlayer", "SongPlayer")
$names = @($keeper) + $helpers + $apps
$tools = "C:\ProgramData\SongPlayer\cache\tools\"

$clock = [System.Diagnostics.Stopwatch]::StartNew()
while ($true) {
    $left = @(Get-Process | Where-Object {
        $names -contains $_.ProcessName -or
        ($_.Path -and $_.Path.StartsWith($tools, [StringComparison]::OrdinalIgnoreCase))
    })
    if ($left.Count -eq 0) {
        Write-Host "app gone: no process of ours is left ($([int]$clock.Elapsed.TotalSeconds) s)"
        exit 0
    }
    if ($clock.Elapsed.TotalSeconds -ge $TimeoutSec) {
        $still = ($left | ForEach-Object { "$($_.ProcessName).exe (PID $($_.Id))" }) -join ", "
        Write-Host "::error::still running after $TimeoutSec s: $still"
        exit 1
    }
    # Never the app: the step that stops it quiesces its Spout senders first.
    $end = @($left | Where-Object { $_.ProcessName -eq $keeper })
    if ($clock.Elapsed.TotalSeconds -ge $GraceSec) {
        $end = @($left | Where-Object { $apps -notcontains $_.ProcessName })
    }
    foreach ($process in $end) {
        Write-Host "app gone: ending $($process.ProcessName).exe (PID $($process.Id))"
        # One that ended meanwhile is fine; one that cannot be ended is named above.
        Stop-Process -Id $process.Id -Force -ErrorAction SilentlyContinue
    }
    Start-Sleep -Milliseconds 500
}
