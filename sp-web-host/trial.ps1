<#
.SYNOPSIS
  songplayer#415 phase 0: show one web page, or a built-in test page, off-screen
  on this PC and measure it.

.DESCRIPTION
  Lies next to sp-web-trial.exe and sp_web_host.dll (the artifact
  "web-host-trial" of the workflow "Web page host"). It

  1. downloads OBS's pinned CEF build once into <Tools>\cef and checks it;
  2. counts the packets of every network adapter for <Seconds> without the page,
     then with it, then without it again;
  3. runs the page meanwhile: below normal priority, inside a Job object that
     ends every process with it, no window, no sound device.

  It sends nothing to the wall, NDI or a sound device and changes no setting of
  the PC. Results in <Out>: report.json, host.json, events.jsonl, *.png,
  sound.wav, adapters.json.

  When the page never loads or the internet goes away, the host still ends and
  adapters.json is still written. Exit code 0: the trial ran to its end; 1: it
  did not, and the reason is printed and in report.json. A built-in page that is
  not smooth is a result, not a failure: see "findings" in report.json.

.EXAMPLE
  .\trial.ps1 -Url https://example.com/ -Seconds 120 -Out C:\Temp\web-trial-1
.EXAMPLE
  .\trial.ps1 -Page numbered -Size 3840x2160 -Seconds 120 -Out C:\Temp\web-trial-2
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory = $true, ParameterSetName = 'Url')][string]$Url,
    [Parameter(Mandatory = $true, ParameterSetName = 'Page')]
    [ValidateSet('numbered', 'tone', 'clip', 'clip-1080', 'clip-2160')][string]$Page,
    [Parameter(Mandatory = $true)][string]$Out,
    [ValidateRange(5, 21600)][int]$Seconds = 60,
    [string]$Size = '1920x1080',
    [ValidateRange(1, 60)][int]$Fps = 60,
    [ValidateSet('timer', 'external')][string]$Clock = 'timer',
    [ValidateSet('texture', 'memory')][string]$Picture = 'texture',
    [ValidateSet('auto', 'warp', 'off')][string]$Gpu = 'auto',
    # JSON list of clicks and typed text; see README.md
    [string]$Script = '',
    # Keeps the logins between runs; default is a new profile in <Out>
    [string]$BrowserProfile = '',
    [string]$Tools = (Join-Path $env:LOCALAPPDATA 'sp-web-trial'),
    [ValidateRange(512, 16384)][int]$MemoryMb = 4096
)

$ErrorActionPreference = 'Stop'
Set-StrictMode -Version 2

$Counters = @(
    'ReceivedUnicastPackets', 'ReceivedMulticastPackets', 'ReceivedBroadcastPackets',
    'SentUnicastPackets', 'SentMulticastPackets', 'SentBroadcastPackets',
    'ReceivedBytes', 'SentBytes',
    'ReceivedDiscardedPackets', 'ReceivedPacketErrors',
    'OutboundDiscardedPackets', 'OutboundPacketErrors'
)

# $null when Windows cannot say, for example while an adapter goes away: the
# other readings still count.
function Get-Adapters {
    $stats = @{}
    try {
        foreach ($s in (Get-NetAdapterStatistics)) { $stats[$s.Name] = $s }
    } catch {
        Write-Host "reading the adapters failed: $_"
        return $null
    }
    @{ At = [Diagnostics.Stopwatch]::GetTimestamp(); Stats = $stats }
}

# Packets and bytes per second of each adapter between two readings.
function Get-Rates($From, $To) {
    if ($null -eq $From -or $null -eq $To) { return $null }
    $time = ($To.At - $From.At) / [double][Diagnostics.Stopwatch]::Frequency
    $adapters = [ordered]@{}
    foreach ($name in ($To.Stats.Keys | Sort-Object)) {
        if (-not $From.Stats.ContainsKey($name)) { continue }
        $rates = [ordered]@{}
        foreach ($c in $Counters) {
            $rates[$c] = [Math]::Round(($To.Stats[$name].$c - $From.Stats[$name].$c) / $time, 2)
        }
        $adapters[$name] = $rates
    }
    [ordered]@{ seconds = [Math]::Round($time, 1); per_second = $adapters }
}

# The last line a command of sp-web-trial prints is its result; the ones
# before it are for the reader.
function Invoke-Trial([string[]]$Arguments) {
    $lines = @(& $Trial @Arguments)
    for ($i = 0; $i -lt $lines.Count - 1; $i++) { Write-Host $lines[$i] }
    if ($LASTEXITCODE -ne 0) { throw "sp-web-trial $($Arguments[0]) failed (exit $LASTEXITCODE)" }
    $lines[-1]
}

$Trial = Join-Path $PSScriptRoot 'sp-web-trial.exe'
$Dll = Join-Path $PSScriptRoot 'sp_web_host.dll'
foreach ($file in @($Trial, $Dll)) {
    if (-not (Test-Path -LiteralPath $file)) { throw "missing: $file" }
}
# .NET and PowerShell do not share a current folder: make it absolute.
$Out = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($Out)
if (Test-Path -LiteralPath $Out) { throw "$Out exists: give a new folder" }

# Unpacking CEF must not disturb the PC either; children inherit this.
(Get-Process -Id $PID).PriorityClass = 'BelowNormal'

$cef = Invoke-Trial @('bundle', '--tools', $Tools)
$hostExe = Invoke-Trial @('assemble', '--cef', $cef, '--dll', $Dll)
New-Item -ItemType Directory -Path $Out | Out-Null

$run = @(
    'run', '--host', $hostExe, '--out', $Out,
    '--seconds', $Seconds, '--size', $Size, '--fps', $Fps,
    '--clock', $Clock, '--picture', $Picture, '--gpu', $Gpu, '--memory-mb', $MemoryMb
)
if ($Page) { $run += @('--page', $Page) } else { $run += @('--url', $Url) }
if ($Script) { $run += @('--script', $Script) }
if ($BrowserProfile) { $run += @('--profile', $BrowserProfile) }

Write-Host "adapters without the page: $Seconds s"
$a = Get-Adapters
Start-Sleep -Seconds $Seconds
$b = Get-Adapters
Write-Host "the page: $Seconds s"
$failure = $null
try { Write-Host (Invoke-Trial $run) } catch { $failure = $_ }
$c = Get-Adapters
Write-Host "adapters without the page again: $Seconds s"
Start-Sleep -Seconds $Seconds
$d = Get-Adapters

$adapters = [ordered]@{
    before = Get-Rates $a $b
    during = Get-Rates $b $c
    after  = Get-Rates $c $d
}
$file = Join-Path $Out 'adapters.json'
[IO.File]::WriteAllText($file, ($adapters | ConvertTo-Json -Depth 6))
Write-Host $file
if ($failure) {
    Write-Host "the trial failed: $failure"
    exit 1
}
exit 0
