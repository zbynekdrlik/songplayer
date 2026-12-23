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

The full text of this rule is in `.claude/rules-reference/ci-workflows.md`, which is not loaded automatically: before you change this area, grep that file for the topic, or take the line number from the index, and read that section there.

## Index of the full text (line number: section)

- 5: win-resolume self-hosted runner: bash + PowerShell shell traps
  - 11: A custom `shell:` string is split on the FIRST SPACE, NOT quote-aware.
  - 22: PowerShell reads `"$var:"` inside a double-quoted string as a drive/scope-qualified variable
  - 26: `shell: powershell` (Windows PowerShell 5.1) reads the step script as cp1252, so keep every code line ASCII
  - 33: Windows PowerShell 5.1 array traps
  - 40: Relaunching SongPlayer after a kill: end the scheduled-task INSTANCE first
  - 46: Run `actionlint` locally on any workflow you touch (`~/.local/bin/actionlint`, config `.github/actionlint.yaml` declares the `resolume`…
- 52: Every step that kills SongPlayer quiesces its Spout senders first (#243 follow-up)
  - 60: `scripts/spout-quiesce.ps1` (ASCII; `& "$env:GITHUB_WORKSPACE\scripts\spout-quiesce.ps1"`): `POST /api/v1/program/spout/quiesce` (3 s)…
  - 75: It runs right before the first stop of each kill: ci.yml "Deploy SongPlayer" (before its `taskkill`), "Restart SongPlayer" (before its…
  - 81: A deploy-pp dispatch of a build older than the script checks out no `scripts/spout-quiesce.ps1`: the call writes a "not recognized" error…
  - 84: #361: the script returns early only when neither `MediaPlayer` nor `SongPlayer` runs. deploy-pp calls the copy of THIS workflow's commit…
  - 90: Guard: `scripts/tests/test_spout_quiesce_workflows.py` (Eval Checks pytest): in every PowerShell step that kills the app (`MediaPlayer.exe`…
- 107: The app is `MediaPlayer`: exe, installer, task; the deploys carry a box across (#361)
  - 121: Tauri's NSIS installer keys its install dir and uninstall entry by `productName`: the MediaPlayer installer installs BESIDE an old…
  - 124: Every deploy stop quiesces, then ends BOTH tasks and kills BOTH processes, one literal line per name (`taskkill /F /IM "MediaPlayer.exe"`…
  - 130: `scripts/product-cutover.ps1 -Product <MediaPlayer|SongPlayer> [-CopyTask]` (ASCII, functions + main guard, Pester…
  - 144: SNV (ci.yml "Configure auto-start and launch"), in this order (review of #361): 1. no task is touched before MediaPlayer is installed…
  - 159: PP (deploy-pp.yml): the product comes from the installer's file name (`<product>_<version>_x64-setup.exe`), so a dispatched rollback to a…
  - 169: `-Plan` reads the box, prints the blockers and the steps a run would take, changes nothing, exits 0.
  - 177: The WER values are read through `PSObject.Properties` (`Get-CutoverValue`): under `Set-StrictMode -Version Latest` a missing `DumpType` /…
  - 182: `setup-prod-pc.ps1` reads the SoundGrid user from the task `MediaPlayer`, else `SongPlayer` (the profile runs BEFORE the cut-over on the…
  - 185: Never re-run a PRE-rename CI run's SNV deploy once MediaPlayer is on the box
- 191: Every start after a stop applies the production PC profile first (#255 lane 2)
- 216: Every deploy delivers the runner's auto-start (#274)
  - 229: `scripts/runner-autostart.ps1` (ASCII, the `setup-prod-pc.ps1` layout: functions + a main guard, `exit` only as a file) is the ONE source…
  - 237: Both deploy jobs run it as a child process before anything stops SongPlayer: ci.yml's "Deliver the runner's auto-start" before "Deploy…
  - 241: A dispatched OLDER build (a rollback, #251: PP back to 0.82.0 before an event) checks out a tree from before the script: deploy-pp's step…
  - 247: `setup-runner.ps1` runs it through `Install-RunnerAutostart` (the file next to it, or fetched from `dev` under `irm | iex`) on a new…
  - 250: Guards: `scripts/tests/test_runner_autostart.py` (the wiring, the vbs guard, ASCII) and `scripts/tests/runner-autostart.Tests.ps1` (Pester…
  - 253: Format `scripts/tests/*.py` with CI's pinned **ruff 0.5.7** (a venv: `pip install ruff==0.5.7`), never a newer local ruff: 0.16 joins…
- 257: Mutation gate (`.cargo/mutants.toml` + ci.yml `mutation-testing`)
  - 259: PR gate is diff-scoped + HARD-bounded to `timeout-minutes: 20` (mutation-testing.md).
  - 260: Running it locally on dev1 (#321): pass `--baseline skip` like CI.
  - 277: Profile + test tool + ALL exclusions live in `.cargo/mutants.toml` (`profile="mutants"`, `test_tool="nextest"`, `exclude_re=[…]`), shared…
  - 283: A `file.rs:LINE:COL` pin goes stale SILENTLY
  - 291: cargo-mutants exit codes: **0**=all caught, **2**=survivors, **3**=timeouts (all "expected" for the full sweep), **1**=usage…
  - 294: Full-tree catch-up is `mutation-full.yml` (`workflow_dispatch` only, `/mutation-sweep`), survivors → ONE `test-quality` issue per run…
  - 297: The mutation range + shard count are PLANNED per push (`mutation-plan` job, 19.9.2026)
    - 302: **base** = the NEWEST ancestor (last 60 commits) whose `Mutation Testing*` check-runs all concluded `success` (skipped ones ignored)…
    - 306: **shards** = ONE mutant a shard when the range holds any sp-server / sp-decoder / sp-gpu mutant (16.12.2026, CI run 49773227270: four…
    - 312: **rest** = what an earlier run already caught in an unchanged file is not tested again; round-robin via `--iterate`; `max-parallel: 10` (#417)
    - 321: The Gate needs `mutation-plan` too (a failed plan must not read as "skipped").
  - 326: Write new pure code so it has NO equivalent mutants (#182 lesson)
    - 330: `<` → `==`, `>` (and `<=`, below)
    - 331: `>` → `==`, `<` (and `>=`, below)
    - 332: `<=` → `>`
    - 333: `>=` → `<` ONLY
    - 334: `==` ↔ `!=`, `&&` ↔ `||`
    - 335: `&` → `|`, `^`
    - 337: So a cap guard written `if len >= CAP { return }` has a single mutant, `<`, and a monotonic counter leaves it no `==` equivalent (#213…
    - 340: The table is not the whole list (#223 S1a).
      - 348: Clamp with `.max()` / `.min()`, not `if a < b { a = b }`
      - 351: **One helper per formula.** Two copies of `at + x / tempo` (start + end) let the copy whose result a later clamp masks survive `/` → `%`…
      - 354: Every `<` / `>` on a threshold needs an exact-boundary test
      - 356: No `|` of disjoint flag bits ANYWHERE in non-test code
      - 364: No redundant guard after an earlier arm
      - 367: A match guard that now GATES a side effect needs a test that observes it
      - 373: Never re-check a condition an earlier one already implies (#147 backward slice).
      - 381: No trivial `const fn new()` next to `#[derive(Default)]`
      - 384: Test sizes must break `*` vs `+` (#212):
      - 388: Don't split one decision into `Arm if cond => …` + `Arm => return` (#212):
      - 393: A pure capacity (`frame_pool::take(len)`) is invisible to output tests
      - 396: A fn that only shells out (child process / ffmpeg) and is reachable only from an already-excluded orchestrator gets its own STRUCTURAL…
- 400: A queued job on an OFFLINE self-hosted runner blocks the branch's concurrency group
- 417: `Build WASM (trunk)` red with "error downloading archive file: 504" = trunk's wasm-bindgen fetch, not our code (21.9.2026)
- 431: NEVER delete `songplayer.db-wal` / `-shm` in a deploy or restart step (#184 round A, 21.9.2026)
- 445: push + pull_request de-dup (#124)
- 465: RED-GREEN gate: retroactive `[no-test: <sha> <reason>]` (release PR #160)
- 484: `gh run rerun <old-run>` CANCELS the newer in-flight run on the same branch
  - 495: Never cancel a run once its `Deploy to win-resolume` job has started
  - 508: The box jobs use `!cancelled()`, never `always()` (29.9.2026, run `36553367664`).
- 524: The deploy waits for the rig lease (#221 L4a, `scripts/rig_lease_gate.py`)
  - 531: `GET /rig-lease.json?resources=resolume-snv` (camera-box issue 1450: the box-scoped view, so a holder of only SNV's cameras / strih /…
  - 544: Held, not stale, by another repo (a held lease with no readable holder counts as another repo's): wait, one line per 30 s poll naming the…
  - 560: The gate only reads the lease; since #314 a step HOLDS it (next section), and since #370 that hold step runs BEFORE the gate: with a token…
  - 572: Hardening (review rounds 3-4): a body over 64 KiB (`MAX_BODY_BYTES`; a lease is ~400 B; the bound is pinned exactly), JSON nested past the…
  - 587: test-integrity's "deploy job uses always()" check greps `'^ deploy-resolume:'` (anchored): unanchored it matched its own line, which holds…
  - 590: It runs on the box's `C:\Program Files\Python312\python.exe` (the step fails if it is missing; the A/V gate needs the same Python).
  - 592: The wait is coordination, not a soak (the `ci-discipline` skill, "No sleep-based CI jobs"): a free lease costs one GET.
  - 595: Tests: `scripts/tests/test_rig_lease_gate.py` (Eval Checks pytest; the script is in both ruff lists): the decision, the bounded wait on a…
- 600: Both jobs HOLD the rig lease (#314, #370, `scripts/rig_lease_hold.py`)
  - 612: `POST /rig-lease/acquire {repo, run_id, run_url, job, max_hold_s 60..14400, reason (one line, <= 200 chars), resources}` on…
  - 634: The declared hold is the WHOLE hold (release = acquire + `max_hold_s`; a heartbeat never moves it; past it a beat answers 409 `over_hold`…
  - 646: The legacy body (`expected_secs` only) is gone from our CI since #370; camera-box removes the server's legacy path after that.
  - 648: The heartbeat runs DETACHED (`Start-Process -WindowStyle Hidden`, the pattern the OBS start already uses): every 30 s while the state file…
  - 660: "Release the rig lease (#314)" is each job's last step, `if: always()`: deletes the state file FIRST (the heartbeat checks it before every…
  - 679: The two jobs hold SEPARATELY: the seconds between the deploy's release and the E2E's acquire are a gap a camera-box run may take; the E2E…
  - 683: Tests: `scripts/tests/test_rig_lease_hold.py` (Eval Checks; the script is in both ruff lists): the acquire's wait / outage / refusals on a…
  - 691: The E2E job's "Verify Resolume title delivery" cuts SP-program
  - 721: Two push runs for ONE commit: never cancel either by hand
- 728: The E2E job puts SP-program's playlist back as it found it (#308)
- 758: Post-deploy E2E scene switches: wait for the transition, never blind-sleep (#170, #221 L3, #410)
  - 760: **#410 (read this first).** The E2E scene driver is SongPlayer's own cut API: `e2e/program-cut.ts` `ProgramDriver` (`POST…
  - 789: afterAll read-back + afterEach restore:
  - 796: **Card honesty:** a `PlaybackStateChanged`-only store entry (video_id 0, empty song, zero duration) renders `np-idle` "Nothing playing"…
- 801: A Deploy-job re-run only works while the run's artifacts exist (`dist` = 5 days)
- 812: RED commit subjects: `test(#N): …` only — `test[red](#N)` is NOT parsed
- 823: A mutant that loops for ever can take the CI RUNNER down, with no log (10.12.2026)
- 838: Mutation-timeout trap: bounded windows pop with `if`, never `while`
- 866: Post-deploy restart-skip compares the DEPLOY job's observed version (#198 item 2)
  - 878: A main push (release merge) reaches its resolume-snv deploy in ~26 min
  - 888: A `gh run rerun --failed` of only the E2E job MAY restart SongPlayer
  - 896: Restart heads-ups: who still wants them (11.11.2026).
  - 903: PowerShell -> `$env:GITHUB_OUTPUT`: use `Add-Content`, NEVER `Out-File -Encoding utf8`.
- 910: Restarting SongPlayer via the Deploy job: `gh run rerun --job <job-id>` (no run id)
- 927: Pausing SP-program for another repo's rig run (14.11.2026)

<!-- rules-split caa17d3f fb818d97 26533b5f 8c4ad2b5 fe6a8cec 19f4a7bc de44cf6e 47dd4419 400bf7cd c12a39ed a95bffa3 56a2f2d0 350f8ec2 fab39200 efca1f34 12fc85ad -->

## Newest sections, in full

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
`${{ needs.deploy-resolume.outputs.deployed_version }}`. The skip asks only
for that version and `uptime_s < 600` (#415: no `obs_connected`).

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
