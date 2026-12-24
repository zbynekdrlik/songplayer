# Full text of `.claude/rules/obs-ndi-health.md` (kept by `airuleset.py rules-split`)

# OBS ↔ NDI health, the `SP-program` receiver, the post-deploy A/V gate

## The one NDI sender is `SP-program` (#221 lane 3)

Every consumer takes SongPlayer's PROGRAM: the LED wall `SP-program-MAX`
(Spout), the Presenter, strih and the stream `SP-program` (NDI), FOH its
VBAN. cg OBS is only the NDI input "OBS manuál" (`ndi-input.md`). Lane 3
(ROZHODNUTÉ 5877969167, plan 5999882988) retired the per-playlist NDI senders
(`SP-slow`, `SP-fast`, …): a playlist pipeline feeds the program bus and
nothing else (`pipeline-testability.md`). Deleted with them — do not bring any
of it back:

- the #127/#173 receiver-recovery ladder (`obs/ndi_recovery*.rs`,
  `obs/ndi_remove.rs`, `playback/ndi_recovery_trigger.rs`,
  `ObsCommand::NudgeNdiReceiver`), the manual `POST /api/v1/ndi/recover/{id}`
  and `recovery_step`;
- the NDI source map (`obs/ndi_discovery.rs`: `NdiSourceMap`, the rebuild
  signal from the playlist CRUD, `canonical_sender_name`), and with it the
  #196 "no OBS scene for this output" reason;
- the dark-wall reason of a playlist output, the #196 post-restart receiver
  self-check, its persisted receiver baseline (`db/models_ndi.rs`; the stale
  `ndi_last_receivers_<id>` settings rows are left in the DB, harmless) and
  the HealthBar `health-ndi` segment;
- the #196 sender-URL discovery (`sp-ndi` `find.rs` / `source_url.rs`,
  `send_get_source_url`, `discover_local_sources`, `sender_url`);
- the #151 burn-id overlay (`burn_on`, `POST /api/v1/ndi/burn`) and the
  `genlock_pacing` switch with the SDK-clocked path (`genlock.md`);
- the lock rule "no receiver" (`sp_core::genlock::lock_state::derive`).

NEVER a per-sender `PipelineCommand::RecreateSender` (CLAUDE.md "Limits and
owner decisions", #60) — it never could fix a receiver-side binding.

## `/api/v1/ndi/health` = the playlist pipelines' health

The route keeps its name (the dashboard, the post-deploy E2E and camera-box
read it). One row per pipeline (`ndi_health.rs::PipelineHealthSnapshot`):
`ndi_name` (the playlist's `ndi_output_name`, its scene label), `state`,
`transport`, the frame counters and fps, `consecutive_bad_polls`,
`degraded_reason`, `clock`, `pacing`, `audio`, `lock_state` / `lock_reason`.
No receiver field: a row's `degraded_reason` is an underrun
(`underrunning (x/y fps)`) or a stalled delivery (`no frames in 10s`) at
≥ 2 consecutive bad polls while Playing on program (`compute_degraded_reason`;
a bad poll is classified by `pipeline::classify_bad_poll`). Pinned by
`ndi_health_tests.rs::a_health_row_carries_no_ndi_sender_fields`.

- `handle_health_snapshot` is sync + `mutants::skip` glue; its log lines are
  `ndi_health::health_log::log_health_snapshot` (child module
  `ndi_health_log.rs`, logging only: degraded / recovered and the
  once-per-minute heartbeat + genlock + loop-stats lines). Add new
  per-snapshot logging there, not to the handler.
- Compose new per-pipeline state into `NdiHealthRegistry` (the `Arc` the
  engine already holds) rather than a new `PlaybackEngine` field
  (`playback/mod.rs` is near the cap).

## `SP-program` expects a receiver while a source is on program

`ndi_health_expect.rs::program_degraded_reason(source, the polled count)`,
pure: served as the top-level `degraded_reason` on `GET /api/v1/program` —
`"no NDI receiver on SP-program"` (`PROGRAM_NO_RECEIVER_REASON`) while a
source (a playlist, or -1 "OBS manuál") is on program and
`health.connections < 1`, else `null`. The `SP-program` thread polls the
count about once a second (`ProgramBus::set_connections`); until its first
poll the count reads 0 and is no reading (`health.receivers_polled`,
serde-skipped), so no reason is named then. With no sender at all (no NDI
SDK, the sender or its thread could not be created) nothing will ever poll,
so `spawn_program_thread` sets a polled 0 at once and the reason is named.
`ProgramCore::set_connections` logs it through the pure, mutation-scored
`ndi_health_expect::receiver_log` (a WARN when SP-program turns dark, an INFO
when the first poll finds a receiver or the first one comes back; the logger
is `mutants::skip`, so change the decision there). The first poll runs on
the first served pair, before any receiver can re-attach, so every start
with a source on program logs the WARN, then the INFO once a receiver
attaches: the pair times the receivers' re-attach after a restart.
Tests: `ndi_health_expect_tests.rs`, `api/program_tests.rs`.

## `SP-program` must be DISCOVERABLE, not only fed (#305 item 3)

**What the finder can and cannot see (#309, measured on resolume-snv
12.11.2026).** The NDI runtime (6.3.2) runs its OWN mDNS inside the process
that loads it (`shared_mdns`, adapters from `GetAdaptersAddresses`), so
`SP-program`'s `_ndi._tcp` record comes from SongPlayer.exe itself, never
from Windows' Dnscache (no svchost socket on UDP 5353 there). It announces
on EVERY adapter, unsolicited, one 188 B response every 10 s;
`ndi.adapters.allowed` (transmission only) does not hold it back, and no
runtime key limits its mDNS. On SNV it therefore also announces on the
Dante leg (`10.77.7.107:5961`). That was an accepted exception of dstack's
two-network standard (ROZHODNUTÉ on #309: ~19 B/s, Dante and PTP ignore it,
the leg filter blocks TCP to the Dante address, camera-box's receivers
prefer the LAN record) until the owner's ROZHODNUTÉ 7838579692 on #357
(18.12.2026): **NDI must never appear on the Dante network**, deterministic,
never fixed by a restart (on 17./18.12. `SP-program` was listed ONLY at the
Dante address for 18 h, no LAN receiver could find it, and this check read
`discoverable`). The exception is withdrawn: a Dante listing is now the
check's FAULT (below). Never `ndi.networks.discovery` (a discovery server
stops mDNS: camera-box's rule, TVs and guest laptops find sources only by
mDNS). The in-process finder reads the PC's own mDNS view, which lists
every adapter's record without the wire (it kept the Dante address after
the leg was blocked): `on_dante` / `address` say what the PC knows, never
what another host receives; a wire check needs a finder on another host.

