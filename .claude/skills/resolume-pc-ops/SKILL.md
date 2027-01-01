---
name: resolume-pc-ops
description: >
  Work on SongPlayer's two Windows PCs, songs-snv (10.77.9.26) and resolume-pp.
  Load before a deployment, a runner check, Resolume diagnostics or any work that
  touches a live PC: access, what belongs to whom, Arena, CI cancel policy.
user-invocable: false
triggers:
  - songs-snv
  - resolume-pp
  - win-songs-snv
  - Resolume Arena
  - 10.77.9.26
  - CI deploy
  - runner
  - MediaPlayer.exe
---

# SongPlayer's Windows PCs

## songs-snv, the SNV PC since 31.12.2026

- **Reach it:** the `fleet` gateway, machine `win-songs-snv`, user `newlevel`; HTTP on
  `http://songs-snv.lan:8920` (10.77.9.26).
- **SongPlayer:** `E:\SongPlayer\app`, data `C:\ProgramData\SongPlayer` (its `cache` is a junction to
  `E:\SongPlayer\cache`). Started at logon by the task `MediaPlayer` on processors 4-11 (affinity
  0xFF0) at High priority. Another path of the exe must be told to dstack first: its Dante filter
  refuses an unknown one (error 10013).
- **Runner:** `C:\actions-runner`, BelowNormal, processors 4-11. Python
  `C:\Program Files\Python312\python.exe`. Chrome, no Edge.
- **Not ours on it:** wall-songs (443, 8940), dasio's Dante sound card on processors 2 and 3 and the
  Windows settings (MMCSS stays off on purpose), `dsend` (dstack), Arena (REST 8090), Process Lasso.
