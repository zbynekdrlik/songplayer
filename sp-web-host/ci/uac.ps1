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
    [Parameter(Mandatory = $true)][string]$Folder
)

$ErrorActionPreference = 'Stop'
$ps = Join-Path $PSHOME 'powershell.exe'
$user = 'trialadmin'
# Only admins may enter: the host, which is no admin, must still get its folder.
$out = Join-Path $Folder 'admins-only\trial'
$done = Join-Path $Folder 'said\exit.txt'
$screen = Join-Path $Folder 'said\screen.txt'

function Get-Arguments([string]$Next) {
    "-NoProfile -ExecutionPolicy Bypass -File `"$PSCommandPath`" -Part $Next -Folder `"$Folder`""
}

if ($Part -eq 'raise') {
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
        & (Join-Path $Folder 'bundle\trial.ps1') -Page tone -Seconds 10 -Picture memory -Gpu off -Tools (Join-Path $Folder 'tools') -Out $out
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

$until = (Get-Date).AddMinutes(4)
while (-not (Test-Path -LiteralPath $done) -and (Get-Date) -lt $until) { Start-Sleep -Seconds 1 }
if (Test-Path -LiteralPath $screen) { Get-Content -LiteralPath $screen | Write-Host }
if (-not (Test-Path -LiteralPath $done)) { throw 'the elevated trial did not end within 4 minutes' }
$report = Get-Content (Join-Path $out 'report.json') -Raw | ConvertFrom-Json
$processes = @($report.watch.processes)
$processes | Format-Table pid, role, integrity, elevated | Out-String | Write-Host
$code = Get-Content -LiteralPath $done
if ($code -ne '0') { throw "trial.ps1 ended with: $code" }
if (@($processes | Where-Object { $_.role -eq 'browser' }).Count -ne 1) { throw 'not exactly one browser process' }
if (@($processes | Where-Object { $_.elevated -or $_.integrity -eq 'high' }).Count) { throw 'a process is elevated' }
if (@($report.findings | Where-Object { -not $_.ok }).Count) { throw 'the tone was not whole' }
exit 0
