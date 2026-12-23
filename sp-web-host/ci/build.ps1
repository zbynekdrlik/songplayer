<#
.SYNOPSIS
    Builds SongPlayer's part of the web page host, sp-web-host.dll.
.DESCRIPTION
    Linking needs the import library of OBS's CEF build, so that build is
    downloaded to -Tools and checked against its pinned hash. Nothing of CEF
    goes to -Out: no installer and no artifact of ours carries it, the PC
    downloads it itself.
#>
param(
    # Where CEF goes; outside of everything that is packed.
    [Parameter(Mandatory = $true)][string]$Tools,
    # The folder that gets sp-web-host.dll.
    [Parameter(Mandatory = $true)][string]$Out
)
$ErrorActionPreference = 'Stop'
$to = (Resolve-Path $Out).Path
# cargo reads .cargo\config.toml from the folder it is started in.
Push-Location (Split-Path $PSScriptRoot)
try {
    cargo build --locked --release -p sp-web-trial
    if ($LASTEXITCODE -ne 0) { throw 'the launcher is not built' }
    $env:SP_CEF_DIR = & target\release\sp-web-trial.exe bundle --tools $Tools | Select-Object -Last 1
    if ($LASTEXITCODE -ne 0) { throw 'the CEF build is not there' }
    cargo build --locked --release -p sp-web-host
    if ($LASTEXITCODE -ne 0) { throw 'the host is not built' }
    Copy-Item target\release\sp_web_host.dll (Join-Path $to 'sp-web-host.dll') -Force
} finally {
    Pop-Location
}
Write-Host "sp-web-host.dll is in $to"
