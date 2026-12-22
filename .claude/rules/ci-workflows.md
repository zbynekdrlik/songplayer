---
paths:
  - ".github/workflows/**"
  - ".cargo/mutants.toml"
  - "scripts/rig_lease_gate.py"
  - "scripts/tests/test_rig_lease_gate.py"
  - "scripts/rig_lease_hold.py"
  - "scripts/tests/test_rig_lease_hold.py"
  - "scripts/spout-quiesce.ps1"
  - "scripts/tests/test_spout_quiesce_workflows.py"
  - "scripts/tests/test_setup_prod_pc_workflows.py"
  - "scripts/runner-autostart.ps1"
  - "scripts/setup-runner.ps1"
  - "scripts/tests/test_runner_autostart.py"
  - "scripts/tests/runner-autostart.Tests.ps1"
  - "scripts/product-cutover.ps1"
  - "scripts/tests/product-cutover.Tests.ps1"
  - "scripts/tests/test_product_name.py"
  - "src-tauri/tauri.conf.json"
  - "src-tauri/Cargo.toml"
---

# CI workflows — self-hosted runner shell traps, mutation gate, event de-dup

## win-resolume self-hosted runner: bash + PowerShell shell traps

The `win-resolume` runner has **no `bash` on PATH** (`shell: bash` → "bash:
command not found") and GitHub's `bash` shell doesn't auto-find Git Bash there.
Two traps, both cost real debugging time (#149):

- **A custom `shell:` string is split on the FIRST SPACE, NOT quote-aware.** So
  `shell: '"C:\Program Files\Git\bin\bash.exe" …'` breaks — the runner takes
  `"C:\Program` as the executable and PATH-resolves garbage
  (`InvalidPath 'C:\Program Files\Python312\Scripts\"C:'`). Use the **8.3 short
  path with no spaces**:
  ```yaml
  shell: 'C:\PROGRA~1\Git\bin\bash.exe --noprofile --norc -eo pipefail {0}'
  ```
  Verified live: `Test-Path 'C:\PROGRA~1\Git\bin\bash.exe'` → True and
  awk/sed/grep/tr/date resolve under /usr/bin. (Depends on NTFS 8.3 name
  generation, which is on by default on the runner's C:.)
- **PowerShell reads `"$var:"` inside a double-quoted string as a
  drive/scope-qualified variable** (`InvalidVariableReferenceWithDrive`), so
  `"minute $m: …"` fails to PARSE the whole script. Delimit it: `"minute ${m}: …"`.

- **`shell: powershell` (Windows PowerShell 5.1) reads the step script as cp1252, so
  keep every code line ASCII** (26.9.2026, E2E job 108408085281). An em dash inside
  `"..."` decodes to bytes ending in 0x94, a curly quote PowerShell closes the string
  on (`A positional parameter cannot be found`). An accented literal in a here-string
  (`'odpojené'`) reaches the written spec as mojibake and silently never matches.
  Comments are fine. `scripts/check_workflow_ps_ascii.py` (run by the eval-checks
  pytest via `scripts/tests/test_check_workflow_ps_ascii.py`) fails CI on a violation.
- **Windows PowerShell 5.1 array traps** (release 0.71.0 review). (1)
  `Invoke-RestMethod` emits a JSON array as ONE pipeline object, so
  `Invoke-RestMethod … | Where-Object` sees the whole array once: store it in
  a variable and `foreach` over it. (2) A single `[pscustomobject]` has no
  `.Count` (it reads `$null`, fixed only in PowerShell 6+), so
  `($rows | Where-Object …).Count -gt 0` is FALSE for exactly one match: wrap
  every filter whose count you test in `@(…)`.
- **Relaunching SongPlayer after a kill: end the scheduled-task INSTANCE first**
  (`Stop-ScheduledTask -TaskName MediaPlayer` — `SongPlayer` before #361 —, then wait until the state is no longer
  `Running`). The task is `MultipleInstances=IgnoreNew`; after a bare
  `taskkill /F`, Task Scheduler can still report it Running, and `schtasks /run`
  then prints "currently running" and does nothing.

Run `actionlint` locally on any workflow you touch (`~/.local/bin/actionlint`,
config `.github/actionlint.yaml` declares the `resolume` runner label and PP's
`resolume-pp`, #229). Note: CI
has **no** actionlint gate, and a pre-existing SC2034 (`i` unused) in the
frontend-e2e mock-API wait loop makes actionlint exit 1 — that is not your diff.

## Every step that kills SongPlayer quiesces its Spout senders first (#243 follow-up)

A kill that lands while a SongPlayer thread holds one of Spout's locks
leaves it abandoned, and the receiver it is handed to (Arena) keeps Spout's
sender list for good (PP, 12.10.2026, deploy-pp 38239301748; `gpu-max.md`
"Spout locks handed over abandoned"). `Stop-ScheduledTask` ends the task's
process the same way as `taskkill /F`.

- `scripts/spout-quiesce.ps1` (ASCII; `& "$env:GITHUB_WORKSPACE\scripts\spout-quiesce.ps1"`):
  `POST /api/v1/program/spout/quiesce` (3 s), then `GET /api/v1/program`
  every 100 ms until `max.state` is `quiesced`, at most `$TimeoutSec` = 5 s.
  No read outlasts that deadline (review round 1 of the follow-up: the
  last 2 s read could end 2 s past it): each `-TimeoutSec` is the whole
  seconds left, at most 2, and none starts with under a second left
  (`-TimeoutSec` takes an int, and 0 means no limit). So the script takes
  at most ~8 s, as the workflow comments say. The quiesce holds 60 s from
  its last ask (`gpu-max.md`): a run cancelled between the ask and the
  kill leaves MAX dark at most that long, never until a restart.
  Best effort: a SongPlayer that is not running, does not answer, answers
  404 (a build before the route) or is not quiesced in time is reported
  with `Write-Host` and killed anyway. It never throws and never sets an
  exit code, so the step's `$ErrorActionPreference = "Continue"` and its
  own checks decide as before.
- It runs right before the first stop of each kill: ci.yml "Deploy
  SongPlayer" (before its `taskkill`), "Restart SongPlayer" (before its
  `Stop-ScheduledTask`, and again before the fallback's `taskkill` of the
  relaunched process), deploy-pp.yml "Stop SongPlayer" (before its
  `Stop-ScheduledTask`). deploy-pp's "Start SongPlayer" ends a task instance
  only when no SongPlayer process exists: nothing to quiesce there.
- A deploy-pp dispatch of a build older than the script checks out no
  `scripts/spout-quiesce.ps1`: the call writes a "not recognized" error
  line and the step (Continue) stops SongPlayer as before.
- #361: the script returns early only when neither `MediaPlayer` nor
  `SongPlayer` runs. deploy-pp calls the copy of THIS workflow's commit
  (`$env:GITHUB_WORKSPACE\wf\scripts\spout-quiesce.ps1`, the step "Check
  out the workflow's own box scripts", `ref: ${{ github.sha }}`, sparse):
  a dispatched rollback's tree has a quiesce that knows only
  `SongPlayer.exe` (or none at all).
- Guard: `scripts/tests/test_spout_quiesce_workflows.py` (Eval Checks
  pytest): in every PowerShell step that kills the app (`MediaPlayer.exe` or
  `SongPlayer.exe`, #361: both names are the app), each
  stop of SongPlayer has a quiesce call before it with no relaunch in
  between; no other workflow kills SongPlayer; the script's URL, bound
  (the per-read bound too) and never-fail shape. Each pattern reads ONE
  line, its parts in any order (`_line`, review round 1 widened them,
  pinned by a table test):
  - a kill: `taskkill` with `/IM SongPlayer…` (quoted or not, `/` or
    `-`, any flag order), or `Stop-Process` on a line naming SongPlayer
    (by name, or piped from `Get-Process`);
  - a stop: a kill, `Stop-ScheduledTask … SongPlayer`, or
    `schtasks /end … SongPlayer`;
  - a relaunch: `schtasks /run`, `Start-ScheduledTask` or `Start-Process`
    on a line naming SongPlayer.
  A new kill shape a step uses needs its pattern here first.

## The app is `MediaPlayer`: exe, installer, task; the deploys carry a box across (#361)

The owner renamed the product (9.12.2026); only what the operator sees
(#361 comment 7642890380): `src-tauri` bin + `default-run` + `productName`
`MediaPlayer` → `MediaPlayer.exe`, `MediaPlayer.pdb` (the artifact keeps the
name `songplayer-pdb`), `MediaPlayer_<v>_x64-setup.exe`,
`C:\Program Files\MediaPlayer`, the task `MediaPlayer`. Kept: the Tauri
identifier `media.newlevel.songplayer` (WebView2's data dir + the
single-instance key), `sp-audio-host.exe`, `C:\ProgramData\SongPlayer`, the
SP-* senders, the Dante device name, the port firewall rule `SongPlayer API`
(#410: the deploy removes `SongPlayer Remote`, the deleted facade's :4456
rule), the workflows' step names. Pinned by
`scripts/tests/test_product_name.py`.

- Tauri's NSIS installer keys its install dir and uninstall entry by
  `productName`: the MediaPlayer installer installs BESIDE an old
  SongPlayer install, never over it.
- Every deploy stop quiesces, then ends BOTH tasks and kills BOTH processes,
  one literal line per name (`taskkill /F /IM "MediaPlayer.exe"`,
  `taskkill /F /IM "SongPlayer.exe"`), never a wildcard (the old
  `-like "*ongPlayer*"` unregister is gone; the guard fails any `*…Player*`
  in a workflow), and waits for both. The E2E restart knows `MediaPlayer`
  only (the deploy job cut the box over).
- `scripts/product-cutover.ps1 -Product <MediaPlayer|SongPlayer> [-CopyTask]`
  (ASCII, functions + main guard, Pester `product-cutover.Tests.ps1` in the
  "Production PC setup" job + PSScriptAnalyzer), after the install, with
  the app stopped: the pure `Get-CutoverPlan` → `register_task` (only
  `-CopyTask`: a copy of the other name's task, its principal, triggers,
  settings, description and TaskPath kept, only the action moved to
  `C:\Program Files\<Product>\<Product>.exe`), `unregister_task` (the other
  name, exact), `copy_wer` (`LocalDumps\SongPlayer.exe` → `MediaPlayer.exe`,
  `crash-diagnostics.md`), `remove_install` (the other install's own
  `uninstall.exe /S _?=<dir>`, waited for, exit 0 and its exe gone, then
  that exact dir; never `C:\ProgramData`). Blockers stop every action: either
  app running, the product's exe missing, no task to copy, its task running
  another program, two tasks of one name. A second run plans nothing (the
  script re-reads and fails when anything is still planned).
- SNV (ci.yml "Configure auto-start and launch"), in this order (review
  of #361):
  1. no task is touched before MediaPlayer is installed: "Deploy
     SongPlayer" reads the installer's exit code (`-PassThru`) into the
     output `install_exit` and never fails on it; the launch step checks it
     and `Test-Path`s `MediaPlayer.exe`, and otherwise starts the app the
     box had (task `SongPlayer`, else `MediaPlayer`) and fails, no task
     changed (a task pointing at a missing exe stayed dark after a reboot);
  2. unregisters the exact names `MediaPlayer` and `SongPlayer` and
     registers `MediaPlayer` (`-Force`) with the old explicit settings,
     each error kept (`$taskErrors`), never thrown before the start;
  3. the cut-over (no `-CopyTask`) as a `ProcessStartInfo` child waited for
     at most 5 min, `Kill()` past it (a hung NSIS uninstaller);
  4. starts the task, then fails the step on a task error or a failed
     cut-over (never a dark box).
- PP (deploy-pp.yml): the product comes from the installer's file name
  (`<product>_<version>_x64-setup.exe`), so a dispatched rollback to a
  pre-rename build runs the cut-over the other way; the cut-over and the
  quiesce come from the workflow's own commit (`wf\scripts\…`, above);
  "Move PP to the installed product" sits between the install and the
  profile, and the profile step runs once the install worked
  (`if: ${{ !cancelled() && steps.install.outcome == 'success' }}`, the
  one `cancelled()` the deploy-pp guard allows), so a failed cut-over no
  longer skips it; the always() Start starts `MediaPlayer`, else
  `SongPlayer`.
- `-Plan` reads the box, prints the blockers and the steps a run would
  take, changes nothing, exits 0. Build (Windows) runs it on the runner
  ("Exercise the product cut-over on the runner (#361)"), then sends a
  throwaway task and WER key named `sp361-ci-<run>-<attempt>-old|new`
  through the real `Register-CutoverTask` (the copy's principal, settings,
  trigger and description compared with the source's),
  `Unregister-CutoverTask` and `Copy-CutoverWerKey` (a key with
  `DumpFolder` alone), and removes both by exact name in a `finally`.
- The WER values are read through `PSObject.Properties`
  (`Get-CutoverValue`): under `Set-StrictMode -Version Latest` a missing
  `DumpType` / `DumpCount` threw and `remove_install` never ran (review).
  A name in a PowerShell function is case-blind: a local `$plan` IS the
  switch `$Plan` (the -Plan lane's first cut assigned the plan into it).
- `setup-prod-pc.ps1` reads the SoundGrid user from the task `MediaPlayer`,
  else `SongPlayer` (the profile runs BEFORE the cut-over on the first
  deploy).
- **Never re-run a PRE-rename CI run's SNV deploy once MediaPlayer is on
  the box**: that run's own ci.yml stops only `SongPlayer.exe`, so it would
  install SongPlayer beside a running MediaPlayer (:8920, Spout, the Dante
  device). Push again instead. (PP is safe: deploy-pp runs main's
  workflow.)

## Every start after a stop applies the production PC profile first (#255 lane 2)

`scripts/setup-prod-pc.ps1` (`prod-environment.md`, "The setup script")
runs while SongPlayer is stopped, before every start (#346: it fetches
dstack's NIC standard from raw.githubusercontent.com at the pinned tag,
sha256-checked; unreachable = the step fails, SongPlayer still starts): ci.yml's "Apply the
production PC profile" step (between "Deploy SongPlayer" and "Configure
auto-start and launch"), ci.yml's E2E "Restart SongPlayer" (after its stop
and again in its fallback), deploy-pp.yml's own step (after the install,
before the `always()` start). Always a CHILD process (`powershell.exe
-NoProfile -NonInteractive -ExecutionPolicy Bypass -File …`): a throw in
it never ends the calling step, and a hang is bounded (the two own steps:
`timeout-minutes: 5`; the restart step, which has no bound: a
`ProcessStartInfo` with `UseShellExecute = $false` and `WaitForExit(300000)`,
then `Kill()`). A failed or hung run never keeps SongPlayer down: SNV's
launch step is `if: ${{ !cancelled() && steps.deploy.outcome == 'success' }}`
(a failed stop or install still skips it), PP's start is `always()`, the
restart step relaunches first and fails after. Guard:
`scripts/tests/test_setup_prod_pc_workflows.py` walks every PowerShell step
of a workflow in order with the Spout guard's stop / start vocabulary (a
step's plain `$Name = "literal"` variables put in, so `schtasks /run /tn
$TaskName` reads as a start; a stop of what is already stopped resets
nothing) and fails on a start after a stop with no run of the script in
between; it also proves the walk flags the workflows without the script.

## Every deploy delivers the runner's auto-start (#274)

A fix to a box's own setup needs a delivery path. `setup-runner.ps1`
returns at once on a box whose runner is configured, so the guarded
`start-runner.vbs` of 9.10.2026 (#223 follow-up) reached SNV only by hand:
PP kept the old vbs, its 5-minute task `GitHubActionsRunner` started a
listener each time (4 alive on 14.10.2026), and a duplicate took the 0.82.0
PP E2E, its job renewals were refused (`VssUnauthorizedException`, the
session was the first listener's) and it cancelled the job itself. GitHub
shows that as "cancelled", with nobody having clicked anything: read the
box's `C:\actions-runner\_diag\Runner_*.log` for `Send job cancellation
message to worker` before blaming a person.

- `scripts/runner-autostart.ps1` (ASCII, the `setup-prod-pc.ps1` layout:
  functions + a main guard, `exit` only as a file) is the ONE source of
  `start-runner.bat` and `start-runner.vbs`. It writes them when they differ
  (line ends do not count; a `::warning::` when the vbs changed), then ends
  every `Runner.Listener.exe` of the directory except the one running this
  job (an ancestor of its process; outside a job, the oldest), each through
  the `cmd.exe` that started it (`taskkill /T /F`), and fails when more
  than one is left.
- Both deploy jobs run it as a child process before anything stops
  SongPlayer: ci.yml's "Deliver the runner's auto-start" before "Deploy
  SongPlayer", deploy-pp.yml's after its box check, before "Stop
  SongPlayer". A non-zero exit fails the step with SongPlayer untouched.
- A dispatched OLDER build (a rollback, #251: PP back to 0.82.0 before an
  event) checks out a tree from before the script: deploy-pp's step then
  warns and exits 0 (`Test-Path` first), the auto-start left as the last
  deploy delivered it. It failed closed before, so no older build could
  reach PP (run 39010164786). Guard:
  `test_pps_deploy_skips_the_delivery_for_a_build_older_than_the_script`.
- `setup-runner.ps1` runs it through `Install-RunnerAutostart` (the file
  next to it, or fetched from `dev` under `irm | iex`) on a new install and
  on a configured box; it holds no copy of the files.
- Guards: `scripts/tests/test_runner_autostart.py` (the wiring, the vbs
  guard, ASCII) and `scripts/tests/runner-autostart.Tests.ps1` (Pester, in
  the "Production PC setup" job with PSScriptAnalyzer).
- Format `scripts/tests/*.py` with CI's pinned **ruff 0.5.7** (a venv:
  `pip install ruff==0.5.7`), never a newer local ruff: 0.16 joins wrapped
  asserts that 0.5.7 splits, and "Eval Checks" fails on the format check.

## Mutation gate (`.cargo/mutants.toml` + ci.yml `mutation-testing`)

- PR gate is diff-scoped + HARD-bounded to `timeout-minutes: 20` (mutation-testing.md).
- Running it locally on dev1 (#321): pass `--baseline skip` like CI. The unmutated
  baseline FAILS there on `dante_device::tests::dropping_a_running_device_stops_its_stack`
  (`ARC on UDP 4440: Address already in use`: another account on the shared box holds the
  port) and cargo-mutants then tests nothing. `git diff <base> -- crates > diff.patch`,
  `CARGO_BUILD_JOBS=2 cargo mutants -j 1 …` ONLY (#346: a parallel run — the old `-j 3` —
  froze the whole account at ~4 × 4 GiB rustc and airuleset killed it; the same
  `CARGO_BUILD_JOBS=2` for cargo test / clippy): 58 mutants in 39 min. Its log shows no
  progress when detached: count `<output>/mutants.out/{caught,missed,timeout,unviable}.txt`.
  Wait on the real `cargo-mutants` pid, not a `setsid`
  wrapper's (it exits at once, so `tail --pid` returns immediately).
  In a worktree WORKER lane a Bash call running past ~180 s is moved to the
  background and its completion goes to the parent (#321 flip lane): start the
  mutation run and the full `cargo test --workspace` detached (`setsid nohup
  bash <scratch>/run.sh &`, the script writing a log ending in a DONE line) and
  poll the log in calls well under 180 s.
  Prebuilt binaries via `taiki-e/install-action` (`cargo-mutants@27.1.0,cargo-nextest@0.9.140`),
  `cargo mutants --in-diff pr.diff --baseline=skip --test-tool=nextest --jobs 2`.
- Profile + test tool + ALL exclusions live in `.cargo/mutants.toml` (`profile="mutants"`,
  `test_tool="nextest"`, `exclude_re=[…]`), shared with the on-demand full sweep;
  `Cargo.toml` `[profile.mutants]` (inherits test, `debug="none"`) is what lets the
  gate drop the old swap-file hacks. Exclusions are STRUCTURAL (cfg(windows)/shell-out/
  HTTP glue) or documented provably-equivalent/TIMEOUT pins — keep every rationale
  comment; a dropped exclusion resurrects a survivor and reds a future PR.
- **A `file.rs:LINE:COL` pin goes stale SILENTLY** when lines above it move: it
  then excludes nothing (or the wrong operator), and nothing fails until that
  file is in some PR's diff. #221 lane 3 found four pins (`pacer.rs`,
  `lock_state.rs`) already wrong at base. After ANY edit above a pinned line, or
  when a pinned file is in the diff, re-check each pin: `sed -n LINEp` the file,
  confirm column COL is the operator the comment names inside the named
  function, and keep the comment's line numbers in step. A doc-only edit in a
  pinned file should stay line-neutral.
- cargo-mutants exit codes: **0**=all caught, **2**=survivors, **3**=timeouts (all
  "expected" for the full sweep), **1**=usage, **4**=baseline/build fail (real tooling
  errors). The PR gate treats a MISSED mutant as a HARD fail (never continue-on-error).
- Full-tree catch-up is `mutation-full.yml` (`workflow_dispatch` only, `/mutation-sweep`),
  survivors → ONE `test-quality` issue per run, fails only on a tooling error.

### The mutation range + shard count are PLANNED per push (`mutation-plan` job, 19.9.2026)
A single 1000-line push produced 131 mutants; 4 shards × 20 min tested ~33, the
shards were cancelled at the bound, the Gate went red AND the next push would
only have looked at its own `before..HEAD` — leaving the big range unverified
forever. So `ci.yml` now has a `mutation-plan` job (dev pushes only):
- **base** = the NEWEST ancestor (last 60 commits) whose `Mutation Testing*`
  check-runs all concluded `success` (skipped ones ignored); fallback =
  `github.event.before`. A cancelled / failed / timed-out mutation run is thereby
  re-covered by the next push automatically — never re-run an over-budget shard.
- **shards** = ONE mutant a shard when the range holds any sp-server / sp-decoder / sp-gpu mutant (16.12.2026, CI run 49773227270: four sp-server mutants at 8-10 min each on GitHub's runners — build 3.4-6 min, the sp-server suite ~4 min before a killing test at index 5150 of 6043 — ran shard 10/12 past its 17-min step bound), else `ceil(mutants / 4)`; clamped 4..256 (GitHub's matrix limit; 64 until 10.12.2026, when 370 mutants put 6 in a shard and shard 19 of run 48632178234 ran past 20 min twice, while the same shard took 4.5 min on dev1) (`/ 6` until 9.10.2026: with
  #233's resampler tests in the suite a mutant killed late in the test order
  costs ~4.5 min, build ~1.5-3.5 min + ~2.7 min of tests, two at a time, and
  shard 19 of run 37924943623 ran its six past 20 min; was 24 until 26.9.2026: 335 mutants → 14 per shard ≈ 18 min, one attempt cancelled at the 20-min bound; shards beyond the runner concurrency just queue, and the per-job bound counts from job start), fed to the matrix via
  `fromJSON(needs.mutation-plan.outputs.shards)`; the 20-min per-shard bound is
  unchanged (never raise it). Job names become `Mutation Testing (i/N)`.
- **sharding = round-robin** (`--sharding round-robin` on the shard's list AND
  run, pinned by `scripts/tests/test_ci_mutation_sharding.py`): mutant i on
  shard i % N. cargo-mutants' default `slice` hands each shard consecutive
  mutants, and `--in-diff` lists them file by file, so a push with 351 cheap
  sp-core mutants and 109 sp-server ones (~5 min each: build + the slow suite)
  put eight sp-server mutants in each of shards 44-57 — 50-56 were cancelled at
  the 20-min bound while the sp-core shards took 0.8 min (#242, CI run
  37956682432). The per-shard cost is set by the slow crate's share, not the
  count.
- The Gate needs `mutation-plan` too (a failed plan must not read as "skipped").
A mutant that turns a loop infinite costs a 300 s TIMEOUT and fails the step
(exit 3) — shape loops so no single comparison flip can spin (`rest.is_empty()`
on a shrinking slice instead of two `offset < len` checks).

### Write new pure code so it has NO equivalent mutants (#182 lesson)
CI reports survivors ~15 min after the push, so shape pure code up front. cargo-mutants' binary-operator table (its book,
`mutants.md`):

- `<` → `==`, `>` (and `<=`, below)
- `>` → `==`, `<` (and `>=`, below)
- `<=` → `>`
- `>=` → `<` ONLY
- `==` ↔ `!=`, `&&` ↔ `||`
- `&` → `|`, `^`

So a cap guard written `if len >= CAP { return }` has a single mutant, `<`,
and a monotonic counter leaves it no `==` equivalent (#213 `note_unsupported`).

**The table is not the whole list (#223 S1a).** The box's cargo-mutants 27.0
`--list` also turned `x > MAX` into `x >= MAX` and `stride < row` into
`stride <= row`, so every strict comparison needs an exact-boundary test
(`a_side_over_the_texture_limit_is_refused` takes exactly 16384 on BOTH
axes; one axis alone left the other's `>=` mutant unkilled). It also lists
`delete -` on a negative float literal inside a `const` table
(`sp-gpu` `BT709_LIMITED_TO_FULL`): pin every entry's value, not only a few.
List the diff's mutants (`rust-workspace.md`) instead of trusting the table.
- **Clamp with `.max()` / `.min()`, not `if a < b { a = b }`** — `<` → `<=` on
  such a clamp is a provably EQUIVALENT mutant (the assignment is a no-op when
  equal) and can never be killed; `.max()` leaves no comparison to mutate.
- **One helper per formula.** Two copies of `at + x / tempo` (start + end) let the
  copy whose result a later clamp masks survive `/` → `%`; one shared fn is
  covered by whichever call site a test pins.
- **Every `<` / `>` on a threshold needs an exact-boundary test** (gap == limit,
  fraction == line boundary), not just a far-inside / far-outside pair.
- **No `|` of disjoint flag bits ANYWHERE in non-test code** (#147 r9): `A | B` →
  `A ^ B` is equivalent when the bits don't overlap. cargo-mutants DOES mutate
  `const` initialisers too (dev run 35996650748: 4 MISSED on
  `const X: u32 = A | B;`). Write each flag word as a LITERAL (`0x2110`), pin
  its composition with a test (`assert_eq!(BASE, A | B | C)` — tests are never
  mutated), and have the fn only pick one (`if cap == 0 { BASE } else { … }`).
  The bit mirrors then read only in `cfg(windows)` code need
  `#[cfg_attr(not(windows), allow(dead_code))]` or the Linux clippy fails.
- **No redundant guard after an earlier arm** (#147 r9): `Some(0) => 0,
  Some(v) if v > 0 => …` makes `>` → `>=` equivalent (0 is caught first). Parse
  as `u64` so a negative simply fails to parse, and drop the guard.
- **A match guard that now GATES a side effect needs a test that observes it**
  (#147 r10): `Ok(mut g) if !g.busy => g.spare.take()…` makes the mutant
  `replace match guard !g.busy with true` observable ONLY through the stolen
  `spare`. The old busy test, which asserted only "nothing pending", let the
  mutant survive, because a later re-check hid it. Seed the side-effect state
  (a `spare`), trip the guard, and assert that the state is untouched.
- **Never re-check a condition an earlier one already implies (#147 backward
  slice).** In `decide_anchor_step`, an armed step is over 1 ms, and a read
  that is within ±1 ms of it and itself over 1 ms already has the same sign.
  An extra `p.direction == StepDirection::of(delta)` check would be dead
  logic. Keep that proof in the doc comment instead. For the same reason,
  classify the sign of a value that can never be 0 with `v.is_positive()`
  (no operator to mutate), not `v > 0`: there `>` → `>=` is an equivalent
  mutant.
- **No trivial `const fn new()` next to `#[derive(Default)]`**: its body can be
  swapped for `Default::default()` with no observable change. Seed a `static`
  with a struct literal in the same module and use `Default` in tests.
- **Test sizes must break `*` vs `+` (#212):** 2×2 makes `w * h == w + h`
  (and `2 * 2 == 2 + 2`), so a `*`→`+` mutant on a size/length formula is
  EQUIVALENT under that fixture. Use non-square, non-2 dimensions (2×4, 4×2,
  a 2×3 silence block) wherever a test pins a computed length.
- **Don't split one decision into `Arm if cond => …` + `Arm => return` (#212):**
  cargo-mutants rewrites a match guard to `true`/`false`. When the fallback arm's
  effect is unobservable (e.g. an offer the bus would reject anyway), the
  guard→`true` mutant survives. Keep ONE arm with `if !cond { return; }` inside:
  its only mutant is `delete !`, which the positive case kills.
- **A pure capacity (`frame_pool::take(len)`) is invisible to output tests** —
  a wrong `len` just reallocates. Pin it through `frame_pool::pool_len(CAP)`
  on a unique size class after every holder dropped (ndi_input's 50×34 test).
- A fn that only shells out (child process / ffmpeg) and is reachable only from
  an already-excluded orchestrator gets its own STRUCTURAL `exclude_re` line with
  a rationale naming the pure fns that carry its decisions.

## A queued job on an OFFLINE self-hosted runner blocks the branch's concurrency group
With win-resolume offline, `Deploy to win-resolume` stays `queued`, the run never
completes, and the next dev push sits `pending` with ZERO jobs —
`cancel-in-progress` and `gh run cancel` do NOT clear a run in that state
(19.9.2026). It looks like a GitHub runner backlog; it is not. Clear it with
`gh api -X POST repos/<owner>/<repo>/actions/runs/<old-run>/force-cancel`; the
pending run starts within seconds.

A run can also hang `queued` with ZERO jobs and NO other run in the group
(11.11.2026, run 43097797568, pushed 20:44Z, still queued at 21:41Z, GitHub
status green): `gh run cancel` says "completed", `force-cancel` answers 409
"has not been queued yet", `gh run rerun` says "workflow file may be
broken" (it was not: no workflow change, YAML valid). Nothing on GitHub's
side moves it; a NEW push to the branch supersedes it through the
concurrency group. Check for it whenever a waiter has printed only the run
id for over 10 min.

## `Build WASM (trunk)` red with "error downloading archive file: 504" = trunk's wasm-bindgen fetch, not our code (21.9.2026)

trunk downloads `wasm-bindgen` from the OLD `rustwasm/wasm-bindgen` release
URL, which now only 301-redirects to `wasm-bindgen/wasm-bindgen`; GitHub's
release edge answered that redirect with 504 on two consecutive runs
(35614160178 + its `--failed` re-run) while the same asset downloaded fine from
dev1. A second failure of the same shape is NOT a transient to re-run again —
`ci.yml` now pre-seeds the exact locked version (parsed from
`sp-ui/Cargo.lock`, never hard-coded) onto `$HOME/.cargo/bin` (trunk uses a
matching PATH binary before downloading) and into `~/.cache/trunk/wasm-bindgen-<v>/`
with a 6-attempt retrying `curl` from the new org. If the step itself fails,
check the new-org URL for that version from dev1 first (`curl -sIL …`), then
whether the lock's `wasm-bindgen` version changed.

## NEVER delete `songplayer.db-wal` / `-shm` in a deploy or restart step (#184 round A, 21.9.2026)

`db/mod.rs::pool_tuning()` runs SQLite in **WAL mode** since #184 round A. In WAL
mode every committed write lives in `songplayer.db-wal` until a checkpoint
(auto at ~1000 pages / graceful close); SQLite replays it on the next open. The
deploy/E2E restart step used to `Remove-Item songplayer.db-wal / -shm` after
`taskkill` — a rollback-journal-era leftover that was harmless before and, under
WAL, **silently reverted the database on every restart** (a dub that reached
`ready` at 16:06Z was back in `synth` after the 16:11Z restart; the E2E "a READY
dub is listed" then failed twice). A `taskkill /F` needs NO cleanup: the WAL is
on disk and recovered; the `-shm` is recreated. If a step ever needs a compact
DB, call `PRAGMA wal_checkpoint(TRUNCATE)` through the running app — never
delete the files.

## push + pull_request de-dup (#124)

Shared build/test jobs run **once, on the `push` event** (`if: github.event_name ==
'push'`); only the PR-specific gates (`version-check`, `mutation-testing`) run on
`pull_request` (`red-green-order` runs on both: the PR and every dev push). The required checks `Gate` / `Deploy to
win-resolume` / `E2E Tests (win-resolume)` are produced on push and satisfy the
dev→main PR by **commit-SHA match** (GitHub matches required checks by SHA, not
event) — so no branch-protection change is needed. The `gate` job runs on both
events with the invariant "no needed job may FAIL; `skipped` is acceptable" (a job
skipped on one event ran on the sibling event for the same SHA), and on the PR event
it polls the push-run `Gate` check (needs `checks: read`) to confirm it was green —
closing the hole where a shared failure reds the push Gate but is skipped-ok on the
PR Gate. `version-check` must stay `pull_request`-only (a dev push legitimately has a
`-dev` VERSION).
The poll is bounded at ~45 min (90 × 30 s): the push Gate waits for Build Tauri
AND every mutation shard (20-min bound each, up to 64 shards). The old ~15 min bound
timed out on release PRs #211/#214 while the push Gate later went green. If it still
times out, re-run ONLY the failed PR Gate job once the push Gate is green
(`gh run rerun <pr-run> --failed`).

## RED-GREEN gate: retroactive `[no-test: <sha> <reason>]` (release PR #160)
`scripts/check-red-green-order.sh` runs over the whole `main..dev` range on
the PR event AND (since release PR #247) on every dev push (base =
`merge-base origin/main HEAD`). Run on the PR alone, a `fix(#N):` commit that
landed on dev without a `[no-test:]` marker (a merge-integration compile fix,
a clippy allow, a review round's `fix(#239)` on an unreleased feature) failed
the release PR hours or weeks later; now the dev push that brings it is red.
A review round's change to an unreleased feature is `feat(#N)` /
`refactor(#N)`, never `fix(#N)`. So is a CI lint fix of a test (10.10.2026:
`fix(#223): name the V34 test's row type` reddened the push; write it
`test(#N)`). Run the script before EVERY dev push, not only before the
release PR. History rewrite is banned — declare the LOGGED bypass
from a LATER commit instead: an empty `chore(red-green): …` commit whose body
carries one `[no-test: <sha7> <reason>]` per covered commit; the script prints
`bypass: … (declared by <sha7>)`. Only the leading `fix(#N):` form is gated;
scope-only subjects (`fix(stems): … (#14)`) are not. Run
`bash scripts/check-red-green-order.sh origin/main..HEAD` before opening a
release PR.

## `gh run rerun <old-run>` CANCELS the newer in-flight run on the same branch
`ci.yml` has a per-branch concurrency group with `cancel-in-progress`; a re-run
of an OLDER run is a NEW run in that group, so GitHub cancels whatever is
currently in flight (2026-09-15: the mutant-fix run 34948303347 died because I
re-ran 34947398815 for its cancelled shard 1/4). Sequence instead: let the
in-flight run finish (or cancel it deliberately), THEN re-run the old one, THEN
`gh run rerun <new-run>`. Also: cancelling a run whose mutation shards had not
finished leaves that push range without a mutation verdict — re-run its failed
jobs before trusting the diff, and expect the old commit's already-known
survivors to fail again there (read only the shard you need).

**Never cancel a run once its `Deploy to win-resolume` job has started**
(29.9.2026 03:15Z, run `36514244587`). The deploy stops SongPlayer BEFORE
it installs, and a cancel that lands mid-job leaves the new build installed
but SongPlayer STOPPED (it was down ~45 s until a manual
`Start-ScheduledTask -TaskName SongPlayer`; the task is `MediaPlayer` since #361). Since #221 L4a the deploy job
waits out another repo's rig lease ITSELF, before anything stops SongPlayer
(next section), so there is no reason to cancel a run for a lease any more.
If a run must still be cancelled, do it before the deploy job starts, or
while it is still in its "Wait for the rig lease" step (nothing is stopped
yet). Later re-run the cancelled jobs with `gh run rerun <id> --failed`
(cancelled jobs count), which reuses the finished build. If a deploy was cut
anyway, check `Get-Process MediaPlayer` and start the task `MediaPlayer`.

**The box jobs use `!cancelled()`, never `always()` (29.9.2026, run
`36553367664`).** `gate`, `deploy-resolume` and `e2e-resolume` need a
status-check function so a SKIPPED dependency (`version-check` on a push)
does not skip them. `always()` does that, but it is also TRUE on a cancelled
run: a run cancelled at 10:21Z with `Gate` queued still ran `Gate`, started
the deploy, waited in the lease step (a second cancel did not stop it
either) and deployed at 10:31Z. So "produkcia beží → zruš CI" never stopped
a deploy or an E2E. `!cancelled()` keeps the skipped-dependency behaviour
and is false once the run is cancelled; the Test Integrity Check pins it for
all three jobs and rejects `always()` there. A step-level `if: always()`
(artifact uploads) is harmless and stays. Never cancel a run for a held rig
lease: the deploy waits for it itself (above). The PP deploy
(`deploy-pp.yml`, #229, `peer-exchange.md` "PP deploy") takes the other
side of the same lesson: its "Start SongPlayer" step is `if: always()`, so
a cancel after the stop still brings SongPlayer back.

## The deploy waits for the rig lease (#221 L4a, `scripts/rig_lease_gate.py`)

Other repos (camera-box's full-path E2E, the A/V soak) hold a cross-repo rig
lease on dev1 while they drive the shared rig. "Deploy to win-resolume" runs
"Wait for the rig lease" right after checkout, before "Deploy SongPlayer"
stops SongPlayer:

- `GET /rig-lease.json?resources=resolume-snv` (camera-box issue 1450: the box-scoped view, so a holder of only SNV's cameras / strih / stream never blocks SongPlayer's deploy; today's server ignores the query and answers the whole-rig view, schema 1 unchanged; pinned by `test_every_ci_lease_wait_asks_the_resolume_snv_view`) (camera-box `scripts/rig-lease-server.py`, :8890;
  `held`, `stale`, `holder.repo`, `expected_release_at`, `ttl_s`), trying
  `http://10.77.9.195:8890` (dev1's LAN address, 12.11.2026; it was
  10.77.9.200 from 29.9.2026, refused once it moved: the gate then read the
  name below, correctly) and then `http://dev1:8890` (the mDNS name `dev1.local`: it
  survives a LAN IP change, but one cold lookup from the box's Python failed
  with `getaddrinfo failed`). win-resolume has NO tailscale, so the
  tailscale address times out, and camera-box's documented `10.77.9.103` is
  stale (dev1's LAN IP moved). If dev1's LAN IP moves again, the name keeps
  the gate working; update the first URL. The lease is only as good as what a holder declares:
  the server's group `snv-video` (cams, strih, stream, imag) does NOT
  include `resolume-snv`; a holder of it never stops our deploy (camera-box
  run 43165398426, 12.11.2026, met our 06:05Z restart's E2E audio).
- Held, not stale, by another repo (a held lease with no readable holder
  counts as another repo's): wait, one line per 30 s poll naming the holder,
  its run and `expected_release_at`; at most 60 min, then exit 3 and the job
  fails with its own message ("never deploy over another repo's lease"). The
  HOLD step (next section) waits longer for a holder that declared a later
  release (16.12.2026).
  Free, stale, or held by `${{ github.repository }}`: deploy. A lease
  service that does not answer with a lease (dev1 down, something else on
  the port; a `holder` that is not an object or null counts as no lease):
  a `::warning::` annotation and the deploy goes on — an outage never
  blocks a deploy. Right after another repo's live lease was read, one or
  two unreachable reads are a blip (a cold mDNS lookup, a lease-server
  restart) and the lease still counts as held; the third in a row
  (`OUTAGE_READS`) is the outage (review round 1: one blip used to deploy
  into the lease just seen held). Any other non-zero exit is the gate's own
  failure and fails the job.
- The gate only reads the lease; since #314 a step HOLDS it (next
  section), and since #370 that hold step runs BEFORE the gate: with a
  token the acquire is the wait (it keeps our place in camera-box's FIFO
  line, the gate holds none), and the gate then reads our own hold as
  `OWN` with one GET; it waits only when the job runs unheld (no token, no
  write routes, a lease outage). The E2E job runs the same gate again
  twice: right after its hold step, before its first step that acts on the
  box (release 0.71.0 review: starting OBS, the restart, the title check's
  program cut, the Presenter "[CI PROBE]"), and right before
  "Feature-level Playwright (post-deploy spec)" (camera-box's request,
  6.10.2026). The suite switches cg OBS's program for the A/V
  gate's probe scene and cuts scenes through SongPlayer's API, and minutes
  pass between the deploy's wait and the take.
- Hardening (review rounds 3-4): a body over 64 KiB (`MAX_BODY_BYTES`; a
  lease is ~400 B; the bound is pinned exactly), JSON nested past the
  recursion limit, bad UTF-8, a non-HTTP listener, a body shorter than its
  Content-Length (`read(amt)` returns what came: it does not parse — no
  `IncompleteRead` there; a chunked body cut short IS one) are all "no
  lease" from that URL. `main` refuses a `--url` that is not http(s) with a
  host and a valid port (`is_http_url`; a broken one would otherwise read as
  an outage on every deploy). Everything the gate logs from the lease port
  (`describe_holder`, a not-a-lease answer, an exception text) goes through
  `one_line`: a line break would start a runner workflow command. The
  "Wait for the rig lease" STEP has `timeout-minutes: 70`, so a lease server
  that trickles bytes under the per-read timeout is cut in that step, never
  inside "Deploy SongPlayer" (which stops SongPlayer first). The hold steps
  are cut at 260 min, the deploy job at 340 and the E2E job at 400
  (16.12.2026, the declared release wait below).
- test-integrity's "deploy job uses always()" check greps
  `'^  deploy-resolume:'` (anchored): unanchored it matched its own line,
  which holds the job name and "always()", and never read the real header.
- It runs on the box's `C:\Program Files\Python312\python.exe` (the step
  fails if it is missing; the A/V gate needs the same Python). Stdlib only.
- The wait is coordination, not a soak (the `ci-discipline` skill, "No sleep-based CI
  jobs"): a free lease costs one GET. A newer push cancels a waiting deploy
  via the concurrency group — safe, nothing is stopped yet.
- Tests: `scripts/tests/test_rig_lease_gate.py` (Eval Checks pytest; the
  script is in both ruff lists): the decision, the bounded wait on a fake
  clock (120 × 30 s then exit 3; a last short pause ends exactly at the
  bound), the fetch over a real local HTTP server.

## Both jobs HOLD the rig lease (#314, #370, `scripts/rig_lease_hold.py`)

The gate only waits, so a camera-box run could start in the middle of our
deploy or E2E. "Hold the rig lease for the deploy / the E2E job (#314)" is
each job's first step after checkout (before its gate, #370) and takes
`resources: resolume-snv` through camera-box's write routes (camera-box
issues 1432 and 1580, `scripts/rig_lease_write.py`,
`.claude/rules/rig-lease-http.md` there). Since camera-box issue 1580
(owner 7.12.2026) camera-box MANAGES the rig: every holder declares how
long and why, the release never slides, waiting acquirers stand in a FIFO
line with camera-box first.

- `POST /rig-lease/acquire {repo, run_id, run_url, job, max_hold_s
  60..14400, reason (one line, <= 200 chars), resources}` on
  `http://10.77.9.195:8890` then `http://dev1:8890` (base URLs, no path)
  with `Authorization: Bearer $RIG_LEASE_TOKEN` (repo secret
  `RIG_LEASE_TOKEN`, camera-box's token, the one restreamer uses; set by
  camera-box after the owner's OK). 200 → `{lease_id, url}` into
  `$env:RUNNER_TEMP\rig-lease-hold.json`; 409 → waiting in the FIFO line,
  a retry every 30 s keeps the place (each line logs the holder and `our
  queue position N of M` from `queue_position` / `queue`), 60 min — or,
  when the holder declared a later `expected_release_at`, until that
  release + 10 min (`WAIT_PAST_RELEASE_S`), at most 250 min
  (`MAX_WAIT_TOTAL_S` = camera-box's 4 h ceiling + the grace; 16.12.2026:
  two release deploys failed at 60 min while camera-box's declared holds
  ran to 09:15 and 11:39) — then exit 3 (job fails; past the declared
  release the error says "the holder is past its declared release": that is
  camera-box's overrun, report it there); 403 (`booking_required`: over SongPlayer's 1800 s
  ceiling with no camera-box booking) → FINAL, exit 5 at once, the
  `::error::` names the server's reason, never retried; 401 / 400 / a 200
  without a valid lease id → exit 2 (our own misconfiguration, loud); no
  token, 404 (no write routes) or no answer / any 5xx / 429 (the gate's
  `OUTAGE_READS` rule; review: a 500 is never "our token is wrong") → a
  WARN and the job runs unheld, the gate after it waiting as before #314.
- The declared hold is the WHOLE hold (release = acquire + `max_hold_s`; a
  heartbeat never moves it; past it a beat answers 409 `over_hold`, logged
  as "the lease is lost - the declared hold ran out"). Measured from the
  end of the hold step to the job's end in 5 green runs (#370): deploy
  77-105 s → `--max-hold-s 900` (its worst case: the 5-min production PC
  profile + the 2-min auto-start delivery + install/health); E2E 918-931 s
  → `1800` (SongPlayer's ceiling). The reason names the job and the run
  (`… (run ${{ github.run_id }})`). A job that starts to need more: measure
  again and raise it within 1800; past 1800 is a camera-box booking
  (`rig_lease_booking.py grant` on dev1, camera-box's call). SongPlayer never
  uses `POST /rig-lease/extend`: a job past its hold is a finding. Pinned by
  `test_each_job_declares_a_real_hold_and_a_reason_naming_it`.
- The legacy body (`expected_secs` only) is gone from our CI since #370;
  camera-box removes the server's legacy path after that.
- The heartbeat runs DETACHED (`Start-Process -WindowStyle Hidden`, the
  pattern the OBS start already uses): every 30 s while the state file
  exists (a silent remote holder is reclaimable after 180 s), at most
  the job's declared hold + 90 s (`--max-seconds` 990 / 1890: no beater
  outlives it by hours, yet two or three beats land past the hold, so a job still
  running reads 409 `over_hold` and its release fails it), into its own
  `--log-file`. NEVER `-RedirectStandardOutput` on it:
  a redirected child inherits the step's output pipe and the runner waits
  for it — the step would never end. A refused beat (404 `not_holder` / 409
  `over_hold`) while the state file still exists = `::error::` lease lost,
  exit 4; one right after the release is no loss. The runner's orphan
  clean-up also ends it at job end.
- "Release the rig lease (#314)" is each job's last step, `if: always()`:
  deletes the state file FIRST (the heartbeat checks it before every
  beat, so none lands after the release and reads as a lost lease), then
  releases its lease (`released: false` = it was lost or reclaimed: a WARN;
  a corrupt state file = a WARN, nothing released, never a failed step on its own) and prints
  the heartbeat log's tail. A failed release is a WARN (stale in 180 s).
  #370: with `--heartbeat-log` it then FAILS the job (exit 4) when the
  heartbeat logged a lost lease (past the declared hold, `over_hold`, or
  reclaimed): the detached heartbeat's own exit code is read by nobody,
  and a job that ran part of its box work unheld is a finding, never green.
  The DEPLOY job does not fail there (a failed deploy would skip the E2E
  job: its suite and the #308 restore): its release step (`id:
  lease_release`) writes the job output `lease_lost=true` with an
  `::error::` line, and the E2E job's release fails the run on
  `needs.deploy-resolume.outputs.lease_lost`. The heartbeat beats only
  while the state file still names ITS lease, so a beater that outlived
  the deploy never beats or reports the E2E job's new lease (review round
  2). `released: false` stays a WARN on purpose: with every beat
  unanswered it is the lease service's outage rule, not our loss to prove.
- The two jobs hold SEPARATELY: the seconds between the deploy's release and
  the E2E's acquire are a gap a camera-box run may take; the E2E then waits
  for it in its acquire (in the FIFO line), before it acts on the box. Inside the E2E job the
  second gate (before the post-deploy suite) reads our own hold as `OWN`.
- Tests: `scripts/tests/test_rig_lease_hold.py` (Eval Checks; the script is
  in both ruff lists): the acquire's wait / outage / refusals on a fake
  clock, heartbeat and release, all three subcommands over a real local
  HTTP server answering like camera-box's routes (400 on a legacy body, 403
  over 1800 s), and the ci.yml wiring (the gate right after the hold,
  token on both steps, no redirection, the release `always()` and last but
  the failure-only report, each job's declared hold and reason).

**The E2E job's "Verify Resolume title delivery" cuts SP-program** (release
0.71.0 review). Since #221 lane 2 only SP-program's playlist writes the
title and the lines (`may_write_wall`), and with "OBS manuál" (-1) on
program nobody does, so playing a playlist off program proves nothing. The
step picks the test playlist by the baseline discipline
(`e2e/obs-baseline-scene.ts`: an active `sp-slow` playlist with videos, else
any `sp-*` but `sp-fast` and `sp-warmup`, the sync tone), skipping any
playlist listed in `GET /api/v1/program` → `cut_refused` (#221: the cut
would answer 409; the step's own filter, not the helper's; and it fails
before any cut when SP-program's own source is listed there, since the cut
back would be refused), cuts SP-program to
it with `POST /api/v1/program/cut`, plays, reads Arena's composition, and in
a `finally` cuts back to the old source with NO pause (the test playlist
leaves program and pauses itself after the fade, so the program never
carries its frozen, silent picture). It pauses the test playlist only with
no source to give back, when the cut back is refused (then the step fails),
or when it was the source but not playing (played, then paused again). When
the test
playlist already IS the program's source and playing (its `/api/v1/ndi/health`
row reads `Playing`), it is read in place: no cut, no play, no pause, so the
live program is never paused (review round 3). An empty title is read again
once a second, at most 10 more times: a song shows no title in its last
3.5 s and first 1.5 s. Never let it pick `sp-warmup` or `sp-fast`: it is on
the live wall and FOH for ~20 s. The cut back re-kicks the old source: a
playlist starts its NEXT song, whether it was playing or paused (the same
as the post-deploy suite's `afterAll` restore); a box whose program never
had a source keeps the test playlist (no "nothing" to cut back to). The
step before it, "Verify playback updates OBS text source", plays and pauses
a playlist that is NOT the program's source, for the same reason.

**Two push runs for ONE commit: never cancel either by hand** (28.9.2026,
`36494106201` + `36494106433`). The concurrency group already cancels the
older one. `gh run cancel` on the queued survivor still lands, even when the
run keeps showing `queued` for a minute, and then NO run is left for the
commit. Leave a duplicate alone. If both end cancelled, re-run the survivor
in full (`gh run rerun <id>`, not `--failed`).

## The E2E job puts SP-program's playlist back as it found it (#308)

A restore cut re-kicks a playlist: the title check's cut back and every
spec's `afterAll` / `afterEach` restore start the start playlist's NEXT
song, whether it was playing or paused (11.11.2026: `sp-fast` paused and
silent before run 43106123548, playing after it; camera-box's
program-audio sampler read SP-program at -38..-50 dBFS and its release
E2E refused). A restart starts SP-program's playlist playing as well
(dev run 43111838795: a record taken in the E2E job, after the deploy's
restart, read `Playing` and put nothing back). So the DEPLOY job records
SP-program's source and its playlist's transport before it stops
SongPlayer ("Record SP-program's playlist transport", right after the
runner's auto-start delivery; `scripts/program_transport.py save`, the
box's Python; the JSON goes out as the job output `program_start`; no
answer = a warning and no record) and the E2E job, as its last box step
(`!cancelled()` and a record there: after a failed suite too), writes it
to a file and pauses that playlist again when it did not play at the record, is
still the program's source and plays now, then reads the pause back
within 10 s or fails (`restore`). An operator's cut or play meanwhile is
kept. Tests: `scripts/tests/test_program_transport.py` (Eval Checks; the
script is in both ruff lists). PP's subset (`deploy-pp.yml`) has its own
restore (`programRestoreTarget`) and no such step yet.

Known limits (release 0.91.0 review): only a start told `Paused` / `Idle`
is paused again (no health row at the record = unknown, left alone); an
operator who presses ▶ on the same playlist during the job is paused too
(the job cannot tell that play from its own re-kick); a re-run of the
deploy job after an attempt that restarted SongPlayer but never reached
the E2E restore records `Playing` and puts nothing back.

## Post-deploy E2E scene switches: wait for the transition, never blind-sleep (#170, #221 L3, #410)

**#410 (read this first).** The E2E scene driver is SongPlayer's own cut
API: `e2e/program-cut.ts` `ProgramDriver` (`POST /api/v1/program/cut` to
the scene's source, the path Companion's module takes; `control-api.md`).
The obs-websocket facade (`FACADE_WS_URL`, :4456) it drove since #221 L3 is
deleted. cg OBS :4455 (`ObsDriver`) serves only the A/V gate: its recording
and profile read, its probe scene (#221 lane 3) and the wait for the
probe's audio meter (#221 dev.18; see `obs-ndi-health.md`); and PP's
manual-scene check. The driver's own doc:
- the transition is SP-program's (the Settings fade, e.g. 300 ms, or a Cut
  that ends at once): the driver polls `GET /api/v1/program` until the
  source is on program and `transition.active` is null (`cutSettled`, 8 s),
  failing loudly — never a timeout bump (`no-timeout-band-aids.md`);
- a cut to the source already on program is ALWAYS sent (the re-kick);
  never skip it;
- cg OBS's own switches (`ObsDriver.switchScene`) still confirm the preview
  applied before the trigger (`waitForPreviewApplied`), then wait until the
  program IS the target AND the transition ended
  (`waitForSceneSwitchApplied`, `e2e/obs-scene-wait.ts`, mock-tested in
  `obs-scene-wait.spec.ts`); each caller guards its cg OBS switch against
  the scene already there (cg OBS's same-scene 2 s fade, #170);
- since L4b `active_scene` / `active_playlist_ids` are SongPlayer's own
  program (the resolver + the on-air set, SP-program's playlist alone since
  B4 step 6); the playback authority applies a switch a moment AFTER the
  driver returns: wait for the engine (`waitEngineActiveScene`), never read
  once. Since B4 step 6 a playlist press never switches cg OBS (no mirror).

History (#170): before #221 the driver talked to cg OBS's studio mode (2 s
fade, dropped same-scene events, stale preview) — none of it applies to a
cut through the API.

**afterAll read-back + afterEach restore:** the post-deploy suite restores the
scene it started on and asserts `/api/v1/status.active_scene` (the engine's view)
followed, retrying once and failing loudly — so a dropped switch never leaves the
wall on the E2E baseline silently. `test.afterEach` restores the start scene after
every test (pass OR fail), so a failed assertion that aborts a test's own trailing
cleanup still returns the wall to the operator's scene.

**Card honesty:** a `PlaybackStateChanged`-only store entry (video_id 0, empty
song, zero duration) renders `np-idle` "Nothing playing", never a bogus
`np-info` "0:00 / 0:00" (`sp-ui` `NowPlayingInfo::has_now_playing_content`) — so
the position-advance check cannot be satisfied by an empty entry.

## A Deploy-job re-run only works while the run's artifacts exist (`dist` = 5 days)

`gh run rerun --job <Deploy>` of an older run is the sanctioned way to restart
SongPlayer on the box (same build, Deploy + post-deploy E2E) — but the `dist`
artifact is kept only `retention-days: 5` (1 until #229, which raised it for
the PP deploy: a job queued on an offline PP runner fails after 24 h and its
redo needs the run's artifacts), so a re-run of an older run fails at
"Download WASM frontend: Artifact not found for name: dist" BEFORE touching the
box (17.9.2026, #170 acceptance, then with 1 day). Past that window a
post-restart suite needs a fresh push (a version bump is enough).

## RED commit subjects: `test(#N): …` only — `test[red](#N)` is NOT parsed

`scripts/check-red-green-order.sh` (the RED-GREEN Commit Order CI job and the
pre-push gate) accepts a RED commit only when its subject matches `test(#N)` /
`test(<scope>): … (#N)`. The `test[red](#N): …` form passes unnoticed only while
an OLDER `test(#N)` commit for the same ticket sits in the same range (that is
how it slipped through the whole 0.60.0 cycle) and fails the moment the range
holds just your pair. Write `test(#N): RED — …`. If a wrongly-formed RED commit
is already pushed (history rewrite is banned), a LATER commit carrying
`[no-test: <fix-sha> RED test is <test-sha> — <reason>]` declares it.

## A mutant that loops for ever can take the CI RUNNER down, with no log (10.12.2026)

`next_standing`'s `steps + 1` -> `steps * 1` mutant left the step counter
where it was, so the same standing step came back for ever and its caller
looped. On dev1 nextest's per-test bound caught it in seconds. On CI the
runner stopped answering about 2.5 min into the step: the job was
cancelled at the 20-min bound with NO log and no mutants report (the step's
own `timeout-minutes: 17` never fired), four runs in a row (48632178234 x2,
48648694881, 48661477081, 48669799729), each time in the one shard that
held that mutant. Find it by listing each cancelled shard's mutants
(`--shard i/N --sharding round-robin --list` over the planned range) and
taking the one they share. A step counter, a cursor or a deadline in a loop
moves by a method (`saturating_add(1)`), never a bare `+`: no mutant can
freeze it.

## Mutation-timeout trap: bounded windows pop with `if`, never `while`

**Per-test bound (`.config/nextest.toml`, 8.10.2026):** nextest (the mutation
gate's test tool) ends any test after 3 x 60 s and reports it FAILED, so a
mutant that makes a test wait forever counts as caught instead of a 300 s
TIMEOUT that fails the shard. It is no excuse for unbounded waits in tests:
shape them as below, and keep healthy tests far under the bound.

**A caught mutant's run ends at its first failure (`fail-fast = { max-fail =
1, terminate = "immediate" }`, #223 follow-up, 9.10.2026).** nextest's
default `wait` stops scheduling but waits for the tests already running: a
mutant killed only by a test late in the order (index 2798 of 3883) sat
behind `asio_out::tests_clock::a_driver_silent_for_5_min_runs_by_itself_once_it_ticks`
(95-160 s under the `mutants` profile, two mutants in parallel) until the
run passed 300 s: TIMEOUT, a red shard for a caught mutant (CI run
37922642659). Read the per-mutant log in the shard's `mutants-report-shard-N`
artifact (`gh run download <run> -n mutants-report-shard-N`): a `FAIL` of the
killing test followed by `SIGTERM` of another test is this case, not a hang.


`while deque.len() > CAP { deque.pop_front(); }` is correct code that a
`>`→`<` mutant turns into an infinite loop on an empty deque — cargo-mutants
reports TIMEOUT (300 s), which fails the shard exactly like a MISSED mutant
(#192 r3, `loop_stats.rs::SubmitHist::observe`, deleted by #221 lane 3). When one push can overshoot
by at most one, write `if len > CAP { pop_front(); }`; for bulk trims use
`truncate`/`drain(..n)` with a `saturating_sub` count. Any loop whose exit
depends on a comparison a mutant can flip needs a structural bound.

## Post-deploy restart-skip compares the DEPLOY job's observed version (#198 item 2)

The `e2e-resolume` "Restart SongPlayer" step's `#196 item 6` skip must compare
`$status.version` against the version the DEPLOY job observed the running process
report, NOT `(Get-Content VERSION -Raw)` from the E2E job's own checkout — on a
re-run of an older run / a moved ref the checkout VERSION drifts and flips the
skip silently. The `deploy-resolume` Health-checks step (id `healthcheck`, which
already verified `$resp.version -eq VERSION`) publishes it as a job output
`deployed_version`; the E2E step reads
`${{ needs.deploy-resolume.outputs.deployed_version }}`.

**A main push (release merge) reaches its resolume-snv deploy in ~26 min**
(release 0.88.0, 11.11.2026: merge 03:30:12Z → deploy 03:56:19Z). A dev
push can deploy in ~15 min (11.11.2026: pushed 07:11Z, deployed 07:26Z):
the Gate waits for every mutation shard, so a push with many shards takes
longer, but the floor is ~15 min. So a
restart heads-up to a peer announces from the PUSH time with the shortest
observed delay (~15 min), never from a guess and never a longer "≥ N min"
promise: the 0.88.0 restart landed inside iemmixer's gate window after a
"≥ 45 min" one.

**A `gh run rerun --failed` of only the E2E job MAY restart SongPlayer**
(10.11.2026, run 42817514184 attempt 2: Spout quiesce 14:14:45Z, new process
14:14:56Z, the Dante device ~20 s off for iem-mixer's receivers); the
re-run of run 42875220593 at 18:55Z (8 min after its deploy) did not. Never
announce "no restart" for an E2E re-run: treat it like a deploy, and
never re-run it inside a peer's measurement window (dstack's A/B windows on
#285).

**Restart heads-ups: who still wants them (11.11.2026).** iemmixer asked to
get NO routine heads-ups (push / deploy / E2E / actual times): it asks for
the restart times itself when its gate sees an RX gap on our channels. It
wants a message only for a change on SongPlayer's Dante side (channels,
latency, device name). camera-box needs none either: the rig lease protects
it. Routine heads-ups go only to wall-bridge and dstack.

**PowerShell -> `$env:GITHUB_OUTPUT`: use `Add-Content`, NEVER `Out-File -Encoding
utf8`.** Under WinPS 5.1 (`shell: powershell` on the runner) `-Encoding utf8`
writes a UTF-8 BOM, which prefixes the key (`﻿key=value`) and can blank the
output on a strict reader. `Add-Content -Path $env:GITHUB_OUTPUT -Value
"key=$($val)"` writes the ASCII line with no BOM. (The bash steps' `>> $GITHUB_OUTPUT`
have no such issue.)

## Restarting SongPlayer via the Deploy job: `gh run rerun --job <job-id>` (no run id)

`gh run rerun <run-id> --job <id>` is rejected ("specify only one of <run-id> or
--job") and prints the usage text — a `| tail -1` swallowed that and box test 7
sampled 30 min with the flag still OFF (21.9.2026). The working form is
`gh run rerun --job <job-id>` alone; it creates run ATTEMPT 2 whose Deploy job
has a NEW job id, so poll `gh api repos/<r>/actions/runs/<run>/jobs?filter=latest`
(or `jobs/<new-id>`) — polling the old id reports the old attempt's success.
On a MAIN run that is still main's tip, the completed re-run also
re-deploys PP (`deploy-pp.yml` fires on every completed attempt, #229,
`peer-exchange.md` "PP deploy"); an older main run's re-run does not reach
PP. Restart SNV from a dev run when PP must stay untouched.
Confirm the restart with `/api/v1/status` `uptime_s` before sampling anything
that depends on a startup-read setting (e.g. `sp_min_working_set_mb`;
the `genlock_pacing` setting this was written for is deleted, #221 lane 3).


## Pausing SP-program for another repo's rig run (14.11.2026)

camera-box's release E2E needs SP-program silent (its stream guard). Before
pausing it (`POST /api/v1/playback/{source}/pause`), read the rig lease
(`http://10.77.9.195:8890/rig-lease.json`): if SongPlayer's own deploy/E2E
holds it, wait for that run to end — a pause mid-run makes SongPlayer's own
A/V gate record digital silence and fail (CI 43529621238). Resume with
`.../play` when the other run releases the lease.
- **A deploy or E2E that fails "still held after 60 min"** (exit 3, `rig_lease_hold.py`) never touched the box: another repo held the rig lease past our bound (14.–16.12.2026: restreamer's OBS→YouTube E2E, camera-box's full-path, its renumber window, vstack A/B). Since 16.12.2026 the acquire waits for the holder's DECLARED release (+10 min, ≤ 250 min), judged on each 409's OWN holder: "still held after N min" now means the current holder declared no readable release; "the holder is past its declared release" means it overran its own declaration (tell that repo); "our 250 min ceiling reached" means it declared more than we wait. The deploy job is bounded at 340 min and the E2E job at 400 (acquire + each gate step's 60 min + the work, pinned by `test_rig_lease_hold.py`). Never a second rerun of the same failure: fix its cause (owner, 16.12.2026).
