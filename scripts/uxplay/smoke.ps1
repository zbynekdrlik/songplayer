# #364: check the UxPlay bundle on a clean Windows PATH (no MSYS2): every
# GStreamer element UxPlay's pipelines and SongPlayer's RTP forwarding need
# loads from the bundle alone, and uxplay.exe starts its AirPlay server with
# the exact options SongPlayer starts it with, then is stopped.
param([Parameter(Mandatory = $true)][string]$Bundle)
$ErrorActionPreference = "Stop"

$bin = Join-Path $Bundle "bin"
$env:PATH = "$bin;C:\Windows\System32;C:\Windows"
$env:GST_PLUGIN_SYSTEM_PATH = Join-Path $Bundle "lib\gstreamer-1.0"
$env:GST_PLUGIN_PATH = ""
$env:GST_PLUGIN_SCANNER = Join-Path $Bundle "libexec\gstreamer-1.0\gst-plugin-scanner.exe"
$env:GST_REGISTRY = Join-Path $env:RUNNER_TEMP "uxplay-smoke-registry.bin"

$elements = @(
  "appsrc", "queue", "avdec_aac", "avdec_alac", "audioconvert", "audioresample",
  "volume", "level", "h264parse", "h265parse", "aacparse", "rtph264pay",
  "rtph265pay", "rtpL16pay", "udpsink", "videoflip", "videoscale",
  "imagefreeze", "textoverlay"
)
$missing = @()
foreach ($e in $elements) {
  & (Join-Path $bin "gst-inspect-1.0.exe") --exists $e
  if ($LASTEXITCODE -ne 0) { $missing += $e }
}
if ($missing.Count -gt 0) { throw "elements missing from the bundle: $($missing -join ', ')" }
Write-Host "all $($elements.Count) elements load from the bundle"

# #364 round 8: uxplay.exe is the PATCHED build (patches/0001: RTP mode stamps
# both forwarded streams on the phone clock). The build proved the patched
# renderers' RTP times (rtp_pts_check); this proves the bundle carries them.
$exeText = [System.Text.Encoding]::ASCII.GetString([System.IO.File]::ReadAllBytes((Join-Path $bin "uxplay.exe")))
foreach ($marker in @(
    "songplayer-0001: RTP video stamped on the phone clock",
    "songplayer-0001: RTP audio stamped on the phone clock")) {
  if (-not $exeText.Contains($marker)) { throw "uxplay.exe is not the patched build: no '$marker'" }
}
foreach ($f in @("0001-rtp-mode-phone-clock-pts.patch", "build-bundle.sh")) {
  if (-not (Test-Path (Join-Path $Bundle "licenses\uxplay-patches\$f"))) {
    throw "the bundle does not carry $f it was built with (GPL source offer)"
  }
}
Write-Host "uxplay.exe is the patched build, its patch and build script in licenses\uxplay-patches"

$out = Join-Path $env:RUNNER_TEMP "uxplay-smoke.out"
$err = Join-Path $env:RUNNER_TEMP "uxplay-smoke.err"
# The arguments `screen_share::airplay::child::uxplay_args` gives (keep them
# the same); Start-Process joins an array with spaces, so an argument with a
# space carries its own quotes.
$uxArgs = @(
  "-n", "`"SongPlayer smoke`"", "-nh", "-pin", "4321", "-p",
  "-vrtp", "`"config-interval=1 timestamp-offset=0 perfect-rtptime=false ! udpsink host=127.0.0.1 port=5600 sync=false`"",
  "-artp", "`"pt=96 timestamp-offset=0 perfect-rtptime=false ! udpsink host=127.0.0.1 port=5602 sync=false`""
)
$p = Start-Process -FilePath (Join-Path $bin "uxplay.exe") -ArgumentList $uxArgs `
  -RedirectStandardOutput $out -RedirectStandardError $err -PassThru -NoNewWindow
$listening = $false
for ($i = 0; $i -lt 30 -and -not $p.HasExited; $i++) {
  Start-Sleep -Milliseconds 500
  $l = Get-NetTCPConnection -State Listen -OwningProcess $p.Id -ErrorAction SilentlyContinue
  if ($l) {
    Write-Host "listening: $(($l | ForEach-Object { "$($_.LocalAddress):$($_.LocalPort)" }) -join ', ')"
    $listening = $true; break
  }
}
$exited = $p.HasExited
if (-not $exited) { Stop-Process -Id $p.Id -Force }
Write-Host "--- uxplay stdout"; Get-Content $out
Write-Host "--- uxplay stderr"; Get-Content $err
if ($exited) { throw "uxplay.exe exited on its own (code $($p.ExitCode))" }
if (-not $listening) { throw "uxplay.exe never listened on a TCP port within 15 s" }
$text = (Get-Content $out, $err -Raw) -join "`n"
if ($text -match "(?i)no element|missing plugin|could not link|failed to create") {
  throw "uxplay.exe reported a pipeline problem: $($Matches[0])"
}
Write-Host "uxplay.exe started its AirPlay server from the bundle alone"
