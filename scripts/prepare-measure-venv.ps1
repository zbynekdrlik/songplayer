# The Python of the post-deploy gates that measure (the A/V gate and the wall
# frame gate), in its own venv: created once, checked on every run. Used by
# ci.yml (SNV) and deploy-pp.yml (PP, the wall frame gate only).
#
# #221: the A/V gate (scripts/av_sync_check.py) must never share
# SongPlayer's lyrics venv: SongPlayer may reinstall its packages at
# startup (numpy replaced mid-analysis failed CI run 36475215084 with
# "No module named 'numpy.fft'"). It gets its OWN small venv, created
# once and verified on every run. numpy is pinned to the version the
# Eval Checks job tests av_sync_check.py with; av_sync_check.py and
# its sibling av_sync_drift / av_sync_warp import nothing else.
# Continue (NOT Stop): pip may print notices on stderr; every native
# call below is judged by its own exit code instead.
$ErrorActionPreference = "Continue"
$venv = "C:\ProgramData\SongPlayer\e2e\avsync_venv"
$py = Join-Path $venv "Scripts\python.exe"
$numpy = "2.1.1"
if (-not (Test-Path $py)) {
  # The box's Python 3.12, installed for the machine (SNV) or for its user
  # (PP). numpy 2.1.1 ships wheels for CPython 3.10-3.13 only, so never fall
  # back to whatever `python` is on PATH: fail clearly instead.
  $sys = @(
    "C:\Program Files\Python312\python.exe",
    "$env:LOCALAPPDATA\Programs\Python\Python312\python.exe"
  ) | Where-Object { Test-Path -LiteralPath $_ } | Select-Object -First 1
  if (-not $sys) {
    Write-Error "FAIL: no Python 3.12 on this PC - the measuring venv needs it"
    exit 1
  }
  Write-Host "Creating the A/V gate venv at $venv with $sys"
  & $sys -m venv $venv
  if ($LASTEXITCODE -ne 0) {
    Write-Error "FAIL: python -m venv $venv exited $LASTEXITCODE"
    exit 1
  }
}
# Exit 3 (no traceback) when numpy is missing or another version.
& $py -c "import sys, importlib.util as u; sys.exit(3) if u.find_spec('numpy') is None else None; import numpy; sys.exit(0 if numpy.__version__ == '$numpy' else 3)"
if ($LASTEXITCODE -ne 0) {
  Write-Host "Installing numpy==$numpy into the A/V gate venv"
  & $py -m pip install --disable-pip-version-check --no-input "numpy==$numpy"
  if ($LASTEXITCODE -ne 0) {
    Write-Error "FAIL: pip install numpy==$numpy exited $LASTEXITCODE"
    exit 1
  }
}
# Verify: the script and its siblings start (their top-level
# imports), and numpy.fft - which numpy 2 loads lazily and the
# scripts use only inside functions - really imports (the module CI
# run 36475215084 lost mid-analysis).
& $py "$PSScriptRoot\av_sync_check.py" --help | Out-Null
if ($LASTEXITCODE -ne 0) {
  Write-Error "FAIL: av_sync_check.py does not start under $py (exit $LASTEXITCODE)"
  exit 1
}
$version = & $py -c "import numpy, numpy.fft; print(numpy.__version__)"
if ($LASTEXITCODE -ne 0) {
  Write-Error "FAIL: numpy.fft does not import under $py (exit $LASTEXITCODE)"
  exit 1
}
Write-Host "OK: the A/V gate venv at $venv has numpy $version with numpy.fft"
# #272 lane 2: the wall frame gate (e2e/post-deploy-wall-frames.spec.ts)
# runs scripts/wall_frames.py from this venv; it reads SongPlayer's
# Spout sender SP-program-MAX through SpoutGL (the versions of the
# box's ops\probe-venv).
# numpy stays pinned.
$spoutgl = "0.1.1"
$glfw = "2.10.2"
$pyopengl = "3.1.10"
& $py -c "import sys, importlib.metadata as m; sys.exit(0 if (m.version('SpoutGL'), m.version('glfw'), m.version('PyOpenGL')) == ('$spoutgl', '$glfw', '$pyopengl') else 3)" 2>$null
if ($LASTEXITCODE -ne 0) {
  Write-Host "Installing SpoutGL==$spoutgl glfw==$glfw PyOpenGL==$pyopengl into the e2e venv"
  & $py -m pip install --disable-pip-version-check --no-input "SpoutGL==$spoutgl" "glfw==$glfw" "PyOpenGL==$pyopengl" "numpy==$numpy"
  if ($LASTEXITCODE -ne 0) {
    Write-Error "FAIL: pip install SpoutGL==$spoutgl glfw==$glfw PyOpenGL==$pyopengl exited $LASTEXITCODE"
    exit 1
  }
}
& $py "$PSScriptRoot\wall_frames.py" --help | Out-Null
if ($LASTEXITCODE -ne 0) {
  Write-Error "FAIL: wall_frames.py does not start under $py (exit $LASTEXITCODE)"
  exit 1
}
& $py -c "import SpoutGL, glfw, OpenGL.GL, numpy; import sys; sys.exit(0 if numpy.__version__ == '$numpy' else 3)"
if ($LASTEXITCODE -ne 0) {
  Write-Error "FAIL: SpoutGL does not import under $py, or numpy moved off $numpy (exit $LASTEXITCODE)"
  exit 1
}
Write-Host "OK: the e2e venv also has SpoutGL $spoutgl for the wall frame gate"