PP 11.11.2026: after a NIC drop the sender, its data port 5961 and its frame
counters lived on, receivers already connected kept the count ≥ 1, and no
receiver could FIND `RESOLUME-PP (SP-program)` (its OS mDNS registration was
gone; FINDING 6806246765). A liveness signal names that state now — it is not
the fix (never a sender re-create, the #60 ruling; since #357 NDI re-inits
its runtime when the PC's ADDRESSES change, `ndi_runtime::addresses`, never
on this check's verdict).

- `sp-ndi` `source_finder.rs`: `NdiSourceFinder` + `RealNdiSourceFinder`,
  ONE `NDIlib_find_create_v2` instance (`show_local_sources = true`) made in
  `new`, destroyed in `Drop`; a poll = `find_wait_for_sources` +
  `find_get_current_sources` on it, under a Mutex. Never a finder per poll.
  This is NOT the deleted #196 sender-URL discovery (`find.rs` /
  `source_url.rs`), and the NDI input's own short-lived 30 s list
  (`find_source_names`) stays separate. `MockNdiSourceFinder`
  (`sp_ndi::test_util`): `set_sources`, `polls()`.
- `playback/ndi_discover.rs` (pure, mutation-gated; the task and the log
  lines `mutants::skip`; #357: its finder follows the NDI span, and between
  two reads the task checks the span's epoch every 250 ms,
  `wait_poll_or_moved`, so a re-init never waits ~10 s for the finder to
  let its span go — measured 2.1 s of a 4 s re-init before): the expected name `<COMPUTERNAME> (SP-program)`
  (ASCII-case-insensitive), one read every 10 s on the blocking pool (1 s
  SDK wait), states `starting` → `discoverable` / `on_dante_network`
  (#357) / `not_discoverable` /
  `unavailable` (no SDK, no finder, no `COMPUTERNAME`) / `stale` (no read
  for 35 s, counted from the start before the first read: a stuck SDK read
  or a dead task; judged when the status is READ, `status_at`). Not listed
  for 3 reads in a row past a 30 s grace from the task's start = lost: one
  WARN `ndi discover: SP-program not discoverable on the network`, one INFO
  on the return (and on the first sighting). The grace and the staleness run
  on the box's monotonic clock (`At { mono_ms, utc_ms }`, `audio_host::mono`):
  a date step moves neither; the `*_ms` fields shown are UTC.
- **#357: a listing in a Dante subnet (`dante_guard::global().subnets()`) is
  a FAULT, never `discoverable`**: state `on_dante_network`, `on_dante:
  true`, judged at the read that sees it (no grace: a listing is a fact),
  ONE WARN when it starts (`DiscoverLog::OnDante`, `ndi discover:
  SP-program listed on the Dante network — NDI must never appear on the
  Dante network (#357)`: from `starting`, from `discoverable`, or a return
  after a loss that lands on a Dante address), ONE INFO when a listing
  outside every Dante subnet clears it (`OffDante`). The 30 s grace and
  the 3-read loss stay for the NOT-FOUND case only: a Dante listing that is
  gone keeps its verdict until that loss reads `not_discoverable`. The
  SDK lists ONE URL per name (`NDIlib_source_t.p_url_address`), so that URL
  is judged; if several entries ever match, a Dante one is reported
  whatever else is listed (`sighting`). Limits: a PC with no `type: dante`
  output and no `DANTE_SUBNET` (PP today) judges nothing as Dante; on
  resolume-snv the post-deploy gate fails from the deploy that carries this
  until MediaPlayer.exe holds no Dante mDNS (dstack#612's path, #357), by
  the owner's intent.
- Served as `ndi.discoverable {state, since_ms, seen_at_ms, read_at_ms,
  address, on_dante, reads, misses, expected, reason}` on `GET /api/v1/program`
  (`NdiFeed::discover`, so `MaxOut` carries it; no global); the top-level
  `degraded_reason` = `"SP-program not discoverable on the network"` while
  `not_discoverable`, `"SP-program listed on the Dante network"`
  (`ON_DANTE_REASON`) while `on_dante_network` — whatever is on program,
  a receiver count never hides it — with the receiver reason first when
  both hold.
- The dashboard (#357): the HealthBar's red `health-ndi` segment while
  `ndi.discoverable.state` is `on_dante_network` ("NDI: SP-program na
  sieti Dante") or `not_discoverable` ("NDI: SP-program v sieti nevidno"),
  nothing otherwise. The texts are `sp_core::program_ndi::label`. The state
  comes from the program bar's 1 s poll (`Program::ndi_listing`, read
  whatever the cut turn), never a second poll. `degraded_reason` itself is
  still not shown. Mock: `/__mock/program-ndi-listing {state}`, reset by
  `/__mock/program-reset`. Spec: `e2e/health-ndi.spec.ts`.
- The post-deploy gate's `programReceiverVerdict` requires
  `ndi.discoverable.state === "discoverable"` (`on_dante_network`,
  `starting`, `unavailable`, `stale` and a missing block fail too;
  `verdict.discoverable` names it, and `discoverableProblem(state)` gives
  the failure message its reason — `on_dante_network` → "SP-program is
  listed on the Dante network (an address in a Dante subnet): NDI must
  never appear there (#357)"). PP runs no `post-deploy.spec.ts`, so
  `post-deploy-pp.spec.ts` "SP-program is discoverable on the network
  (#305)" reads `discoverableState` in a bounded loop (≤ 60 s, never
  `expect.poll`: its failure names `discoverableProblem`).
- `degraded_reason` can now be non-null with `source: null` (nothing on
  program, the source still not findable): a reader of the program API must
  not assume a reason implies a source.
- Known limit, for the box acceptance: an in-process finder may be answered
  from the runtime's own registry rather than the OS mDNS view. Compare
  `ndi.discoverable` with a SEPARATE finder process on the box before
  trusting a `discoverable`.
- Tests: `ndi_discover_tests.rs` (name, Dante, the listing chosen — any
  Dante entry —, the grace and the 3-read loss on the monotonic clock,
  `stale`, the return, the Dante fault's start / clear / loss / return,
  one read through the mock),
  `api/program_tests_ndi.rs` (the route block + the reason's precedence,
  `get_program_names_a_dante_listing_as_a_fault`),
  `source_finder_mock.rs`, `e2e/ndi-health-gate.spec.ts`.

## `SP-program`'s port is pinned across a restart (#196)

DistroAV's genlock build reconnects a stale source BY URL with the PINNED
previous port (`reset_ndi_receiver: connect BY-URL '10.77.9.201:5970'`), and
the NDI runtime hands each `send_create` the next free TCP port in creation
order. `SP-program` is the only sender, so (#357) the `ndi-runtime`
supervisor waits (≤ 10 s) until the previous span or instance has released
the span (`startup_pipelines::wait_for_program_ports_blocking` →
`wait_for_ports_free` + `ndi_ports_free` over `ndi_port_range(NDI_SENDERS)`
= 5961, SP-program's own sender port) before it publishes a span, and the
sender is made on it: a restart or a re-init gets the same port again. A
span still busy after the bound is a WARN naming the busy ports, never a
blocked start. #240: the base 5960 is this process's own NDI runtime
listener (`NDIlib_initialize` runs when the engine starts, BEFORE the
wait), so it is never free to probe, and the ports past the senders belong
to other NDI processes (cg OBS: 5962 + 5963). Either one in the span made
every start wait the full 10 s before SP-program, VBAN and ASIO started
(63 of 63 starts since 8.10.2026; then `busy=[5960]`). Read the owners
with `Get-NetTCPConnection -LocalPort 5960,5961,5962,5963 -State Listen`. The pure pieces are Linux-tested in
`startup_pipelines.rs`. The port moves ONCE, at the 0.71.0-dev.16 deploy that
retires the per-playlist senders (they took the ports before it): see "The
cutover" below.

- **GOTCHA — `NDIlib_send_get_source_name().p_url_address` is EMPTY for a
  local sender** (#196): a sender's own `host:port` is not readable from the
  sender side; read it on a receiver (or with `NDIlib_find`, which the NDI
  input's source list uses, `ndi-input.md`).
- **The stored `ndi_source_name` host case MUST equal the advertised name**
  (#173): NDI advertises `"<HOST> (<stream>)"` with `<HOST>` = Windows
  `COMPUTERNAME` (`RESOLUME-SNV`), NOT `hostname` (lowercase). DistroAV's
  re-match after a sender re-announce is case-sensitive, so a cg OBS input
  stored with the lowercase host never re-attaches. The A/V gate's probe
  input is named from `COMPUTERNAME` for exactly this reason.

## The cutover (0.71.0-dev.16) — what a deploy of lane 3 changes outside SongPlayer

- **cg OBS's `sp-*` inputs lose their senders.** `SP-slow`, `SP-fast`, … no
  longer exist, so those inputs (and their scenes) show black. DistroAV's
  `ndi_behavior` 0 is KEEP_ACTIVE, and cg OBS's genlock build forces it on
  every input with `genlock_fifo` on (the default,
  `camera-box/vendor/distroav/src/ndi-source.cpp`): those inputs keep
  receivers whether shown or not, and the genlock build reconnects a stale
  source BY URL to its pinned port. The input pinned to the port `SP-program`
  now takes would land on `SP-program`: it would show the program inside an
  `sp-*` scene (a picture loop if cg OBS shows that scene while "OBS manuál"
  is on program) and count as a receiver of `SP-program` (masking a lost
  Presenter / strih / stream). Required BEFORE the lane-3 commits reach
  `dev` (main session / owner, never the E2E): a push to `dev` deploys AND
  runs the post-deploy E2E at once, and both its dark gate and the A/V
  gate's receiver-rise wait read `SP-program`'s receivers, so a stale input
  that lands on the new port fails or masks them on the very first run. Set
  every stale `sp-*` input's `ndi_source_name` to `""` (an empty source
  stops a DistroAV receiver), then after the deploy check
  `GET /api/v1/program` `health.connections` = the real consumers. NEVER
  remove those scenes (release 0.71.0 review): Companion's playlist buttons
  and the post-deploy suite found a playlist by its `sp-*` scene NAME in
  the facade's forwarded list. (#410: the facade is deleted; Companion's
  module and the suites cut by source id, the suites' scene names come from
  SongPlayer's own catalog, `e2e/program-cut.ts`.)
- **`SP-program`'s port moves once** (it used to be created after the
  playlist senders): its consumers (the Presenter, strih, the stream)
  reconnect to the pinned OLD port and must re-resolve; confirm each one
  shows `SP-program` again after the deploy.
- The owner's rule (5.10.2026): name every consumer still on an old source
  and ASK him to re-point it, never assume.

## One restart per push (#196 round 2)

The Deploy job starts SongPlayer; the post-deploy E2E job used to restart it
AGAIN. `/api/v1/status` carries `uptime_s` (`crate::process_start`, marked at
the top of `lib::start`), and the E2E "Restart SongPlayer" step SKIPS the
restart (`exit 0`) when the running process reports the deployed `VERSION`
(the Deploy job's output, not the checkout) AND `uptime_s < 600` — i.e. it IS
the fresh Deploy-started process — logging which branch it takes. Nothing
else is asked (#415: the `obs_connected` condition went with cg OBS).

## No OBS on resolume-snv (#415, the owner 22.12.2026)

cg OBS on that PC is off for good. Nothing in `ci.yml` or in a post-deploy
suite that runs there may start OBS, wait for it or talk to it, and
`scripts/tests/test_no_obs_on_snv.py` pins it. `obs_connected: false` is the
normal state there. PP still has a cg OBS: `e2e/obs-driver.ts` serves only
`post-deploy-pp.spec.ts`.

## #410 deleted the #213 remote control's path through the OBS client

`ObsCommand::Remote` and its forwarder (`obs/remote_call.rs`), the raw event
broadcast `ObsEvent::Raw` (the engine's `obs_event_tx`) and the Scenes (4)
subscription went with the obs-websocket facade (`control-api.md`): the
client sends the title text and keeps `ObsState`, nothing else. Do not bring
any of them back.

## Mutation gate: `obs/**` is EXCLUDED

`ci.yml` runs `cargo mutants --in-diff` with `obs/` excluded
(`.cargo/mutants.toml`) — pure logic in `obs/` is NOT mutation-scored (still
unit-test it, but survivors there won't fail CI). Code in
`playback/ndi_health*.rs` **is** scored: every new non-`mutants::skip` fn
there needs tests that kill its mutants.

## E2E dark gate (post-deploy suite) — on `SP-program` (#127, #221 B4 step 6)

`post-deploy.spec.ts` "SP-program has a live NDI receiver — the program is not dark" polls `GET /api/v1/program` (≤ 60 s, no scene switch) until `programReceiverVerdict` says `ok`: a source on program, `health.connections > 0`, the server's `degraded_reason` `null`, and (#305 item 3) `ndi.discoverable.state` `discoverable`. `connections`: `>0` live, `0` dark (also right after a start, before the sender's first poll, when the server names no reason yet), `<0` no valid reading (the SDK's error value) — keep polling on both; `source: null` = nothing on program, a failure too. `post-deploy-dabing.spec.ts` asks the same of SP-program next to "the Dabing pipeline is up" (the dub takes the program). Pure decision logic lives in `e2e/ndi-health-gate.ts` (unit-tested by `ndi-health-gate.spec.ts` in the ubuntu **mock** suite — a `test()` that never touches `page` runs with no browser/box). Keep the baseline-scene discipline (CLAUDE.md "E2E must not switch to disruptive OBS scenes").


## cg OBS's program is NOT read any more (#221 L6)

Design record 5873773896 §1g "L6": SongPlayer's own program drives playback
(L4b), so the OBS client's scene detection is DELETED, not kept as a
fallback — do not bring any of it back: `obs/scene.rs`, `obs/scene_poll.rs`,
the connect-time `GetCurrentProgramScene` read, `ReaderMessage::SceneChange`,
`obs/snapshot.rs` (`ObsSnapshot`), `obs/transition.rs`, `ObsState.{current_scene,
active_playlist_ids, lookup_failed, transition}`,
`text::get_current_scene_request`, and their tests and `FakeObsServer`
pieces.

What the client still does (`obs/mod.rs` module doc): the title text and
`ObsState` = `connected` (`/api/v1/status.obs_connected`) + the #154
stream/record state. The identify subscribes Outputs (64: #154) alone =
`EVENT_SUBSCRIPTIONS` (64, pinned in `mod_tests.rs`; #410 dropped Scenes,
which only the facade read).
The dashboard's connect-time `ObsStatus.active_scene` is SP-program's scene
(`program_scene_name`), never cg OBS's.

- **The connection's helper tasks are reaped** (#218 review round 4): every
  helper goes through `spawn_helper(&mut spawned_tasks, …)`, which first
  `try_join_next`s the finished ones (a `JoinSet` keeps a finished task until
  joined, and the connection loop never joins: one helper per title text)
  and WARNs a helper that panicked. Never call `spawned_tasks.spawn`
  directly.

## Reading the health snapshot's `state` — `Playing` already means "on program" (#154)

`handle_health_snapshot` RECONCILES the pipeline-reported state before
storing it: a pipeline that is `Playing` but whose scene is NOT on program
(`scene_active == false`) is stored as `Paused`. So a consumer that reads
`NdiHealthRegistry::snapshots()` and checks `state == PlaybackStateLabel::Playing`
is already getting "a playlist is playing AND it is on program". The #154
lyrics idle gate relies on exactly this (`lyrics/idle_gate.rs::any_playing`).
Read the registry in-process (the engine already holds the `Arc`); never
HTTP-loop `/api/v1/ndi/health` back to your own server.

## Post-deploy A/V gate (#147) — lipsync + audio dropouts on the REAL output

**Rule: no change to decode, pacing, the mixer, NDI or the audio path merges
unless this gate is green.** The owner saw a major lipsync regression while
every other gate was green. This gate is the one that measures a real output
end to end. Until #221 B4 step 6 that was what the wall took (cg OBS's
program); since #221 lane 3 it records SongPlayer's PROGRAM, `SP-program`,
the output every consumer takes, and since #415 with its own recorder, so no
OBS takes part.

- **Where it runs:** `e2e/post-deploy-av-sync.spec.ts`, inside the E2E job's
  "Feature-level Playwright (post-deploy spec)" step (`post-deploy.config.ts`
  matches `post-deploy*.spec.ts`).
  - It parks the program on the shared baseline scene
    (`e2e/obs-baseline-scene.ts`, "The A/V gate's playlist" below) with a cut
    through SongPlayer's API (`e2e/program-cut.ts`), proves the playlist is
    PLAYING with `/api/v1/ndi/health` (`state=Playing` AND
    `frames_submitted_last_5s > 0`) and that `/api/v1/program.source` is that
    playlist (`programCarriesBaseline`), and sets the SONG faders to unity.
  - Per take: the playing video → the recorder, 20 s → the playing video
    again → the analysis.
- **The recorder (#415): `sp_program_recorder`, crate `crates/sp-recorder`**,
  built by Build (Windows) and handed to the E2E job as the artifact
  `sp-program-recorder` (`SP_PROGRAM_RECORDER`). It is not in the installer.
  - **Placement.** It takes the raw frames (`sp-ndi/src/capture.rs`,
    `NDIlib_recv_capture_v2`) and never FrameSync, which resamples and
    repeats. A picture stands at the slot its NDI timecode names, a sound
    block at that slot's sample. Both stamps come from the one wire edge
    (`submit_frame_at_boundary_owned`, `genlock.md`), so the axis shows the
    relation SongPlayer sends. The arrival time and order are not used: cg
    OBS once moved the sound by one picture, this cannot.
  - **Counting.** Every slot must hold one picture and exactly 1600 samples.
    `missing`, `short`, `doubled`, `out_of_order` and `off_grid` are counted
    and listed with their time. Any one keeps the take from passing and is
    never repaired (a hole stays a hole, silence in the sound).
  - **Faults the output did not make** (`excuseOf`, `e2e/av-sync-recorder.ts`):
    the take is `cannot_measure`, names the cause and is taken again. A single
    fault that neither explains fails the take at once.
    - The recorder's own losses, counted from the first picture and sound on:
      `receiver.video_dropped` / `audio_dropped` (the SDK, not read in time)
      and `queue_dropped` (the downscale runs on its own thread behind a queue
      of 15 pictures, `worker.rs`; a full queue loses the picture and counts
      it). They explain `missing` only, on their own side, and at most as many
      as were lost.
    - A step of the fleet clock (`clock.rs`, `clock_steps`): both sides jump
      between the same two slots AND arrival minus stamp moves by the size of
      the jump for good. SongPlayer relabels on a date step (`genlock.md`), so
      a boundary that was never sent leaves the same hole in both sides, but
      the arrivals then stay where they were, and the take fails. `left`
      counts the faults that remain once the step is taken back.
  - **`arrival` min / max ms** (arrival minus stamp). The arrival is read on a
    monotonic clock set to UTC at the start, so it never steps.
  - **File:** Matroska, raw I420 320×180 (luma in video range) + 32-bit float
    PCM, times in 100 ns; about 60 MB for 20 s. `A_PCM/FLOAT/IEEE` is the
    codec id ffmpeg knows.
  - **Exit:** 0 `clean`, 1 `faults`, 2 `failed` with its `reason` (no NDI
    runtime, no connection, no picture, no sound, an unknown format, NDI on
    the Dante network), 64 a wrong command line. One JSON object on stdout.
    `classifyRecorderRun` requires both to agree.
  - **Dante.** It starts NDI as SongPlayer's `ndi-runtime` does
    (`NdiLib::open` + `NdiRuntime::start`), so it inherits the PC's NDI config
    and firewall. It makes no sender and no finder: it connects to
    `ndi.discoverable.address`, refuses one in `--off-subnet`
    (10.77.7.0/24, `DANTE_SUBNET` in `e2e/av-sync-recorder.ts`) and reads its
    OWN UDP / TCP endpoints every second and once after the last frame; one in
    that subnet ends the take by name. The IPv6 tables count by the IPv4
    address a socket is mapped to. A report without that proof is refused. Not shown by it: a multicast
    packet from a wildcard socket (dstack's firewall group on the Dante leg
    blocks those).
  - **Process.** `windowsHide`, BELOW_NORMAL (set by itself and by the gate),
    `--max-seconds` ends it from its own thread even when an SDK call hangs,
    and `afterAll` kills it.
  - **What it cannot see, unlike OBS:** a fault inside a consumer's receiver
    (buffering, pairing, resampling), and frames that arrive late with right
    stamps (read `arrival`).
  - **A true zero offset does not read 0.** A picture is held for its whole
    source frame, so the measurement sits half a source frame low: −17 ms at
    30 fps, −21 ms at 23.976 / 24 fps, −24 ms at 25 fps blended (#251)
    (measured with synthetic takes through the real SDK and analysis,
    22.12.2026). All inside 40 ms.
- **Takes (max 3).** A take is repeated only in these cases:
  - `/api/v1/mix` shows a different `video_id` after the take (then there is
    nothing to compare, but a stamp fault still counts, `takeVerdict`);
  - every stamp fault has a cause outside the output (above); the song stays;
  - the result was `cannot_measure` with `unmeasurable_sides == ["video"]`
    (the picture alone: a still or overlaid video). Then the playlist is
    `/skip`ped to the next song first. The skip moves the playlist position
    and is not undone.

  The last take must pass, whatever kept it from measuring. A `fail` is never
  retaken. Neither is an audio-side `cannot_measure`, which
  can be a real audio fault. A retake starts only while a worst-case take
  still fits the test's time (`RETAKE_BEFORE_MS` = `TEST_TIMEOUT_MS` −
  `WORST_TAKE_MS` − 10 s). `classifyAvSyncRun` requires the analysis' JSON and
  exit code to agree; missing JSON is `error`, not a verdict.
- **Evidence:** a take is recorded into the Playwright output dir
  (`av-sync-evidence/take<N>.mkv`, with `.recorder.json`, `.av_sync.json` and
  `.av_sync.stderr.txt`; `e2e/av-sync-evidence.ts`). A pass, or a take
  discarded because the song changed, is deleted, and a file that stays fails
  the test. Anything else stays: the step "Upload post-deploy Playwright
  report on failure" uploads it for 7 days, only when the JOB fails. The repo
  is PUBLIC, so anyone can download those 20 s of program picture and sound.
- **`afterAll`** first sets `tornDown` (Playwright does not cancel a
  timed-out body, so the body then starts nothing more), kills a running
  recorder or analysis (`taskkill /T`: python's ffmpeg children hold the file
  open), restores the faders, then the program scene. Each step runs in its
  own try/catch, and the errors are asserted together at the end.
- **Original sidecars:** `/api/v1/playlists/{id}/videos` has NO `file_path`.
  The pair is resolved from the cache listing by
  `*_{youtube_id}_normalized[_gf]_{video.mp4|audio.flac}`
  (`resolveSidecars`). Exactly one complete pair must match, otherwise the gate
  throws.
- **Analysis:** `scripts/av_sync_check.py` runs under the gate's OWN venv
  (`SP_AVSYNC_PYTHON` = `C:\ProgramData\SongPlayer\e2e\avsync_venv\Scripts\python.exe`)
  with the bundled ffmpeg (`SP_FFMPEG`). Only numpy is needed. #221: never
  the lyrics venv — SongPlayer may reinstall its packages at startup, and a
  numpy replaced mid-analysis failed CI run 36475215084 (`No module named
  'numpy.fft'`). The E2E step "Prepare the A/V gate's own Python (#221)"
  creates the venv once and verifies it every run (numpy pinned to the
  Eval Checks version, 2.1.1; `av_sync_check.py --help` must start and
  `import numpy, numpy.fft` must succeed: numpy 2 loads `numpy.fft` lazily
  and the scripts use it only inside functions, so `--help` alone never
  imports it; `C:\Program Files\Python312` is required, no PATH fallback). A new
  import in `av_sync_check.py` / `av_sync_drift.py` / `av_sync_warp.py`
  must be added to that step AND to the Eval Checks pip line. The box has
  no ffprobe, so stream start times and frame sizes come from ffmpeg's own
  `showinfo`/`ashowinfo` pts.
  - **analysed part (#268; the gate does not use it since #415, its recorder
    has nothing to settle):** `--analysis-start-s S` (≥ 0; 0 = the whole
    recording, as before) cuts everything before S from every verdict
    input:
    - the audio alignment, the warp and the dropout scan;
    - the picture: decoded from an input seek, then cut by pts, because
      ffmpeg also returns the frame on screen at the seek point;
    - the segment profile.

    Less than 10 s left (`MIN_ANALYSED_S`) is a named analysis error. JSON:
    `analysis_start_s`, `recording_s` (the whole recording), `analysed_s`;
    the summary line carries `analysed_from_s=`. Measured locally: a 65 s
    take analysed from 45 s took 8.2 s against 6.8 s for a 20 s take (the
    head's video is never decoded). The box took ~10.5 s for a 20 s take
    (`ANALYSIS_TIMEOUT_MS` 60 s).
  - **audio:** 8 kHz mono FFT cross-correlation, normalized by local energy,
    searched over the whole song. corr must be ≥ 0.9.
  - **video:** 64-wide gray frames, cropped to the content box computed from
    the source aspect (1920×960 in a 1080 canvas → rows 2:34 of 36). The
    offset is a GLOBAL alignment: the shift (1 ms grid, ±1 s around the audio
    offset, clamped to the decoded video span) that maximizes the mean
    per-frame score, with sample-and-hold frame timing.
    - The median match must be ≥ 0.95, and the contrast (peak minus the
      curve's median) must be ≥ 0.002.
    - Do NOT "simplify" back to a per-frame argmax median. On static or
      lyric-video frames every candidate ties at ~1.0, and those frames score
      highest, so the "above-median" filter keeps them. The median then
      collapses toward the window centre (the audio offset, A/V ≈ 0 →
      false PASS) or toward the window edge. The pytest
      `test_mostly_static_lyric_video_still_measures_the_true_offset` pins
      this.
  - **dropouts:** a **10 ms RMS window sliding at 1 ms**. A window is a
    dropout when rec RMS < 15 % of `level` × the original's RMS while the
    original is loud. Overlapping windows, and runs less than 50 ms apart,
    merge into one event.
    - **Detection floor: 11 ms.** Any gap of at least window + hop contains
      a whole window at any phase.
    - Why not blocks: the manual method used 50 ms blocks, and a
      grid-aligned block misses a lost 10–50 ms NDI buffer. At 50 ms a 40 ms
      silence read `pass`; at a fixed 10 ms grid a 12 ms gap was missed 14
      times in 20. Both are review findings.
    - `level` = `max(|LS gain|, median rec/orig RMS ratio over loud
      windows)`. The RMS ratio is immune to a sub-sample lag, which shrinks
      the phase-coherent LS gain and would blind the detector.
    - "Loud" = above `max(0.1 × median window RMS, −45 dBFS)`: within 20 dB
      of the take's level and above near-silence.
      - The window counts only if the original is that loud in EVERY 2 ms of
        it (a minimum sub-window RMS). A window that clips the edge of a hard
        onset is never judged against a recording one sample late (review:
        66 false events without this).
      - No percentile term: `min(p20, …)` skipped an audible passage 12 dB
        under the take's level (review finding). A lost buffer there must
        still fail, even if an OBS gate caused it.
      - The absolute floor (the sidecars are −14 LUFS) keeps rests, fades
        and what an encoder rounds to zero out.
    - Glitch statistics (relative error > 0.8) stay on 50 ms blocks, and
      blocks holding a dropout are excluded.
    - The first/last 100 ms are not classified. Older ffmpeg (6.1) decodes
      the AAC priming of an mkv (`start_time` −0.021 s) as silence at sample
      0.
    - Output: `dropouts.dropout_count`, `dropout_ms`, and `dropout_events`
      (a list of `{start_s, ms}`).
  - **verdict order:** each result is trusted only as far as its own side was
    measurable.
    1. Audio unmeasurable → `cannot_measure` (sides `["audio", …]`).
    2. Any dropout → `fail`, even when the picture is unmeasurable. A still
       or overlaid picture must never turn a lost buffer into a retake.
    3. Picture unmeasurable → `cannot_measure` (sides `["video"]`); A/V is
       not judged.
       - An EXCEPTION in the picture step (probe, decode, crop, no-shift)
         is side `["video_error"]` with the error as the only reason and
         `av_ms: null`. Dropouts already found still decide step 2.
       - A `video_error` is deterministic (a bug), so it is NEVER retaken.
         Only `["video"]` is retaken.
       - An audio-step exception is `cannot_measure` with sides
         `["error"]`, and is never retaken.
    4. |A/V − expected| > 20 → `fail`, else `pass`. `expected_av_ms` (#415) is
       what the same song reads in perfect sync (`av_sync_expected.py` builds the
       pictures the pacer shows and measures them the same way): about -17 ms at
       30 fps, -23.5 at 25. Three songs on resolume-snv, 23.12.2026: error 0.0 ms.
       A change of the pacer's pick or blend must be copied there.
  - **letterbox crop:** the original is cropped (`source_crop`) to exactly
    the grid cells the recording keeps before scaling. A letterbox edge
    inside a cell would otherwise skew the geometry by up to one cell.
- **ffmpeg window decode: `-copyts` with `-ss`/`-t` as INPUT options
  (before `-i`).**
  - With an OUTPUT `-t` under `-copyts`, the duration counts from 0, not from
    the seek point. In the first local run that cut the window to 109 of ~570
    frames.
  - It also drops frames that `showinfo` had already logged, so the pts count
    no longer matched the frames (114 vs 109).
  - Frame times always come from `showinfo`/`ashowinfo` `pts_time:`, and the
    script checks that the frame count equals the pts count.
  - Keep `-fps_mode passthrough` so rawvideo never duplicates or drops frames.
- **Never hardcode the AAC priming subtraction.** ffmpeg 6.1 OUTPUTS the
  priming samples: sample 0 is at −0.021 s. The BtbN master build the box
  downloads (`tools.rs`, checked 24.9.2026) SKIPS them: sample 0 is at 0.000.
  The script reads sample 0's time from `ashowinfo`, so both measure right.
  A fixed "subtract start_time" would be off by 21 ms on the box.
- **Verdict / exit:**
  - `pass` (0): |A/V − expected| ≤ 20 ms and 0 dropouts.
  - `fail` (1): |A/V − expected| > 20 ms or any dropout.
  - `cannot_measure` (2): low corr, match or contrast, or an analysis error.
    It FAILS the job and is never a skip.
- **Reading the output:** the CI log shows the full JSON and one line:
  `AV-SYNC status=… analysed_from_s=… av_ms=… audio_corr=… rate_ppm=… fit_residual_ms=…
  warped=… video_match=… video_contrast=…
  dropouts=… dropout_ms=… glitches=… drift_ms_per_10s=… max_step_ms=…
  step_at_s=… outlier_steps=… windows=<used>/<total> reasons=[…]`.
  - `av_ms` > 0 means audio AHEAD of picture. `audio.offset_s` and
    `video.offset_s` are `orig_time − rec_time`.
  - `video.plateau_ms` is the video's resolution. With continuous motion it
    is up to one source-frame period when source and recording frame rates
    are equal. With sparse cuts it is up to one period of the coarser clock
    (33 ms at 30 fps). So ~±17 ms of the measured A/V is quantization.
  - `dropouts.dropout_events[].start_s` and `glitch_times_s` are recording
    times. Glitches (relative error > 0.8, not silent) are informational only.
  - `audio.second_corr` is the best audio match more than 0.5 s away from
    the peak. A repeated chorus can come close to `corr`. A wrong peak then
    shows up as a low video match (`cannot_measure`), never as a false pass.
  - Baseline on 24.9.2026 (manual): A/V +13 ms, corr 0.997, match 0.999,
    0 dropouts.
  - **`settle` (diagnostics, #268)** profiles the WHOLE recording, the
    head included. Each 2 s row holds the warp's 0.25 s local lags, searched
    ±100 ms around the analysed part's alignment:
    - `windows`: how many of its 8 windows matched;
    - `dev_ms`: their mean, i.e. how far the audio sat from the settled
      alignment;
    - `rate_ppm`: their slope (needs ≥ 3 windows).

    A receiver that still slews reads ~±1000 ppm, a settled one ~0. The
    gate's own recorder (#415) must always read ~0.
  - **A smooth slew is NAMED (#268).** It goes right after the audio reason:
    `the audio slews smoothly at ±N ppm through the analysed part (median fit
    residual …; the warp takes <= 200 ppm): the recorded audio had not
    settled`.
    - The rule (`audio_slew_note`): |rate| > 200 ppm AND the median
      |residual| ≤ 0.5 ms, the warp's own bounds.
    - A step leaves the median at ~step / 4, so it is never named.
    - `fit_residual_median_ms` is in the JSON next to the max.
    - Limit: at 1000 ppm the one-lag global search can land on a noise peak
      (run 38412602549). The fit then finds no window, so nothing is named,
      and the `settle` rows are empty too.
    - Offline on both #268 takes the global lag was right and the slew was
      named: −1000 ppm (median residual 0.019 ms) and +1000 ppm (0.015 ms).
- **Clock-rate drift is COMPENSATED before the audio verdict (#147,
  `av_sync_warp.py`).** SongPlayer's genlocked output and the OBS audio clock
  that recorded the program until #415 ran at slightly different rates (the
  recorder has no clock of its own: a rate read now is SongPlayer's). Push run
  36081072389 recorded the ORIGINAL with a perfectly smooth +16.8 ppm walk:
  −3.35 → +12.43 samples at 48 kHz over 19.6 s, local corr 0.985–0.999, no
  steps. Correlated at ONE lag, those 0.33 ms decorrelate everything above
  ~1 kHz at SR 8 kHz: corr 0.84 → `cannot_measure`, and the fixed-lag scan
  reads 89 "glitches". The playback was fine. So `analyze_audio` works like
  this:
  - It keeps the global lag.
  - It fits `deviation(i) = a + b·i` over 0.25 s windows. Each window gets a
    normalized xcorr searched ±50 ms, and the peak is refined by sinc
    interpolation to 1/64 sample.
  - When |rate| ≤ 200 ppm AND the max window residual ≤ 0.5 ms, it resamples
    the original onto the recording with a Blackman-windowed sinc. It never
    uses `np.interp`: linear interpolation attenuates the band the gate
    checks.
  - corr, the dropout scan and the glitch scan then run against that WARPED
    original. `audio.offset_s` (and so `av_ms`) is the fitted offset at the
    recording's MIDPOINT, which matches the picture's global alignment.
  - A step/slip (it cannot fit a line), > 200 ppm, or < 8 measurable windows
    stays UNWARPED. The old one-lag analysis then decides, and
    `rate_ppm`/`fit_residual_ms` are reported as the fault sign. A real
    resync still fails.
  - JSON: `audio.rate_ppm`, `fit_residual_ms`, `fit_windows`, `warped` and
    `corr_unwarped`.
  - Offline on the evidence take: corr 0.833 → 0.996, glitches 99 → 0, rate
    +16.68 ppm, residual 0.007 ms.
  - Thresholds are UNCHANGED: 0.9, 0.8, the dropout rules and 40 ms.
  - Tests: `test_av_sync_warp.py`. It uses an ANALYTIC tone-sum original, so
    a drifted recording is exact at every sample and independent of the warp
    under test. Never build a drift fixture with the warp itself.
- **Per-segment profile — drift vs jump (diagnostics only, #147).** One
  whole-take A/V number cannot tell a clock that drifts from a resync that
  jumps. Release run 36068121677 read av_ms 60.5, corr 0.899 and glitches
  only from 12.5 s. The JSON therefore carries two extra fields:
  - `segments` (`segment_profile` in `av_sync_check.py`): one row per 2 s
    window of the recording. Each row has:
    - `t_s` / `t_end_s`: the window, in recording time;
    - `audio_offset_s` + `audio_corr`: that window's audio cross-correlated
      against the original, searched ±300 ms around the global audio offset;
    - `video_offset_s` + `video_match` + `video_contrast` +
      `video_plateau_ms`: the same global video alignment, restricted to the
      window's frames, ±300 ms around the global video offset;
    - `video_ok`: contrast ≥ 0.002 AND a plateau no wider than 1.5 frames
      of the COARSER frame clock (source or recording). A 60 fps source
      recorded at 30 fps resolves only 33 ms, so the limit is 50 ms, not
      25 ms. A still or nearly static shot fails it: with a flat curve, or
      a wide plateau whose edges drop only at the search limits (e.g.
      233 ms), the window's video offset is just the plateau centre. That
      can be tens of ms off, so its `av_ms` is not a measurement;
    - `av_ms` and `errors` (why a side is `null` there: silence, no frames,
      no shift).
  - `drift` (`drift_and_step` in `av_sync_drift.py`): fitted over the GOOD
    windows (`windows_used` of `windows_total`). A good window has
    `audio_corr ≥ 0.8` and `video_ok`.
    - `drift_ms_per_10s` is the least-squares slope of `av_ms`.
    - `max_step_ms` is the largest `av_ms` change between neighbouring good
      windows. `step_gap_s` is `[end of the earlier, start of the later]`
      window, and `step_at_s` its middle.
      - A zero-width gap means the jump is on that window boundary. A jump
        inside a window lands on one side of it.
      - A gap one window wide means the straddling window was excluded.
      - A wider gap means several windows were excluded: the jump is
        somewhere inside the gap, not necessarily at its middle.
    - `outlier_steps` counts the LASTING outlier steps. An outlier step is
      ≥ 20 ms and ≥ 3× the median step. It is lasting unless an adjacent step
      undoes it (their sum is < half of it): the two edges of a one-window
      spike cancel.
    - The fit gets its own step term there (`step_modeled: true`) only when
      that step is the ONE lasting outlier and each side keeps ≥ 2 good
      windows. The fit is `level + slope·t + step·[t ≥ t_k+1]`, with the
      slope fitted jointly. Results:
      - A drift followed by ONE resync reads its own slope plus the step,
        e.g. −5 ms/window with a pull-back reads −25 ms/10 s. This is the
        typical fault shape, a one-cycle sawtooth.
      - A jump next to one bad window is still a jump.
      - A steady drift (equal steps) and a one-window spike, anywhere
        (including next to an end window), are never split.
      - **`outlier_steps ≥ 2`** (two resyncs: out and back, same direction,
        or periodic) means no step is modelled, and the slope is NOT a clock
        drift. Out and back reads ≈ 0, and two same-direction jumps read
        ~+80 ms/10 s. Read the per-window `av_ms`.
    - A jump in the first or last good window cannot be modelled. It shows
      as `max_step_ms`, and it bends the slope.
    - A resync close to the 20 ms floor reads bimodally under per-window
      noise. With ±5–7 ms, a −5 ms/window drift plus a 30 ms pull-back
      (a raw step of 25 ms) is modelled in ~75–85 % of takes. Otherwise it
      reads ≈ −4 instead of −25 ms/10 s. Near the floor, read the rows.
    - `coverage_low: true` means fewer than 70 % of the windows are good.
      The fit then describes only part of the take.
  - How to read it:
    - **Steady drift** (an unsynchronized clock, #148 / #55): a slope, small
      equal steps, `step_modeled: false`. 50 ms over 20 s reads ≈ 25 ms/10 s.
    - **Jump / resync:** `step_modeled: true`, `max_step_ms` ≈ the jump at
      `step_at_s`, slope ≈ 0.
    - **Constant offset** (e.g. a fixed latency): slope ≈ 0, no step, every
      window's `av_ms` ≈ the global one.
    - **A window with low `audio_corr`** is either where the audio itself
      changed (glitches, a gap: compare its `t_s` with `glitch_times_s`) or
      a drift fast enough to smear the window (next point). Its raw
      `av_ms` is still in `segments`: when `coverage_low` is set or the low
      windows sit at one end, read their `av_ms` trend. The fit leaves them
      out, so a drift that STARTS mid-take can read "no drift, no step" over
      the good windows alone.
  - Per-window `av_ms` jitters by a few ms when the picture has few cuts:
    a 2 s window has far fewer frames than the whole take. Read a trend
    over several windows, not one window.
  - **Limit, measured on the pytest fixture (25.9.2026):** a drift smears
    the alignment inside ONE 2 s window by ±(ppm × 1 µs). How much smear
    the per-window correlation survives depends on how high the audio's
    energy goes. Values are median window corr and good windows of 10:
    - white noise up to 4 kHz: 50 ppm → 0.83 (6), 100 ppm → 0.62 (0);
    - noise up to 2 kHz: 100 ppm → 0.86 (10), 200 ppm → 0.68 (0);
    - noise up to 1 kHz: 200 ppm → 0.90 (10), 300 ppm → 0.82 (8),
      500 ppm → 0.61 (0);
    - noise up to 500 Hz: 500 ppm → 0.87 (10).

    Whenever windows are used, the slope is right: e.g. 1 kHz at 300 ppm
    reads 3.0 ms/10 s. The pytest
    `test_a_realistic_clock_drift_on_music_band_audio` pins 1 kHz at
    100 ppm.

    Music at 8 kHz carries most of its energy below 1 kHz. A clock error of
    a few hundred ppm can still push bright material under 0.8. `drift` then
    stays `null` (or `coverage_low`) instead of fitting a slope through
    windows that do not match. Read the raw per-window `av_ms` then.
  - The verdict and its thresholds do not read these fields. A profile
    error is reported as `drift.error` and on stderr, and never moves the
    verdict.
- **Tested:** the pure functions are covered by pytest on synthetic click-train
  plus flash-frame fixtures in Eval Checks (numpy only).
  - The segment profile (`test_av_sync_profile.py`) uses bass-band noise and
    a moving picture. It covers:
    - drift, a jump, in-sync, and a realistic 100 ppm drift on 1 kHz audio;
    - drift + resync, two resyncs (`outlier_steps` 2), spikes, and the
      end-window guards;
    - an excluded low-corr window, and coverage;
    - still and nearly static windows (not `video_ok`);
    - 60 fps (doubled and real) and 24 fps sources recorded at 30 fps
      (`video_ok`).
  - The recorder: `cargo test -p sp-recorder` (placement, counts, downscale,
    file, report). The gate's own decisions (`av-sync-recorder.spec.ts`,
    `av-sync-gate.spec.ts`, `av-sync-evidence.spec.ts`) run in the mock suite.
  - The settle (`test_av_sync_settle.py`, #268) covers:
    - the analysed part and its frames;
    - a take whose first 30 s slew at −1000 ppm passes from 30 s and reads
      `cannot_measure` whole;
    - the `settle` rows;
    - the slew note: named at 1000 ppm, not for a step, a warpable rate or
      no fit;
    - `main`'s option.

    Its analytic original is MUSIC-band (60–1000 Hz). At 1000 ppm a flat
    60–3400 Hz band puts 0.25 s windows at corr 0.58–0.70, on the warp's 0.6
    floor, which no recorded take does (0.98–0.995).
  - `scripts/tests/conftest.py` puts `scripts/` on `sys.path`, as on the
    box, so a script's sibling import (`av_sync_check` → `av_sync_drift`)
    resolves when a test loads the script by file path.
  - The ffmpeg I/O layer is untested in CI by design, because that job has no
    ffmpeg. It was checked locally against ffmpeg-muxed mkv and mp4 AAC
    "recordings" with known offsets (+120 → 116, 0 → −3/−4, −80 → −83 ms,
    and an 85 ms zeroed stretch → a dropout), with both ffmpeg 6.1 and the
    BtbN master build.
  - The real ffmpeg path of the profile was checked locally (ffmpeg 6.1,
    25.9.2026). The original was a testsrc2 1920×960 at 25 fps plus pink
    noise low-passed to 1.5 kHz. The recording was an mkv letterboxed to
    1080 at 30 fps, AAC, whose audio jumps +60 ms at rec 12 s. The result:
    - windows 1–6 read −17.0 ms and 7–10 read +43.0 ms;
    - every window had corr ≥ 0.98 and a 6 ms video plateau;
    - `max_step_ms=60.0 step_at_s=11.979 step_modeled=true`, drift 0.0;
    - the whole-take verdict was `cannot_measure` (corr 0.596), as on the
      release run.
- **Blind spot:** the reference is the sidecar pair itself. An offset baked
  into the sidecars at download/normalize time is invisible to this gate.
- **Unverified until the first box run:** the thresholds (0.95 match, 0.002
  contrast) have not been measured with the global method on a real OBS
  recording. Static overlays in the sp-slow scene (title text, logos) lower
  the match. Read the first run's `AV-SYNC` line before trusting a red or a
  green.
- **Do not "fix" a red gate** by raising 40 ms, lowering 0.9/0.95, or skipping
  on exit 2. Find what moved the audio or the picture.

## The A/V gate's playlist (#285, 1.11.2026)

The gate compares the program with the song's original sidecars, so it plays a
scene whose playlist has no gain or enabled EQ band (`pickFlatAudioScene`,
`e2e/obs-baseline-scene.ts`: `sp-slow`, `sp-worship`, `sp-presence`, then any
other flat one). The operator's ytslow at -21 dB + high-pass read as
`audio_corr` 0.669, `glitches` 396 of 400. The gate never changes his settings.
