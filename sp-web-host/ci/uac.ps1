<#
.SYNOPSIS
  Runs trial.ps1 as resume-snv does: from the elevated half of an admin account
  with UAC, on a desktop with explorer. CI only: it makes an account.

.DESCRIPTION
  A hosted runner's own account is an admin without the split token of UAC, so
  Chromium's second start (feature AutoDeElevate) never shows there. "main" makes
  an ordinary admin account and starts "raise" with it, which Windows gives the
  plain half; "raise" asks for the elevated half ("RunAs", which the runner grants
  without a question); "trial" runs there.
#>
param(
    [ValidateSet('main', 'raise', 'trial')][string]$Part = 'main',
    # Holds bundle\ and tools\; readable for every account
    [Parameter(Mandatory = $true)][string]$Folder,
    # Instead of trial.ps1: SongPlayer's own client, from songplayer\
    [switch]$SongPlayer
)

$ErrorActionPreference = 'Stop'
$ps = Join-Path $PSHOME 'powershell.exe'
$user = 'trialadmin'
# Only admins may enter: the host, which is no admin, must still get its folder.
$out = Join-Path $Folder 'admins-only\trial'
$plain = Join-Path $Folder 'said\plain'
$done = Join-Path $Folder 'said\exit.txt'
$screen = Join-Path $Folder 'said\screen.txt'

function Get-Arguments([string]$Next) {
    $more = if ($SongPlayer) { ' -SongPlayer' } else { '' }
    "-NoProfile -ExecutionPolicy Bypass -File `"$PSCommandPath`" -Part $Next -Folder `"$Folder`"$more"
}

if ($Part -eq 'raise') {
    # The plain half first: there is nothing to take away from its token.
    if (-not $SongPlayer) { & (Join-Path $Folder 'bundle\trial.ps1') -Page tone -Seconds 5 -Picture memory -Gpu off -Tools (Join-Path $Folder 'tools') -Out $plain }
    Start-Process $ps -Verb RunAs -ArgumentList (Get-Arguments 'trial')
    exit 0
}

if ($Part -eq 'trial') {
    $code = 'no exit code'
    Start-Transcript $screen | Out-Null
    try {
        Add-Type -Namespace Uac -Name Token -MemberDefinition '[DllImport("advapi32.dll")] public static extern bool GetTokenInformation(IntPtr token, int kind, out int value, int size, out int used);'
        $type = 0; $used = 0
        $me = [Security.Principal.WindowsIdentity]::GetCurrent()
        [void][Uac.Token]::GetTokenInformation($me.Token, 18, [ref]$type, 4, [ref]$used)
        # 2 is TokenElevationTypeFull, the one Chromium starts itself again for.
        if ($type -ne 2) { throw "the elevation type is $type, not 2: this proves nothing" }
        if ($SongPlayer) {
            $own = Join-Path $Folder 'songplayer'
            & (Join-Path $own 'web_host_selftest.exe') --dll (Join-Path $own 'sp-web-host.dll') --tools (Join-Path $Folder 'tools') --out $out | Out-Host
        } else {
            & (Join-Path $Folder 'bundle\trial.ps1') -Page tone -Seconds 10 -Picture memory -Gpu off -Tools (Join-Path $Folder 'tools') -Out $out
        }
        $code = "$LASTEXITCODE"
    } catch {
        Write-Host "$_"
    } finally {
        Stop-Transcript | Out-Null
        [IO.File]::WriteAllText($done, $code)
    }
    exit 0
}

foreach ($name in 'admins-only', 'said') {
    New-Item -ItemType Directory -Path (Join-Path $Folder $name) | Out-Null
}
icacls (Join-Path $Folder 'admins-only') /inheritance:r /grant '*S-1-5-32-544:(OI)(CI)F' '*S-1-5-18:(OI)(CI)F' | Out-Null
if ($LASTEXITCODE -ne 0) { throw 'icacls failed' }

$secret = ConvertTo-SecureString ([Guid]::NewGuid().ToString() + 'aA1!') -AsPlainText -Force
New-LocalUser $user -Password $secret | Out-Null
Add-LocalGroupMember -SID S-1-5-32-544 -Member $user
$login = New-Object Management.Automation.PSCredential "$env:COMPUTERNAME\$user", $secret
Start-Process $ps -Credential $login -WorkingDirectory $Folder -ArgumentList (Get-Arguments 'raise')

$until = (Get-Date).AddMinutes($(if ($SongPlayer) { 12 } else { 4 }))
# What else the runner did: Windows works for a new account after its first
# login, and a start of the browser then takes seconds.
$busy = @()
$cores = [Environment]::ProcessorCount
$used = @{}
$at = [Diagnostics.Stopwatch]::StartNew()
while (-not (Test-Path -LiteralPath $done) -and (Get-Date) -lt $until) {
    Start-Sleep -Seconds 1
    $now = @{}
    foreach ($p in [Diagnostics.Process]::GetProcesses()) {
        try { $now["$($p.ProcessName) $($p.Id)"] = $p.TotalProcessorTime.TotalSeconds } catch { continue }
    }
    $took = $at.Elapsed.TotalSeconds; $at.Restart()
    $most = $now.Keys | ForEach-Object { [pscustomobject]@{ Name = $_; Cores = ($now[$_] - [double]$used[$_]) / $took } } |
        Where-Object { $_.Name -notlike 'Idle *' } | Sort-Object Cores -Descending
    $all = ($most | Measure-Object Cores -Sum).Sum
    if ($used.Count -and ($all -gt 0.8 * $cores -or $took -gt 2)) {
        $names = ($most | Select-Object -First 5 | ForEach-Object { '{0} {1:n1}' -f $_.Name, $_.Cores }) -join ', '
        $busy += '{0:HH:mm:ss} {1:n1} of {2} cores, {3:n1} s: {4}' -f (Get-Date).ToUniversalTime(), $all, $cores, $took, $names
    }
    $used = $now
}
Write-Host "seconds in which the runner was busy: $($busy.Count)"
$busy | Write-Host
if (Test-Path -LiteralPath $screen) { Get-Content -LiteralPath $screen | Write-Host }
if (-not (Test-Path -LiteralPath $done)) { throw 'the elevated trial did not end in time' }
$code = Get-Content -LiteralPath $done
$wrong = @()
if ($code -ne '0') { $wrong += "it ended with: $code" }
foreach ($result in $(if (-not $SongPlayer) { $plain, $out })) {
    $report = Get-Content (Join-Path $result 'report.json') -Raw | ConvertFrom-Json
    $processes = @($report.watch.processes)
    Write-Host "$result, end: $($report.end | ConvertTo-Json -Compress)"
    $processes | Format-Table pid, role, integrity, elevated | Out-String | Write-Host
    if (@($processes | Where-Object { $_.role -eq 'browser' }).Count -ne 1) { $wrong += "${result}: not exactly one browser process" }
    if (@($processes | Where-Object { $_.elevated -or $_.integrity -eq 'high' }).Count) { $wrong += "${result}: a process is elevated" }
    # That it plays, not how evenly: a shared runner stalls for tens of ms, so
    # "whole" and "late" say something only on a PC (trial.ps1 there).
    $plays = @($report.findings | Where-Object { $_.ok -and $_.what -in 'the sine is 1 kHz', 'the sound lasts' })
    if ($plays.Count -ne 2) { $wrong += "${result}: the tone did not play" }
}
if ($wrong) { throw ($wrong -join '; ') }
exit 0
