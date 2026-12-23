---
paths:
  - "crates/sp-core/src/audio_outputs*.rs"
  - "crates/sp-core/src/audio_delay*.rs"
  - "crates/sp-server/src/playback/vban_timing*.rs"
  - "sp-ui/src/components/audio_outputs_delay.rs"
  - "e2e/settings-audio-delay.spec.ts"
  - "crates/sp-core/src/asio_resampling*.rs"
  - "crates/sp-server/src/playback/resample_quality.rs"
  - "crates/sp-server/src/playback/audio_out*.rs"
  - "crates/sp-server/src/playback/program_audio*.rs"
  - "crates/sp-server/src/playback/program_bus_audio*.rs"
  - "crates/sp-server/src/playback/vban_rate*.rs"
  - "crates/sp-server/src/playback/vban_out_tests_dest.rs"
  - "crates/sp-server/src/playback/vban_packet_tests_format.rs"
  - "crates/sp-server/src/playback/vban_packet_tests_legacy.rs"
  - "crates/sp-server/src/playback/asrc*.rs"
  - "crates/sp-core/src/dante_status*.rs"
  - "crates/sp-server/src/playback/dante_device*.rs"
  - "crates/sp-server/src/playback/dante_slots*.rs"
  - "sp-ui/src/components/audio_outputs_dante.rs"
  - "crates/sp-server/src/playback/asio_*.rs"
  - "crates/sp-server/src/api/audio*.rs"
  - "crates/sp-server/src/api/program_tests_outputs.rs"
  - "crates/sp-server/src/api/settings_tests_audio.rs"
  - "sp-ui/src/components/audio_outputs.rs"
  - "e2e/settings-audio-outputs.spec.ts"
  - "e2e/audio-outputs-gate*.ts"
  - "e2e/post-deploy-audio-*.spec.ts"
  - "src-tauri/resources/THIRD-PARTY-NOTICES.txt"
  - "crates/sp-server/src/audio_host/**"
  - "src-tauri/src/bin/sp-audio-host.rs"
  - "e2e/asio-spawn-gate*.ts"
  - "crates/sp-core/src/output_gain*.rs"
  - "crates/sp-server/src/playback/output_gain*.rs"
  - "crates/sp-server/src/playback/output_margin*.rs"
  - "crates/sp-server/src/api/settings_tests_gain.rs"
  - "sp-ui/src/components/audio_outputs_gain.rs"
  - "sp-ui/src/components/program_ndi_gain_field.rs"
  - "e2e/settings-output-gain.spec.ts"
---

# Program audio outputs (#233)

Spec `docs/superpowers/specs/2026-10-07-audio-outputs-asio-design.md`, shipped
in three lanes (lane 1: the output list + VBAN per destination; lane 3: the
ASIO output over `azo`). Lane 2's section (the drift servo, the ASRC) comes first, then lane
1's, then lane 3's (the ASIO output).

The full text of this rule is in `.claude/rules-reference/audio-outputs.md`, which is not loaded automatically: before you change this area, grep that file for the topic, or take the line number from the index, and read that section there.

## Index of the full text (line number: section)

