# Makes the post-deploy suite's folder (the current one, e2e) ready to run:
# its packages, bundled Chromium and Microsoft Edge. Used by ci.yml (SNV) and
# deploy-pp.yml (PP).
#
# The specs with a live preview <video> run in Edge, since bundled Chromium has
# no H.264/AAC. The PC's own Edge is used and only a missing one is installed:
# with CI=true "playwright install msedge" downloads and installs Edge again on
# every run, and on 25.12.2026 a failed download stopped the whole suite.
$ErrorActionPreference = "Stop"

function Invoke-Checked([string]$what, [scriptblock]$command, [int]$lines) {
  # npm and playwright write notices to stderr: only the exit code decides.
  $ErrorActionPreference = "Continue"
  & $command 2>&1 | Select-Object -Last $lines
  if ($LASTEXITCODE -ne 0) {
    Write-Host "FAIL: $what failed (exit $LASTEXITCODE)"
    exit 1
  }
}

Invoke-Checked "npm ci" { npm ci } 5
Invoke-Checked "npx playwright install chromium" { npx playwright install chromium } 3

# The places Playwright's msedge channel looks for msedge.exe.
$edge = @(
  "${env:ProgramFiles(x86)}\Microsoft\Edge\Application\msedge.exe",
  "${env:ProgramFiles}\Microsoft\Edge\Application\msedge.exe",
  "${env:LOCALAPPDATA}\Microsoft\Edge\Application\msedge.exe"
) | Where-Object { Test-Path -LiteralPath $_ } | Select-Object -First 1
if ($edge) {
  Write-Host "Microsoft Edge for the preview specs: $edge"
} else {
  Write-Host "Microsoft Edge is missing - installing it for the preview specs"
  Invoke-Checked "npx playwright install msedge" { npx playwright install msedge } 3
}
