<#
.SYNOPSIS
    Builds SongPlayer's part of the web page host, sp-web-host.dll.
.DESCRIPTION
    Needs no CEF: it links the import library in lib\. No installer and no
    artifact of ours carries CEF, the PC downloads it itself.
#>
param(
    # The folder that gets sp-web-host.dll.
    [Parameter(Mandatory = $true)][string]$Out
)
$ErrorActionPreference = 'Stop'
$to = (Resolve-Path $Out).Path
# cargo reads .cargo\config.toml from the folder it is started in.
Push-Location (Split-Path $PSScriptRoot)
try {
    cargo build --locked --release -p sp-web-host
    if ($LASTEXITCODE -ne 0) { throw 'the host is not built' }
    Copy-Item target\release\sp_web_host.dll (Join-Path $to 'sp-web-host.dll') -Force
} finally {
    Pop-Location
}
Write-Host "sp-web-host.dll is in $to"