- 10: A gain per output and for NDI `SP-program`'s audio (#403)
- 86: The timestamped-audio rebuild, step 4: `delay_ms` counts from the stamp, the one move of the stored lists, `hand_off_delay`, a VBAN hole, sound against silence, the end of a stopped output (VBAN tail, card fade-out), a Dante entry's `latency_ms`, an older build on the moved database (#289, #334)
- 182: The timestamped-audio rebuild, step 2: the audio side on its own thread (#289, design 6814927800 + 7180172596)
  - 190: The pacer hands each pair out at its commit
  - 195: **The bus decides once** (`ProgramCore::commit`, unchanged).
  - 203: The cut lead counts the sources' slot
  - 207: The `program-audio` thread
  - 214: **The sender** (`ProgramOutput::with_audio_line`) holds a job that came ahead to its stamp on its `SendClock` (`hold_to_stamp`; a job more…
  - 221: **Not moved in step 2**: a fill is still released on the sender's wall (the one clock domain), so its audio reaches the outputs at the…
  - 226: **Telemetry**: `health.audio {lead_slots, boundaries_ahead, margin_us_min (stamp − hand-off, µs, the window minimum; negative = after the…
  - 235: Telemetry that moved with it
  - 242: **Cost**: the hold is `SpinClock` (a sleep, then ~2 ms of spin per boundary on the `program-output` thread, ~6 % of a core); read the box's…
  - 245: The cut lead is per source
  - 252: **The lost-boundary count**: the ledger's program `coalesced` loss is `health.coalesced` + `audio.line.missing`, each lost boundary once…
  - 258: A start's pair arrives back to back
  - 271: The audio thread starts first
  - 273: The tests' `ProgramOutput`
- 279: The timestamped-audio rebuild, step 3: the servo with blocks a slot ahead: a late block = one faded silence, its lag drained whole, the cushion deleted, the late edge 11 slots, the margins (#289, design 6814927800)
- 358: The timestamped-audio rebuild, step 0: measure (#289, design 6814927800)
- 387: The drift servo and the ASRC (`asrc_servo.rs`, `asrc.rs`) — lane 2
  - 395: Since #285 step 3 the LAWS live in dstack-resample
  - 424: The stage is compiled in dstack-resample
  - 434: **The observation** (per block, on the program wall, 100 ns): when the block was handled, its boundary (stamp), the frames buffered for the…
  - 452: The latency target is two grid slots (66.7 ms, VBAN's send budget) + the entry's `delay_ms`, NOT the spec's "2–3 driver buffers".
  - 461: **camera-box's constants** (`camera-box/src/asrc_bench.rs`, `vendor/obs-studio/libobs/media-io/asrc-compensator.h`), pinned by…
  - 491: **Sign:** a POSITIVE correction makes MORE output per input (the card runs fast, or too little is buffered); rubato's relative ratio is `1…
  - 494: **The loop:** rate point per closed 1 s window = (mean handled − origin, mean consumed/rate − (handled − origin)); the OLS slope over ≤ 600…
  - 503: The owner's ruling (8.10.2026, #233 comment 6053850076; design 6054367985): the resampler absorbs a difference SMOOTHLY, by its ratio…
    - 510: Jitter never moves the output.
    - 514: A lasting offset is slewed by the ratio.
    - 530: **The calm zone** (`calm_zone_ms`): 1 ms, or half the driver's callback period when that is longer (2.67 ms at 512 frames / 96 kHz, SNV's…
    - 541: **The last resort** (dstack `Step::Recentre`): a block whose latency is under 38.3 ms (`HARD_FLOOR_100NS`, the splice's 5 ms hold + one…
    - 567: The first block's priming
    - 569: The status also shows `offset_ms` (the last window's latency less the target, positive = later) and `slew_eta_s` (`slew_eta_s`…
    - 575: The action's `recentre_100ns`: insert > 0, skip < 0 (priming or hard only); the window and the EMA restart; the regression is untouched…
  - 605: **The splice** (`Splice`, the priming and a hard re-centre ONLY): 5 ms fade out of the held tail, the silence or the skipped frames (a skip…
  - 611: **The ASRC** (`Asrc`): ONE rubato 5.0.1 `Async` band-limited sinc in the lane's measured setting (`asrc_params`, pinned by…
  - 640: The closed-loop simulation
  - 724: **Mutation shape** (a model with one switch per listed mutant kills every viable one): the fit centres x once and sums `dx·y` (a second…
  - 738: A possible redesign (not taken; main-session call):
  - 744: **rubato** `=5.0.1` (newest; MIT OR Apache-2.0; rust-version 1.87, CI builds on stable): its LICENSE-MIT, verbatim, is in…
- 753: The list (`audio_outputs_stamp`) and the network rate (`audio_network_rate`) — lane 1
- 825: Migration (first start, `audio_out_migrate.rs`)
- 850: The fan-out (`audio_out.rs`)
- 867: VBAN per destination (`vban_out.rs`, `vban_packet.rs`, `vban_rate.rs`)
- 917: Telemetry
- 936: Dashboard (`sp-ui` `audio_outputs.rs`)
- 1011: Live gates (`e2e/post-deploy-audio-outputs.spec.ts`)
- 1027: ASIO outputs (`asio_out.rs`, `asio_win.rs`, `asio_format.rs`, `asio_state.rs`) — lane 3
  - 1029: **The entry.** `type: "asio"`, `asio: {driver, channels: [left, right]}`, 0-based (the dashboard shows them 1-based through…
  - 1042: **azo 0.4.0** (main-session ruling 10, `default-features = false`: no `oneshot` host): `driver::Metadata::enumerate` reads…
  - 1059: **The worker** (`asio_out.rs`, `AsioWorker::step`, one thread per entry, `run_asio_worker`, NOT an MMCSS thread: it must never pre-empt the…
    - 1063: closed: open when the backoff allows (2 / 10 / 30 / 60 / 60 … s, a run of 60 s resets it, the count saturates); the driver's rate (admitted…
    - 1069: running: each block → `Servo::observe` (the ring + the splice's 5 ms hold, the splice's pending skip, the hand-off lateness, the card's…
    - 1077: open drops the blocks queued while the driver opened (stale by the open's duration; an INFO, never `blocks_dropped`), so the servo's first…
    - 1080: a driver that gives no clock
    - 1129: a card that ticks far off its driver's rate
    - 1210: close: a reset request or a buffer-size change (answered 0: never resized live), a rate change of 1 Hz or more (`sampleRateDidChange(0)` =…
    - 1226: a lost clock stays a lost clock: ONE predicate, `asio_state::lost_clock` (under 1 Hz), names a rate report (`close_reason`, through…
    - 1233: a close publishes the run's counters with it (`Closed::write`): a driver that never comes back still shows what the output did.
    - 1235: the backoff runs from the step that decided the close, not from the end of the release: a release that blocks for seconds reopens right…
    - 1240: one holder per driver in the process (`asio_hold`, `asio_win::HELD`): a device holds the driver's name before it reads the registry or…
    - 1249: the process exit does not wait for the release: the box stops SongPlayer with `taskkill /F` (every deploy, the scheduled task), which no…
    - 1255: every open, failed open and close is logged with the reason and the retry.
  - 1257: **The glue** (`asio_win.rs`, `#[cfg(windows)]`, excluded in `.cargo/mutants.toml`): 8 static callback slots, two per entry (a replaced…
  - 1304: **Status** (`outputs[i]`): `rate` = the driver's, `format` = its sample type, `latency_ms` = the servo's + the resampler's + the driver's…
  - 1330: Resync requests and the callback timing
  - 1374: **Dashboard.** "Pridať výstup ASIO" (waits for the driver list) adds an ASIO row on the first listed driver, channels 1 / 2.
  - 1409: **Tests.** The worker over a scripted `FakeDevice` (`asio_out_fake.rs`); every exact pin (the 5 436-frame ring after the card's callbacks…
  - 1428: **Live gate** (`e2e/post-deploy-audio-asio.spec.ts`, SNV's suite and PP's subset): DVS is registered — checked only while an enabled ASIO…
- 1457: The ASIO host process (`sp-audio-host.exe`, `crates/sp-server/src/audio_host/`) — #233, the spawn finding
  - 1459: **Why.** Measured on PP (11.10.2026, the ticket's ROOT CAUSE comment): every child process SongPlayer spawned — the 10-min playlist sync's…
  - 1471: The cause, measured after the host shipped
  - 1482: **Shape.** `sp-audio-host.exe` is a second `[[bin]]` of the Tauri package (`src-tauri/src/bin/sp-audio-host.rs`, three lines…
  - 1555: **The protocol** (`audio_host/protocol.rs`): one local named pipe per host start, `\\.\pipe\songplayer-audio-host-<SongPlayer's…
  - 1590: The clock across the pipe
  - 1611: **Lifecycle** (`client.rs::supervise`, `client_win.rs`, `restart.rs`).
  - 1636: **The host spawns nothing** — `audio_host/no_spawn_tests.rs` scans the host's code path (the bin, `mod.rs`, `host.rs`, `host_win.rs`, the…
  - 1647: **Tests.** `protocol_tests.rs` (every frame round-trips; malformed blocks, unknown kinds and JSON refused; the length checked before a…
  - 1679: **The live gate** (`e2e/post-deploy-audio-asio.spec.ts`, SNV and PP, third test; the decision in `e2e/asio-spawn-gate.ts`, unit-tested in…
  - 1695: **CI / packaging.** Build Tauri checks BOTH exes' embedded manifest for Common-Controls 6.0 and lists the NSIS installer with 7-Zip: no…
  - 1701: Box acceptance (MAIN SESSION OPS, PP; Defender off, above).
  - 1709: **Notices.** rtrb 0.4.0 (MIT OR Apache-2.0; its LICENSE-MIT has no copyright line, its Cargo.toml names the authors), azo 0.4.0 and azo-sys…
  - 1714: Start-up underruns (release review, item 1 of the closing lane): not pinned from the code, no counter change
- 1733: The SoundGrid loop check (`asio_loop.rs`, `asio_loop_search.rs`) — #233, 12.10.2026
  - 1735: **Why.** The owner's ruling (design comment "a SoundGrid loop check" on #233): PP's LV1 loops PP's SoundGrid outputs back to PP's SoundGrid…
    - 1742: **The entry:** `asio.loop_check: bool`, off when absent; sp-core's `AsioDest` writes it ONLY when on (`skip_serializing_if`), so every list…
    - 1750: **The taps** (`asio_win.rs`): `AsioDevice::tap_loop(LoopTaps)` (default no-op; the fake and the glue keep them) before `start`; the glue's…
    - 1765: **The thread** `loop-<id>` (`spawn_loop_thread`), started ONCE per output by the worker through its seam (`AsioWorker::with_loop_start`; a…
    - 1773: **The search** (pure): which input carries the sent L and which the sent R, the round trip to the exact frame (≤ 0.5 s, rounded down to a…
    - 1787: **The judge** (`verdict`, one predicate for the search and the blocks): a 256-frame block is blind when every tapped channel's sent side is…
    - 1798: **UTC:** an event's time is the drain's UTC less the frames after its first block, at the driver's rate — it lags the real moment by the…
    - 1802: **Status** `outputs[i].asio.loop` = `{state: off|searching|locked| no_return, inputs: [l, r] (0-based, null = none), delay_frames, gain_db…
    - 1810: **Known limits:** a strictly periodic program (a test tone) can lock a period off (the search keeps the first of equal lags), and the next…
    - 1815: **Tests:** `asio_loop_tests.rs` (a scripted loop at 8 kHz fed 10 ms a drain: the schedule, the lock, every verdict, runs, the slip…
    - 1826: Follow-up (owner, once measured):
- 1829: The native Dante output (#285)
  - 1831: Live on resolume-snv since 1.11.2026, never on PP
  - 1840: `dante.nic` (#382): the output names its network adapter and follows its address; no address = a calm wait
  - 1837: `type: dante` in the list, at most one, `DanteDest {device, ip}`: the device name by Dante's own rule, the `ip` one IPv4 of this PC…
  - 1861: `DanteDevice` (`dante_device.rs`) implements the `AsioDevice` seam **in this process**, on every platform, with no `sp-dante-host` (the…
  - 1901: The control ports come from the first free dstack slot
  - 1926: One Dante device at a time in the process (`dante_device::HELD`): `open` takes the hold, `close` (also at a drop: a dropped `Link` does not…
  - 1935: `outputs[i]` = the ASIO worker's line under `asio` plus `dante` (`sp_core::dante_status::DanteFigures`) while a device runs: read through…
  - 1941: The dashboard's texts: `dante_status.rs` rewrites the ASIO chips by whole phrases (`karta` is feminine, `zariadenie` neuter: a word swap…
  - 1947: The conversion chip names the network rate
  - 1965: The live gate on the stack's figures
  - 1987: Tests run the real stack on `ClockSource::System` (a test receiver over UDP, `ONE_DEVICE`: each binds the Dante ports).
  - 1990: `pump_missed` on out-4 is audible silence
  - 1998: The pump's wakes and the threads' scheduling
  - 2021: `cargo fmt --all` does not reach `sp-ui`, and `cargo fmt` inside it reformats unrelated files: run `rustfmt --edition 2024 <file>` on the…

<!-- rules-split e371606d 4a45b0ff 41d62d65 9ce6bc9e 6f791d1e d9d05d47 b9e4fc4f 559cde07 4cbf2f83 6eb80c0a -->

## Newest sections, in full

## The native Dante output (#285)

[… the earlier parts of this section are in the reference file]

- **Still open (dstack#664): every reopening of the Dante output inside the running app fails with
  os error 10048** until `uxplay.exe` ends: it always runs and inherits the 32 RX sockets. So an
  edit that reopens the output silences FOH. `restart.md` has the cause.
- **The conversion chip names the network rate** (#285, design 6809328088
  item 2): the worker hands dlink 48 kHz, so `asio_resampling_chips` alone
  read "48 kHz bez prevodu" while dlink converts on the device's clock.
  `dante_resampling_chips(f, network_hz)` replaces the `asio-conversion`
  chip whole (its own `CONVERSION_TIP`, no phrase rewrite): "48 → 96 kHz
  (prevádza zariadenie Dante)", "48 kHz bez prevodu" at a 48 kHz network
  (its own tooltip, `NO_CONVERSION_TIP`: nothing is converted),
  kHz the Slovak way (`khz_sk`: "44,1"). `network_hz` = the entry's
  effective rate (`audio_outputs::effective_rate`: `"network"` → the
  server's `audio_network_rate` from `GET /api/v1/program`, else its Hz),
  read in sp-ui `audio_outputs_dante.rs::resampling_line` (which also holds
  `running_asio`: `audio_outputs.rs` is at the cap). It reads the row's
  entry, not the saved one; a Dante row has no rate control, so an
  unsaved edit cannot change it. The mock's Dante output
  runs at 48 kHz like the server's; specs "a running Dante output reads as
  Dante…" (96 kHz) and "a Dante output on a 48 kHz network converts
  nothing" in `settings-audio-outputs.spec.ts`; pins in
  `dante_status_tests.rs`.
- **The live gate on the stack's figures** (#285, design 6809328088 item
  1; `e2e/audio-outputs-gate.ts::danteGateFailures`, unit-tested in
  `audio-outputs-gate.spec.ts`, called in `post-deploy-audio-asio.spec.ts`
  next to `asioGateFailures` over the SAME minute and its two reads): for a
  `type: dante` output only (any other: no failure), FOH's own per-window
  rule — `clock_ready` true at both reads, `live_flows` ≥ 1 at the second
  (a receiver, FOH, holds a flow), the `late_bins` sum grew (packets went
  out; a device rebuilt in the minute counts from 0 and fails here; bins
  that change length between the reads fail), and `pump_missed` +0 (the
  ledger's loss: a skipped block is silence). Logged, never failed
  (`danteGateLog`, the line `[#285 dante] …`): the packets 2 ms or more
  late (the LAST TWO `late_bins`, dstack's `media::tx::LATE_EDGES_NS`
  250 µs / 0.5 / 1 / 2 / 5 ms), `pump_late`, `pump_overruns`. Why (dev CI
  43124069179, 12.11.2026): under the E2E's load the gate failed on
  `pump_late` 3 -> 4 in its minute, and out-4 sent 71 packets 2-5 ms late
  and 1 over 5 ms in 17 min while FOH, at its 10 ms latency, reads late 0
  (dstack's FOH report): risks in the ledger, not losses. A 25 s quiet
  read before it had shown `pump_late` 0, a sample too short. No `dante`
  on a running Dante output fails naming the read. NOT gated:
  `late_max_us` / `send_max_us` (maxima since the start). Each failure
  names the output, the figure and both reads. In effect at SNV only (PP
  has no Dante output).
- Tests run the real stack on `ClockSource::System` (a test receiver over UDP,
  `ONE_DEVICE`: each binds the Dante ports). Not proven yet: Windows media
  threads at load, real PTP, a real receiver, Dante Controller.
- **`pump_missed` on out-4 is audible silence** (dstack, 9.11.2026): dlink's
  pump fell more than its work margin W (2/5 of the 15 ms budget = 6 ms
  with TX) behind the media clock, re-bootstrapped and SKIPPED those blocks;
  TX still sends on time, so the receivers read no lateness, only silence
  (`tx[].holes`, ~2.7 ms per 128-frame block). The ledger's `pump_missed`
  loss fails the post-deploy audio gate. dlink's media threads were
  THREAD_PRIORITY_HIGHEST (normal band) below SongPlayer's own MMCSS Pro
  Audio VBAN threads; since dstack v0.6.57 they join MMCSS Pro Audio at AVRT_PRIORITY_HIGH (#285 A/B under Arena load).
- **The pump's wakes and the threads' scheduling** (#325, dstack #281,
  v0.6.127): `outputs[i].dante` also carries `pump_rebootstraps` and its
  causes (`_late` more than W behind, `_clock_back`, `_reanchor` a re-anchor
  off the block grid, `_retime` a new device latency; they add up),
  `wake_behind_max_us`, `wake_behind_minute_max_us` (null before the first
  whole minute), `wake_behind_buckets` (8: < 0.5, 1, 2, 5, 10, 20, 50 ms,
  more), `late_wakes` and `late_wakes_recent` (the last 32, oldest first,
  `{unix_ms, behind_us, rebootstrap}`: match a ledger `pump_missed` to its
  late wake to the ms) and `threads` (`{thread: pump|tx|tx_relay|rx,
  scheduling: mmcss_high|mmcss_joined_priority_refused|highest|sched_fifo|
  realtime|normal|refused, mmcss_task}`). Read typed in
  `dante_device.rs::figures_of` (the stack's `rebootstrap` is 0/1, a
  `WakeLine` maps it; `threads` deserialize straight into sp-core's
  `MediaThread`). The real-stack test `the_link_reads_the_running_stack…`
  waits (≤ 5 s) for the pump to list itself, so a field dstack renames
  reads its default and fails there, not only in a JSON-literal pin.
  `danteGateLog` logs them all (each late wake of the minute with its UTC,
  taken by COUNT — the ring's last `late_wakes` growth entries, a rebuilt
  device counting from 0 — never by time: dsync can step the wall back),
  and `danteGateFailures` FAILS when the pump's `scheduling` at the second
  read is not `mmcss_high` (`DANTE_PUMP_SCHEDULING`; absent = "not
  listed"): resolume-snv's pump logged MMCSS HIGH on 13.11.2026, so any
  other word is a regression.
- `cargo fmt --all` does not reach `sp-ui`, and `cargo fmt` inside it
  reformats unrelated files: run `rustfmt --edition 2024 <file>` on the ones
  you touched.