- **A restart of this PC needs the owner's yes.** Copies at most 400 Mbit/s, one at a time.
  **Downloads by hand at most 20 Mbit/s** (`curl.exe --limit-rate 2500K`; pip has no limit, so fetch its
  wheels with curl first), none in a service: the church's line has about 85 Mbit/s and a full one costs
  the others 6 to 25 % of their packets (mikrotik-nlm#125).
- Arena's output goes over NDI to vdisplay on cam3; no wall display hangs on this PC.
- wall-songs keeps 443, so SongPlayer serves no HTTPS of its own here (`web_tls_name` empty).

What the sections below say of `win-resolume` / `resolume-snv` was learned on the old SNV PC (RTX
3070 Ti, its displays, Surround and GPU clocks are gone with it). The tool traps and Arena's
behaviour hold on.

## Public URL `spsnv.newlevel.media` — Cloudflare Tunnel, TCP-only on this network

The dashboard is published through a token-run Cloudflare Tunnel (`Cloudflared`
Windows service, tunnel `0242c8d3-…`, token file
`C:\ProgramData\cloudflared_tunnel_token.txt`). Ingress is managed remotely in
the Cloudflare dashboard, so there is no local ingress config to inspect.

**Symptom → cause map when the domain is down:**

| What you see | What it means |
|---|---|
| HTTP **530 / `error code: 1033`** | No connector registered — the tunnel is down. The origin is irrelevant; check the service, not SongPlayer. |
| `Cloudflared` service `Running` but the Application event log shows *"Cloudflared service starting"* every ~40 s | Crash loop. `sc.exe qfailure Cloudflared` shows `RESTART -- Delay = 20000 ms`, so a dead connector looks alive in `Get-Service`. |
| stderr `failed to dial to edge with quic: timeout: handshake did not complete in time` | **UDP 7844 is blocked on the current network** — the 2026-08-07 outage, which began at a reboot after the LAN was switched. |

**The fix (already applied, persists across reboots):** force the TCP transport.
The service `binPath` now carries `--protocol http2`:

```powershell
$tok = (Get-Content C:\ProgramData\cloudflared_tunnel_token.txt -Raw).Trim()
$bp  = '"C:\Program Files\cloudflared\cloudflared.exe" tunnel --no-autoupdate --protocol http2 run --token ' + $tok
(Get-WmiObject Win32_Service -Filter "Name='Cloudflared'").Change($null,$bp)   # 0 = OK
Restart-Service Cloudflared -Force
```

Read the token from that file — never type or echo it. Confirm with
`Test-NetConnection region1.v2.argotunnel.com -Port 7844` (TCP reachable while
QUIC is not) and expect four `Registered tunnel connection … protocol=http2`
lines within seconds. Verify the tunnel from dev1 through a Cloudflare address,
because the LAN's DNS leads the name straight to the box (200, tunnel untouched):
`curl -s -o /dev/null -w '%{http_code}' --resolve "spsnv.newlevel.media:443:$(dig +short A spsnv.newlevel.media @1.1.1.1 | head -1)" https://spsnv.newlevel.media/` → **`302`**
(since #155 the public hostname is behind Cloudflare Access — a 302 to
`newlevelchurch.cloudflareaccess.com` is the healthy "tunnel up" signal, NOT a
`200`; see the Cloudflare Access subsection below). To confirm the ORIGIN behind
the tunnel is serving, check the on-box LAN path instead:
`Invoke-WebRequest http://127.0.0.1:8920/api/v1/status` → `200`.

Diagnose the service's own stderr by launching a SECOND short-lived copy with
`Start-Process -RedirectStandardError` (extra connectors are harmless) — the
Windows service itself writes only "starting"/"stopped" to the event log and
discards cloudflared's real output.

### Public dashboard is behind Cloudflare Access (email OTP) — since 2026-09-14 (#155)

`spsnv.newlevel.media` is protected by a **Cloudflare Access** (Zero Trust) app with
a One-time PIN identity provider and an e-mail allowlist (the 3 owners). Only the
**public hostname** is gated — the LAN path (`http://10.77.9.26:8920`,
`sp.local`) is untouched. So the healthy signals differ by path:

- **Public** (the `--resolve` form above) `https://spsnv.newlevel.media/` → **302** to
  `newlevelchurch.cloudflareaccess.com/cdn-cgi/access/login/...` is now the
  CORRECT "up" signal, **not** a fault. A `200` through a Cloudflare address without a
  logged-in `CF_Authorization` cookie would mean Access is OFF (the #155 bug).
- **LAN / on-box** `Invoke-WebRequest http://127.0.0.1:8920/api/v1/status` → **200**
  is the origin-health check (Access does not sit on the local port).
- Access covers the whole hostname; `/api/v1/peer` has an app of its own that
  takes PP's service token (#404), never remove it alone. The dashboard
  WebSocket `/api/v1/ws` also rides the `CF_Authorization` cookie once logged in.

Full config (app/policy ids, add/remove an email, rollback, the
peer app) is in `scripts/cloudflare/README.md`.
The Cloudflare API token lives at `~/.secrets/cloudflare-newlevel-access` on the
dev box — never echo or commit it.

### The node's own HTTPS on the LAN (`spsnv.newlevel.media` on :443) — #404

While `web_tls_name` is set, SongPlayer itself listens on :443 with its own Let's
Encrypt certificate, and the church LAN's DNS leads that name straight to the PC
(no tunnel, no Access). From outside, the same name still goes through the
tunnel above. What it does now: `GET /api/v1/status` `web_tls` (`state`,
`last_error`), or Nastavenia "Pripojenia". The certificate and
its key are in `C:\ProgramData\SongPlayer\tls\<name>\`: never print them. How it
works, how to switch it on and the LAN DNS rule: `.claude/rules/web-tls.md`.

## MCP tool traps (cost two agents hours on 2026-08-05)

- **`mcp__win-resolume__FileWrite` SILENTLY TRUNCATES `content` over ~20,000
  characters.** It raises no error — it writes less than you passed and reports
  the smaller count, so the file looks written and then fails at runtime in a
  confusing way. Write large files in `append: true` chunks and VERIFY the remote
  size/line count afterwards.
- **PowerShell mangles inline python.** `python -c "..."` breaks on `$`, quotes
  and backticks (a SQL `length(value)` became *"The term 'value' is not
  recognized as the name of a cmdlet"*). ALWAYS `FileWrite` a `.py` file, then
  run it with `Shell`.
- **`mcp__win-resolume__Shell` STRIPS the PowerShell `$_` automatic variable from
  the command string** (a `$_.Line` arrives as a bare `.Line` → *"Unexpected token
  '.Line'"*; `'STATUS_ERR: ' + $_.Exception.Message` → *"You must provide a value
  expression following the '+'"*, #171 2026-09-17). So NEVER use `$_` in a Shell
  one-liner: emit a property directly (`(Select-String … -Pattern 'x').Line | Select -Last 6`,
  not `… | %{ $_.Line }`), or `FileWrite` a `.ps1`/`.py` and run the file. Quick
  read-only probes that DO survive: `curl.exe -s http://127.0.0.1:8920/api/v1/…`,
  `Select-String -Path <log> -Pattern '…'`. Also: a RECURSIVE `Get-ChildItem` over
  `C:\ProgramData\SongPlayer` times out (270k+ cache files) — target the log dir
  (`songplayer.<date>.log`) or `-File` at the root directly.
- **`mcp__win-resolume__FileRead` truncates around ~100,000 characters** (also
  undocumented) and per-file MCP round trips are slow. To pull a BATCH of files
  back, start a temporary `python -m http.server` on the box, `curl` them from
  the dev side, then stop it.
- **`Shell` + `Start-Process -RedirectStandardOutput` BLOCKS until the child
  exits, and after the tool's timeout the server RE-RUNS the command with the
  system `C:\Program Files\Python312\python.exe`** — a long eval batch was
  running twice (double API calls, 429s) on 2026-09-12. Launch background work
  with `Invoke-CimMethod -ClassName Win32_Process -MethodName Create
  -Arguments @{CommandLine='cmd.exe /c ""<python>" -u "<script>" > "<log>" 2>&1"'}`,
  which returns at once, then poll the log. Kill strays via
  `Get-CimInstance Win32_Process | Where CommandLine -match '<script>'`.
- MCP is the ONLY sanctioned channel here — never ssh/scp to this box. If an MCP
  call fails with a connection/timeout error, STOP and tell the user.

## The SNV PC is the local-model machine (not dev2)

Local ML models run HERE, not on any other box. Established venvs under
`C:\ProgramData\SongPlayer\cache\tools\`: `lyrics_venv`, `mtl_aligner_venv`, plus
an `hf_models` HuggingFace cache (the old whisperx, parakeet, vibevoice, crisper and
ctc venvs were deleted 5.11.2026, #286). When a task needs a local model, inspect those first and mirror a proven
torch/CUDA build rather than starting from zero — and never propose moving this
project's model work to another machine. A deploy ends every program that runs from
`cache\tools`, an evaluation you started by hand too: start long ones when no deploy is due.

Also here: system python `C:\Program Files\Python312\python.exe` (3.12.10),
eval fixtures at `C:\ProgramData\SongPlayer\eval-cache\`, eval scaffolding at
`C:\ProgramData\SongPlayer\eval-run\`, API keys in the `settings` table of
`C:\ProgramData\SongPlayer\songplayer.db`.

## Subprocess priority — never saturate the machine

The Windows machine running Resolume + SongPlayer is the LIVE event PC.
Demucs, Gemini processing, and heavy subprocess work cause hardware overload and
reboots (2026-04-21 incident). Always use `BELOW_NORMAL` priority for background
subprocesses. Leave headroom for Resolume.

## OBS — retired (SNV 22.12.2026, PP 30.12.2026)

No start script starts it on either PC. Should one run anyway:

NEVER `taskkill /F` OBS. Doing so causes a "restore dialog" on next start that
gets stuck. Use OBS's graceful shutdown only. If OBS is unresponsive and needs
a restart, inform the user.

## SongPlayer — graceful shutdown only

Never `taskkill /F /IM MediaPlayer.exe` (the app's exe since #361, `SongPlayer.exe`
before) without explicit user approval. Force-
killing SongPlayer can send the wall dark mid-event. A killed one comes back by
itself after 2 s (`.claude/rules/restart.md`); to keep it down, end
`sp-keeper.exe` first or use tray Exit.

Exception: when user has explicitly stated win-resolume is dedicated for dev
(no event running), restart-class actions can proceed without per-call approval.
Force-kill and machine reboot still always require approval.

## Resolume Arena — quit, crash and relaunch (2026-09-27/28)

- **Crash cause (7.27.1).** Arena 7.27.1 aborted about daily (`ucrtbase` 0xc0000409, fast-fail 7): an uncaught C++ exception in `WireLib.dll`, with an identical stack in 5 minidumps. It was upgraded to **7.28.0 rev 24303** on 27.9. The backup is `C:\Users\Resolume\ArenaBackup-20260927-pre-7.28.0` (#217).
- **Graceful quit.** Post `WM_CLOSE` to the main window titled `Resolume Arena - <composition>` (not the `Display` output windows), then click **Save & Quit** in the "Quit!" dialog.
  - 7.27.1 then crashed in teardown (BugSplat "Crash Report": close it with `WM_CLOSE`, never send).
  - 7.28.0 can hang in "Clean up Compositon". Once `Bridge.avc` is saved, kill it and run `SP-ArenaLaunch`.
- **After a relaunch:**
  - Arena's REST answers before its composition loads, and every param gets a new id. SongPlayer handles this (see `.claude/rules/resolume-driver.md`).
  - An Arena launch triggers Process Lasso's gaming mode, which once flipped the power plan to Balanced. camera-box fixed prolasso.ini, but tell camera-box the relaunch time.
- **DMX/ArtNet** is bound to `Localhost`. The old `ethernet_32775` adapter does not exist and made Arena retry every 1.5 s.
- **Screenshots.** MCP `Snapshot` shows the black output monitors. For the UI, use a PowerShell `CopyFromScreen` of the region (0,0 is the 3840×2160 UI screen), served via a fresh temp dir + `python -m http.server --bind 10.77.9.26`.

## Resolume Arena — overnight hang pattern

Resolume Arena on win-resolume frequently becomes unresponsive after a night of
CI activity. The window still paints but the REST server at
`http://127.0.0.1:8090/api/v1/composition` returns "connection refused".

When user reports "no lyrics on Resolume" / "no title" in the morning:
1. Check Arena REST FIRST: `Invoke-WebRequest http://127.0.0.1:8090/api/v1/composition -UseBasicParsing -TimeoutSec 3`
2. Check process: `Get-Process Arena | Format-List Name, Id, Responding`
3. If `Responding=False` or REST is down (connect refused / timeout with a
   live listener on 8090) — Arena's REST is hung.
4. Owner directive 2026-09-14: in a window where Claude is allowed to work,
   a hung Arena MAY be killed without asking (`Stop-Process -Name Arena -Force`
   via MCP). A hotkey script normally relaunches it — wait ~30 s and check
   `Get-Process Arena` before starting it yourself (`Start-Process
   'C:\Program Files\Resolume Arena*\Arena.exe'`). Never a second instance.
   Root cause of the hang: #157 (light polling).
5. After Arena restart, SongPlayer clip mapping refreshes automatically —
   confirm `/api/v1/product` answers and the `no Resolume subtitle clips found`
   warnings stop before re-running E2E.

**How SongPlayer polls Arena now (#157, v0.50.0-dev.2+):** the driver no longer
pulls the ~14 MB `/composition` every 10 s (that saturated Arena's single-thread
REST and caused the hang above). It probes the LIGHT `GET /api/v1/product` every
~10 s (±2 s jitter) for liveness, and does the full `/composition` clip-map
refresh only on start, on a `RefreshMapping` command, on a 5-min TTL, and once
when the circuit breaker closes. Measure the effect on the box via
`GET /api/v1/resolume/health`: each host snapshot now carries
`product_latency_ms` (last `/product` round-trip — expect low ms when Arena is
healthy, rising/`null` when its REST is saturating) and `last_full_refresh_ts`
(when the heavy fetch last succeeded — should tick roughly every 5 min, not
every 10 s). `consecutive_failures`/`circuit_breaker_open` now trip on the light
probe, so a wedged REST is detected without adding load.

Arena can also be GONE (no process at all, no crash event, 20.9.2026): the
AutoHotkey relaunch script only fires after a kill, not after a self-exit —
launch it yourself via the MCP `App` tool (`C:\Program Files\Resolume
Arena\Arena.exe`), poll `/api/v1/product` (≈8 s), then read
`/api/v1/resolume/health` on SongPlayer (`clips_by_token` non-zero) before
re-running the E2E job.

**NTFS stale metadata trap:** `Get-ChildItem` shows a log file that a running
process holds open with a FROZEN size/LastWriteTime (the directory entry is
updated only on close). `songplayer.<date>.log` looked dead for 6 h after a
restart; `Get-Content -Tail` / `Select-String` refreshes it. Never conclude
"the process is not logging" from a listing — read the file.

When E2E CI cancels mid-step: default first hypothesis is Resolume Arena stuck.
Diagnose with `Get-Process Arena | Format-List Responding` and
`curl 127.0.0.1:8090` before assuming SongPlayer code bug. Fix Resolume, then
re-run CI.

## CI deploy monitoring — runner health

When `Deploy to songs-snv` stays `queued` for >2 minutes:
1. `ping 10.77.9.26` — is the machine up?
2. `gh api repos/zbynekdrlik/songplayer/actions/runners` — is the runner online?
3. If ping fails or runner offline: tell user IMMEDIATELY. Do NOT wait silently.

Self-hosted runners pick up queued jobs within seconds when online. >2 min
queued = machine powered off or runner service stopped.

## CI cancel policy — event window only

In this repo, during **active live-wall events** (user has explicitly said an
event is running), cancel remaining CI jobs the moment `Deploy to songs-snv`
reports `success`:
```bash
gh run cancel <run_id>
```

Do NOT auto-cancel outside event windows. When there is no live wall running,
let the full pipeline (E2E, 30-min snapshot) complete — the data is useful.

**Event status is user-authoritative.** NEVER infer "event in progress" from
the program scene (`sp-live`, `sp-fast`, etc.), playlist activity, or wall
traffic. The user's explicit statement is the only signal.

## CI polling — short intervals

Never `sleep 1800` or `sleep 2400` as a single blocking wait for CI. Use a
Monitor or background poll that wakes every 60-300s and catches BOTH success
AND failure states. A failure at minute 5 must surface in minutes, not 40.

## Windows installs — irm | iex pattern

Use the one-line PowerShell installer pattern for setting up services:
```powershell
irm https://raw.githubusercontent.com/owner/repo/branch/scripts/install.ps1 | iex
```
Create an `install.ps1` in the repo that handles download, config, scheduled
task, firewall, and verification. Not manual multi-step commands.

## Dialogs hidden behind Arena's output windows — drive them with UI Automation

Arena's fullscreen "Display" windows cover monitors 2-4, so a Qt dialog that
opens there (OBS "Crash Detected" / Safe Mode prompt, 2026-09-12) is
invisible to `Snapshot` and `FocusWindow` fails. Do not click blind — from
the MCP `Shell`, read and press its buttons by name (never pick OBS Safe
Mode: it disables NDI and obs-websocket):

```powershell
Add-Type -AssemblyName UIAutomationClient; Add-Type -AssemblyName UIAutomationTypes
$root = [System.Windows.Automation.AutomationElement]::FromHandle([IntPtr]<hwnd from the Snapshot window list>)
$c = New-Object System.Windows.Automation.PropertyCondition([System.Windows.Automation.AutomationElement]::NameProperty, 'Run in Normal Mode')
$root.FindFirst([System.Windows.Automation.TreeScope]::Descendants, $c).GetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern).Invoke()
```

List buttons/text first (`ControlType.Button` / `.Text` with `FindAll`) when the
labels are unknown. Launch GUI apps that need a working directory via
`Invoke-CimMethod Win32_Process Create -Arguments @{CommandLine=…; CurrentDirectory=…}`
(OBS needs `bin\64bit`); the MCP `Shell` sometimes returns "(no output)" for
longer commands — redirect to a log file and read that instead.

## MCP `Shell` / `App` gotchas (box test 8, 21.9.2026)

- **A `Shell` call that runs > ~25 s is killed with "Command timed out after
  28s" and NO partial output.** `Get-CimInstance Win32_Process` (10+ s),
  `Start-Process` + a long `Start-Sleep`, and a TCP peer lookup per connection
  all blew it. Keep every call to ONE thing; put multi-step probes in a `.ps1`
  under `C:\ProgramData\SongPlayer\cache\tools\` (`FileWrite`, then
  `powershell -NoProfile -ExecutionPolicy Bypass -File …`). Existing probes
  there: `threads.ps1` (per-thread CPU/priority/state of a PID),
  `timerres.ps1` (timer resolution + PowerThrottling + window visibility),
  `hold_cuda.py` / `hold_mem.py` / `hold_cpu.py` (controlled load children).
- **A child launched from the MCP `Shell` (`Start-Process`) is CPU-THROTTLED to
  ~0.4 core** (it inherits the MCP server's job object) — `hold_cpu.py` with 3
  spinning threads measured 0.38 core, threads in `Ready`. A load experiment
  that needs real CPU must be launched via a scheduled task, never from the MCP
  shell. Memory-only / CUDA-context-only holds are unaffected.
- **Arena relaunched through the MCP `App` tool inherits `BelowNormal`
  priority class** (pid 20176 on 20.9. ran at BelowNormal for 22 h). After any
  MCP relaunch: `(Get-Process Arena).PriorityClass` → set `'Normal'` at runtime
  (`$p.PriorityClass = 'Normal'`, no restart).
- `ProcessThread.IdealProcessor` is WRITE-ONLY in PowerShell — reading it throws
  per thread and empties the row set; use `BasePriority`/`CurrentPriority`/
  `ThreadState`/`WaitReason` only.
- **Windows PowerShell 5.1 hands a top-level JSON ARRAY from `Invoke-RestMethod`
  down the pipeline as ONE object** (#251, 16.10.2026). So
  `Invoke-RestMethod …/ndi/health | Where-Object { $_.transport -eq 'Playing' }`
  passes the whole array, and EVERY playlist reads as "playing". That false
  finding was posted to the owner and retracted (#251 comment 6215383194).
  Enumerate first, `(Invoke-RestMethod $u) | ForEach-Object { $_ } | Where-Object …`,
  or `$r = Invoke-RestMethod $u; $r.Where({ $_.transport -eq 'Playing' })`.
  Cross-check any surprising state against the SongPlayer log's per-playlist
  `ndi: heartbeat … state=` lines.
- Per-process page faults, the box-wide demand-zero rate and interrupts are the
  first counters to read when "everything is slow but the CPU is idle":
  `Get-Counter '\Process(*)\Page Faults/sec','\Memory\Demand Zero Faults/sec','\Processor(_Total)\Interrupts/sec' -SampleInterval 2 -MaxSamples 2`.

## win-resolume is always free when user prompts

When the user gives a new prompt, win-resolume is ALWAYS free. Never defer
interactive work citing "wall idle window" or "event might be in progress".
If the user wanted to stop, they would stop Claude. CI uses the machine without
an idle check; Claude during active prompts can too.

## Box verification via MCP (no ssh) — gotchas (#186)

- **`mcp__win-resolume__Shell` STRIPS PowerShell `$` variables** (a shell layer
  pre-expands `$_`, `$f`, … to empty). `ForEach-Object { $_.Line }` fails with
  "term '.Line' is not recognized"; `Write-Output ('x=' + $f.Name)` fails with
  "value expression following '+'". Write PowerShell with NO `$` vars: use
  `Select-Object -ExpandProperty Line` (not `ForEach-Object {$_...}`), and to
  filter a log by time embed the timestamp IN the `Select-String -Pattern` regex
  (`'2026-09-17T(21:59|22:00).*<msg>'`) instead of `Where-Object {$_.Line -gt …}`.
  For anything non-trivial, `FileWrite` a `.ps1` to the box then `Shell` it.
- **There is NO `GET /api/v1/playback/{id}`** — the playback routes are POST-only
  (`/play`,`/pause`,`/skip`,`/previous`,`/mode`) + `GET …/preview.jpg`. To prove
  a pipeline keeps advancing (e.g. #186 no-reload), read
  `GET /api/v1/ndi/health`: `frames_submitted_total` is MONOTONIC and stalls/
  resets on a decoder reopen, `observed_fps` dips on a dropout. Pair it with a log
  grep for the absence of the reopen message and the presence of the feature's
  own `info!` lines. curl to the box HTTP API (`http://10.77.9.26:8920/...`) is
  the sanctioned read path (the post-deploy suite uses the same), not ssh.

## Arena REST: switching a clip's NDI source (#221, 29.9.2026)

The wall's clips were repointed from `RESOLUME-SNV (cg-obs)` to `RESOLUME-SNV (SP-program)` over REST (#221 comment 5890254194). Three traps cost a dark wall for 16 s and a zoomed picture:

- **Percent-encode the source URI.** `POST /api/v1/composition/clips/by-id/<id>/open` takes a text/plain body `source:///video/RESOLUME-SNV%20%28SP-program%29`. The unencoded form (with a space and parentheses) answers HTTP 200 and changes NOTHING. For a batch, use `POST /api/v1/composition/clips/open` with `[{"target": "/composition/clips/by-id/<id>", "source": "<uri>"}]` (HTTP 204). `GET /api/v1/sources` lists the idstrings. Names, effects and params are kept.
- **Opening a source into a CONNECTED clip DISCONNECTS it** — the layer goes dark on the wall. Record which clips are connected first, then `POST /api/v1/composition/layers/<l>/clips/<c>/connect` for each of them straight after the open.
- **`resize: Original` draws the source in native pixels.** A new source with a different resolution zooms the picture (on 29.9 SP-program still carried the song's 2560×1440 against cg-obs's 1920×1080; since #223, release 0.70.0, SP-program is always 1920×1080, so this bites only a source of another size, e.g. the 3840×2160 `SP-program-MAX`). Put the clip's pre-switch size back: `PUT /api/v1/composition/clips/by-id/<id>` `{"video":{"width":{"value":1920},"height":{"value":1080}}}`.

Save the composition first (`GET /api/v1/composition` > file) so the rollback is exact.

- **A REST change lives only in Arena's MEMORY until the composition is saved (#221, 30.9.2026).** The 29.9 switch was never saved, so a Save & Quit + relaunch at 15:19Z brought back the file's cg-obs sources and the wall silently ran on cg OBS for a day. End EVERY Arena change with `POST /api/v1/composition/save` (Arena 7.28 REST, no body = the current file, 204 after ~4.6 s for the 36 MB `Bridge.avc`). Then check the file: its mtime, plus `Select-String -SimpleMatch 'SP-program'` count > 0. Back the `.avc` up to `C:\ProgramData\SongPlayer\backup\` first. The GUI path does not work over MCP: Arena will not take the foreground (SetForegroundWindow is refused even after an Alt press, and Ctrl+S never reached it), and the MCP screenshot of the desktop is black. (13.10.2026, Arena 7.27.1: `FocusWindow` by handle + `Click` DO work and `AnnotatedSnapshot` shows the primary — see the outputs section below.)

## Arena: moving clips in EVERY deck to a new source (#221/#223, 5.10.2026)

The REST deck-by-deck run failed. The safe path is an offline edit of the saved `.avc` plus a relaunch. Scripts are in `C:\ProgramData\SongPlayer\ops\223\`.

- **Identify a clip's source exactly.** In REST it is the first line of `clip.video.description` (`RESOLUME-SNV (cg-obs)\nNDI · 1920x1080 …`, or `SP-program-MAX`). In the `.avc` it is the clip's `<PrimarySource><VideoSource type="NDIVideoSource"><NDIVideoInfo sourceName="…"/>` (or `type="SpoutVideoSource"><SpoutInfo serverName="…"/>`).
  - NEVER match a name anywhere in the clip's video JSON. That hit clips by an effect's option list.
- **REST deck switching is not a batch tool.**
  - `POST /decks/by-id/<id>/select` lags. The deck's `selected` flag and the layers' clip ids update seconds apart: a first load takes ~18 s, a loaded deck ~1 s. Until then, `clips/by-id` of the new deck answers 404.
  - A select re-ids params, so SongPlayer's map goes stale and refreshes (expected 404 WARNs).
  - A save attempted during that churn answered **412**, and nothing was written.
- **Offline edit (`avc_to_max.py`).**
  - Write a COPY of `Bridge.avc`, replacing each matched clip's `VideoSource` with the exact form Arena itself saved for that source type.
  - Set Width/Height `default` to the new source size and keep the clip's own `value`. A value still equal to the NDI 640×480 placeholder default means "follow the live 1920×1080 source".
  - A clip named after its source (default = value = the source name) gets the new name, as Arena does on an open.
  - Prove the diff with `avc_diff.py`: everything outside the matched clips must be byte-identical, and both files must parse as XML.
- **Swap.**
  - Snapshot `/composition` first, to know which clips are live.
  - `Stop-Process Arena -Force` (no save), back up the live `.avc`, copy in the new one and check its hash, then `Start-ScheduledTask SP-ArenaLaunch`.
- **Arena does NOT reconnect clips after a relaunch.** Only Blank/BG layers came back live. Reconnect every clip that was live in the pre-kill snapshot (`reconnect.py`), or the wall shows no SongPlayer video.
- **Full `/composition` read (~15 MB):** PowerShell `Invoke-WebRequest` failed with "connection forcibly closed". Python `urllib` reads it in 0.4 s.
- **Wall check from session 0:** the scheduled task `SP-WallShot` (interactive) runs `shot.ps1` and grabs the output displays to `shots\wall_after.png`. `wallmean.ps1` gives the video area's brightness: 0 = pure black.
- **A black Spout clip:** re-triggering (`/connect`) does not bring the picture back. Re-open the source (`/open source:///video/SP-program-MAX`), then PUT the size back to 1920×1080 (#223 comment 5996266548).

## The GPU's clocks (#317, 19.12.2026)

SongPlayer holds the NVIDIA GPU's clocks fixed while anything plays and frees
them ten minutes after (`video-decode.md`, "The GPU's clocks are held"), only
where `gpu_clocks_hold` is `true` (stored on SNV; off by default, so off on
PP until it is measured there). So on SNV steady clocks (about 1785 MHz
graphics, 9501 MHz memory) are right.

- **What SongPlayer says:** `GET /api/v1/status` → `gpu_clocks` (`state`,
  `error`, `running_*` = what the card runs at). `throttled` = the card holds
  itself under the clock (power, heat): left alone; `moved` = another program
  freed them: set again 1 min doubling to 1 h.
- **What the card does:** `nvidia-smi
  --query-gpu=clocks.gr,clocks.mem,pstate,power.draw --format=csv -l 1`. No
  command shows the locked range itself.
- **Free them by hand** (an elevated prompt): `nvidia-smi -rgc` (graphics) and
  `nvidia-smi -rmc` (memory). While something plays SongPlayer sets them again
  (the first time a minute after it set them), so switch it off first: Nastavenia → Video, or `PATCH
  /api/v1/settings {"gpu_clocks_hold": "false"}` (it frees them itself within
  ~6 s). A reboot frees them too.
- **Fix them by hand** (an A/B with the switch off): `nvidia-smi -lgc
  1800,1800` and `nvidia-smi -lmc 9501,9501`.
- They are set by a helper process, `sp-audio-host.exe --gpu-clocks` (a second
  one beside the ASIO host's), only while the switch is on. SongPlayer killed =
  the helper frees them and ends. A deploy ends both by name, so they can stay
  fixed until the next start plays, or ten minutes after it: harmless, +12 W.
- **No NVML in SongPlayer** (a driver reset crashed it): `tasklist /m nvml.dll`
  must not list `MediaPlayer.exe`.

## Arena outputs, the wall's displays and Arena's own frames (#243/#259, 13.10.2026)

**Owner's rule first (#259 comment 6142937258):** the operator re-cables and re-arranges displays and Resolume outputs at will. Never script a fixed display / Surround / preset / port order, never "restore" a layout in a loop, and a deploy to PP must change nothing on its displays. Everything below is a manual, one-off procedure or a read-only measurement.

- **GUI over MCP works on Arena 7.27.1 now:** `mcp__win-resolume__FocusWindow` (by handle) + `Click` reach Arena's menus. A modal "Software Update" dialog swallows all keys: dismiss it with "Remind me later" (install nothing). `Ctrl+S` did not save on 7.27.1 and the REST `composition/save` of the section above is a 7.28 route: save via the menu Composition → Save, then check the `.avc` mtime.
- **Clip source by REST:** `POST …/clips/by-id/<id>/open` body `source:///video/SP-program-MAX` (the Spout sender NAME) works; the idstring form `SPOUT_SP-program-MAX` answers 412. `POST /api/v1/composition/layers/<n>/clear` stops a layer's clip (disconnects it) and keeps its media.
- **When a display Arena outputs to vanishes** (screens off, a reboot with the screens off, a Surround change), Arena drops its output window and the Advanced Output screen falls back to `Virtual Output (800x600)`; it does NOT re-open the output when the display returns. Opening Output → Advanced… re-creates the output window (Save & Close keeps it). The dialog (and windows Windows moved) can open ON the wall: move it with `SetWindowPos` to the primary before clicking. `Ctrl+Shift+D` does nothing on 7.27.1. Arena's Advanced Output devices on SNV: Display 1 (the span), Display 2 (VDD), NDI, Spout, Virtual Output, DeckLink SDI 1–8 (SNV has a DeckLink card).
- **Arena's output config on disk:** `Documents\Resolume Arena\Preferences\AdvancedOutput.xml` (`presetFile=`), `SimpleOutput.xml` (`advancedModeEnabled`), presets in `Presets\Advanced Output\*.xml` (`<OutputDeviceDisplay deviceId="\Registry\Machine\…\Video\{GUID}\000N" width= height=>` = Windows' `DISPLAY_DEVICE.DeviceKey`). SNV today: `snv surround 7680` (one screen on the 7680×1080 span); `snv 3 ultravide` (three separate 2560×1080 screens) is UNUSABLE — the three outputs are not in sync (owner).
- **NVIDIA Surround on SNV (GeForce RTX 3070 Ti):** NVAPI works (`diag\wall-bridge\nvapi_grid_read.py` read-only; `nvapi_grid_cycle.py` dissolve + re-form, 4.6 s each). Enabling Surround (Control Panel or NVAPI) DETACHES the primary VDD within ~1 min and moves OBS / Arena windows onto the wall; `DisplaySwitch.exe /extend` brings back Windows' saved layout (VDD primary at 0,0, span at x 3840). The Control Panel's Surround dialog showed "Display connection error" and offered only 11520×2160 @ 30 Hz (two screens hang on DisplayPort adapters).
- **A wall screen black while NVAPI reads it `active` (SNV 20.10.2026):** after reboots and an NVIDIA driver reinstall, the DP→HDMI adapter in front of the left screen (`0x80061086`) kept hot-plug high and sent nothing. The owner's power cycle of the screen changed nothing at the PC. The colour data was identical on all three outputs (RGB, full, 8 bpc; `diag\wall-bridge\nvapi_color.py` reads and sets it per display). The fix was re-seating the adapter at the PC: the span stayed formed. On driver 617.42, NVAPI reports the span as ONE 1×1 grid of `0x80061088` (7680×1080), not 1×3. Setting the 13.10 pinned 1×3 grid (`nvapi_grid_reform.py`) answered -1 and dropped the span to one display; `DisplaySwitch /extend` did not help, a reboot restored it. Never set a pinned grid on this driver.
- **NVIDIA driver profiles on SNV (read with NVIDIA Profile Inspector 3.0.2.1 in `diag\npi\app`, `-exportCustomized`; merge-import a `.nip` with `-silentImport -mergeImport`):**
  - Sunshine's `nvprefs` sets the GLOBAL "Vulkan/OpenGL present method" (`0x20D690F8`) to 1 (layered on DXGI) at every start, with its undo file in `C:\ProgramData\Sunshine\nvprefs_undo.json`.
  - The Base profile also holds Ultra Low Latency = Ultra, max pre-rendered frames 1 and max-performance power, of unknown origin.
  - Arena presents through its own DXGI swapchains (`d3d12.dll` loaded), so the GL present method changes nothing for it (#251 step 7).
  - Change a GPU driver only with a reboot right after it: a live swap left Arena stuck in teardown.
- **Repair-installing Arena:** a silent Inno setup aborts with exit 5 while Arena's crash reporter `BugSplatMonitor.exe` runs (RestartManager cannot close it). Stop it along with Arena (`diag\wall-bridge\arena_install.ps1`). Pass `/DIR=` explicitly, or setup installs into the folder the uninstall entry names. A side install (`C:\Program Files\Resolume Arena 7.27.1`) takes over the uninstall entry, the shortcuts and the `.avc` association until the main version is repair-installed.
- **Measuring Arena's OWN frames (no screen capture):** switch on Output → Texture sharing (Spout) (sender `Arena - Composition`, 2580×360); `diag\wall-bridge\arena_vs_sp.py <s>` reads it next to `SP-program-MAX` (when Arena shows each new picture after our send) and `phase_sweep_arena.py <log> <s> <restore> <phase>…` PATCHes `program_max_vblank_phase_ms` and counts Arena's 1- and 3-frame pictures per phase. Run them with `Start-Process … -WindowStyle Hidden` (an MCP `Shell` call is cut at ~30 s). Switch the Spout output off again when done (it is the operator's Resolume setting).

## PP site — resolume-pp (#229 phase 0, 6.10.2026)

SongPlayer's second node, in Poprad. Wired like SNV: SongPlayer is the program, the
Arena "bridge" takes `SP-program-MAX`. No OBS runs there since 30.12.2026 (#446).

- **Volume (#447):** the level difference to the desk is set in dsg (`gains.toml`, `songplayer-pp`
  -11 dB, dasio's), not in SongPlayer: its main output stays at 0 dB and the playlists only say how
  loud they are to each other. The whole louder or quieter = the number in dsg, asked through
  dcontroller. SNV has no such offset.

- **Reach it:**
  - The MCP server `win-resolume-pp`, from `.mcp.json`. When the session did not
    load its tools, call it over JSON-RPC with a small client that reads
    `.mcp.json`; never print the key.
  - From SNV / dev1 the PP LAN 10.77.8.x is NATed as 10.76.8.x, e.g. the Companion
    `10.76.8.205:8000`.
  - Never print a process command line on the box: RemoteOS's own carries its
    auth key.
- **Machine:**
  - Windows 11 IoT Enterprise LTSC 24H2, RTX 3070 Ti Laptop GPU.
  - Arena "Bridge PP": `Arena-Bridge.exe` as user `bridge`, REST 8090, Arena 7.22.
    The composition is 1792×384, deck "Poprad", file
    `C:\Users\bridge\Documents\Resolume Arena\Compositions\Bridge PP.avc`.
  - Arena "Songs PP": `Arena.exe`, REST 8100. Leave it alone.
  - OBS 32 is installed but not started: `app3_run := 0` in `NL_STARTUP.ahk`.
- **PP's AHK safe loop (`NL_STARTUP.ahk`) relaunches Arena-Bridge and Arena
  one second after either is gone.**
  - Alt+Q pauses the loop and kills nothing; Alt+L resumes it and starts whatever
    is missing. Send them with the MCP `Shortcut` tool.
  - Never print the `.ahk` file: it holds a credential. Read it with those lines
    masked.
- **No VP9 / AV1 decoder out of the box.** LTSC ships without the Video
  Extensions, so Media Foundation fails every YouTube file ("No suitable
  transform") and a playlist on program skips about 6 songs a second (#229
  comment 6026302395). Install from the Store with `winget install --id
  9N4D0MSMP0PT --source msstore` (VP9) and `--id 9MVZQVXJBQ9V` (AV1), adding
  `--accept-package-agreements --accept-source-agreements --silent`. These are the
  same versions SNV runs. Check with `POST /api/v1/diag/decode-bench`.
- **Arena 7.22 has no REST save.** `POST /composition/save` answers 403, and
  Ctrl+S sent with `Shortcut` saved nothing. What works: `FocusWindow` "Resolume
  Arena - Bridge PP", then click the Composition menu (150,50) and Save (140,223).
  Coordinates are at 2560×1600. Unlike SNV, MCP input reaches the foreground here.
  Check the `.avc` afterwards: its mtime, and a `Select-String` count of the new
  clips.
- **Text Block clips over REST** (the `#sp-title` / `#sp-subssk` set):
  - Create one with `POST /composition/layers/<l>/clips/<c>/open`, text/plain
    body `source:///video/Text%20Block` (the name percent-encoded).
  - Name it with `PUT /composition/clips/by-id/<id>`
    `{"name":{"value":"#sp-subssk"}}`.
  - Set every source param with `PUT /parameter/by-id/<id>` from
    `clip.video.sourceparams`. Set Font first: the Style choices depend on it.
  - `Size` cannot go below 0.5. For smaller text, use the source `Scale`. It
    scales about the block centre, so a right-aligned text moves inwards.
  - Positive `Position Y` moves the text down.
  - The driver only writes text and opacity. The operator's column trigger
    connects the clips, so put them in every column that carries the MAX picture.
  - PP layout: L11 `#sp-title` (Advent Pro SemiBold, Size 0.5, Scale 0.6, right +
    top, Position X -25) and L12 `#sp-subssk` (Advent Pro Expanded ExtraBold, Size
    0.6, centre + bottom, line width 1040, Position Y -40), in columns 2, 3, 4 and
    16.
  - The video frame's inside is about x 338–1442, y 15–358. The bottom corners of
    the composition are empty.
  - PP has no Yu Mincho, SNV's title font.
- **Companion (10.77.8.205, Companion 5.0.6, obs-studio module 3.13.1):**
  - Export with `GET /int/export/full?format=json`, or one page with
    `/int/export/page/<n>?format=json`.
  - Import a page in Import / Export: set the file input (Playwright
    `setInputFiles`), choose the destination page, keep "Link to <connection>",
    then "Replace page N".
  - Press a button with `POST /api/location/<page>/<row>/<col>/press`.
  - Page 13's keys use the `songplayer-simple` module (SongPlayer's HTTP API,
    one `cut {source}` each; companion-updater issue 99); the old `cg_obs`
    connection to the :4456 facade is disabled, and the facade is deleted
    (#410).
- **RemoteOS shell output must be ASCII.** A Python script printing UTF-8 under
  `PYTHONIOENCODING=utf-8` came back as "(no output)". Use
  `sys.stdout.reconfigure(encoding="ascii", errors="backslashreplace")`.
- **Genlock at PP reads UNLOCKED, "clock not ok (NTP-only)", by design (#229
  comment 6054631677).** This is not a SongPlayer fault.
  - dantesync at PP (`http://resolume-pp.lan:8898/status`, read-only) runs
    `mode NTP-only`, `is_locked=false`, `gm_source_ip=none`, with its NTP
    healthy. It has never seen a Dante PTP leader on PP's segment.
  - DVS alone cannot lead: as the only Dante device it would elect itself
    from the very PC clock dantesync disciplines.
  - A lock needs a HARDWARE Dante device on the PP rig LAN (a console card or
    a Dante interface, as the AIC128-D is at SNV). That is an owner / venue
    fact, asked by camera-box on camera-box #1361.
  - Until then every PP output reads UNLOCKED. Do not chase it in SongPlayer;
    check `:8898/status` first.

## Dante NIC on win-resolume (#240, 9.10.2026)

DVS (`resolume-snv`) runs on its own USB NIC, alias **`Dante`**, static
10.77.7.21/24 in the FOH Dante segment (no gateway, no DNS, NetBIOS off,
only IPv4 + QoS + Npcap bound, metric 900; `Ethernet` metric 10). Before
#240 DVS sat on `Ethernet` and its audio reached the Yamaha card's primary
(10.77.7.104) through the MikroTik router → late packets at the card's
250 µs latency → pops at FOH.

- **Routing:** `10.77.7.0/24 via 10.77.8.1 on Ethernet` keeps every app's
  FOH-subnet traffic (VBAN to lv1) on the main NIC;
  `10.77.7.104/32 on-link on Dante` sends only the card's traffic over the
  Dante NIC. DVS's sockets bound to 10.77.7.21 use the Dante NIC (strong
  host model).
- **Firewall:** profiles enabled with default inbound/outbound **Allow**;
  only Dante-NIC-scoped **Block** rules (group "SongPlayer Dante NIC": all
  TCP, and svchost / obs64 / Arena / RustDesk / SongPlayer / Python /
  dantesync). Original config: `C:\ProgramData\SongPlayer\ops\dante\fw-before.wfw`.
- **Gotcha — never use default Block + `DisabledInterfaceAliases`:** the
  exclusion did NOT exempt `Ethernet`'s outbound traffic. For ~5 min VBAN to
  FOH and lv1 silently stopped (`sendto` succeeds, WFP drops, `send_errors`
  stays 0). After ANY firewall change, prove the main NIC's OUTBOUND with a
  pktmon capture of VBAN (`pktmon filter add -t UDP -p 6980`), not only the
  API/MCP (inbound).
- **NDI** is pinned to the main NIC: `C:\ProgramData\NDI\ndi-config.v1.json`
  `adapters.allowed = ["10.77.9.26"]` (applies when OBS, Arena, SongPlayer
  restart). With an empty list NDI opens mDNS/SSDP sockets on every NIC.
  `ndi.rudp.send.enable = false` in the same file (#416, set by
  `scripts/setup-prod-pc.ps1`): over reliable UDP a starting receiver cost
  strih-snv 126 `CG-obs` frames in 10 starts, over TCP 0 in 10 (off / on /
  off / on, 23.12.2026). The sender alone decides, no receiver is touched.
  Arena's NDI outputs follow at Arena's next start. The file also holds
  encrypted remote connections: never print it whole.
- The USB NIC must stay in the same USB port: in another port Windows makes
  a new adapter instance (DHCP with a gateway) and none of this applies.
- Dante Controller on `Ethernet` still sees the card's secondary
  (10.77.9.230 = `video-clock.lan`, dantesync's clock) and warns of a subnet
  conflict; run it on the `Dante` interface to manage `resolume-snv`.
- Measuring a Dante sender: `~/.claude/work-products/songplayer/dante/`
  (`dante_tx_timing.py` reads each packet's media time, payload[1:5] seconds
  + payload[5:9] samples; `icmp_pair.py` compares a routed and a direct path).

## The SNV E2E needs the NewLevel deck and a running look (28.11.2026, release 0.101.0)

Arena's REST `/composition` lists only the SELECTED deck's clips. The wall gates read it:
- An operator deck with no `#sp-title` / `#sp-subs` / `#sp-subs-next` / `#sp-subssk` clips (e.g. "Vianočný koncert SL") fails the E2E at "zero #sp-title clips". It is not a SongPlayer fault.
- A freshly started Arena has no look running, so `post-deploy-wall-frames` fails at "no connected Arena clip receives SP-program-MAX".

Outside an event, run the gate like this:
1. Ask the owner before you change his deck.
2. Select NewLevel: `POST /api/v1/composition/decks/by-id/1681477814115/select`.
3. **Never press a Companion scene for a check** (owner through fohmixer, 29.12.2026: a scene is for the whole hall, `ytfast` lifts CG at FOH from -30 to -20 dB while people work there). The weekday scene `tyzden` already runs the clip `Yt music` (`SP-program-MAX`); check it with `GET /api/v1/wall` → `songplayer_clip.state` = `running`. The scene that is on: `GET http://10.77.9.25:8000/api/custom-variable/scena/value`. No clip running = ask fohmixer, do not press.
4. Rerun the failed job.
5. Select the operator's deck again once the main CI and the SNV gates are done.

An Arena that is not running = start it by hand (App launch), set it to Normal priority, report it.
Every dev push deploys and runs these gates. While the operator's deck is selected, a version-bump push only restarts SongPlayer and fails, so cancel that run.
