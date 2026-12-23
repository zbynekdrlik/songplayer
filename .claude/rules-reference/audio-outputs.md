# Full text of `.claude/rules/audio-outputs.md` (kept by `airuleset.py rules-split`)

# Program audio outputs (#233)

Spec `docs/superpowers/specs/2026-10-07-audio-outputs-asio-design.md`, shipped
in three lanes (lane 1: the output list + VBAN per destination; lane 3: the
ASIO output over `azo`). Lane 2's section (the drift servo, the ASRC) comes first, then lane
1's, then lane 3's (the ASIO output).

## A gain per output and for NDI `SP-program`'s audio (#403)

The owner's ROZHODNUTÉ (#403 comment 7768808677): several systems feed from
SongPlayer and need slightly different levels, so the level matching lives
at each OUTPUT, never per playlist. Design: #403 comment 7768914666. The
per-playlist volume / EQ (#242 / #278) and `presentation_gain_db` (#389)
stay, as relative balances.

- **The entry:** `OutputEntry::gain_db: f64` (−60 … +12 dB,
  `sp_core::output_gain::{GAIN_MIN_DB, GAIN_MAX_DB, in_range}`),
  `#[serde(default, skip_serializing_if = "is_zero")]`: a list stored
  before reads 0 dB and writes back byte for byte. `validate_entry` checks
  it after the delay (`Problem::GainOutOfRange`, "pole „zisk“ musí byť
  číslo od −60 do +12 dB"); the strict parser reads a JSON number (a
  string: "gain_db has the wrong type"). `OutputEntry` is no longer `Eq`.
- **NDI:** the node setting `program_ndi_gain_db` (`""` = 0 dB, same range,
  `output_gain::checked` in the settings PATCH, 400 with the reason), read
  by the outputs task's 5 s pass (`load_ndi_gain_db`), one INFO per change.
  The stage is `None` (0 dB) until that task's FIRST read, which builds it
  AT the stored gain (no ramp from 0 dB: a box at −20 dB never starts at
  0 dB); every later change ramps (review item 3).
- **Where it acts:** `playback/output_gain.rs` `GainStage`, AFTER the
  program's limiter. The fan-out (`AudioOutputs::offer`) keeps one stage
  per output id (a removed id's goes; a new output starts AT its gain), the
  NDI stage acts in `AudioSide::process` right after the outputs got their
  copy, on `Limited::audio`, which the CPU canvas and the GPU readback NDI
  paths both send.
  - 0 dB = the SAME `Arc` (passthrough: unity, no ramp, its limiter at
    rest), bit-identical by construction.
  - A change ramps linearly over `GAIN_RAMP_FRAMES` = 2400 (50 ms, the
    playlist volume's `FX_RAMP_FRAMES`) from the gain it plays; never a
    rebuild: the plan's `same_but_name_or_gain` keeps an output whose name
    or gain changed (thread, queue, VBAN counter, the ASIO / Dante driver),
    one INFO per change (`log_gain`).
  - Its own `PeakLimiter` (0.98) runs on every block the stage touches; its
    input is the program limiter's (≤ 0.98), so it acts only where a frame's
    gain is over 1. Back at 0 dB the stage passes through only once the
    limiter is at rest (`PeakLimiter::at_rest`), never mid-tail.
  - Silence (standby / a substituted block) moves the ramp and the tail in
    step with time (`advance`).
- **Status:** `outputs[i].gain_db`, `ndi.gain_db` (`api/program.rs`
  `NdiAnswer`, NDI's status flattened + the gain), and each stage's own
  limiter's work above 0 dB, `outputs[i].gain_limited_frames` /
  `ndi.gain_limited_frames` (frames scaled since the stage was built; a
  gain set too hot shows here, review item 6).
- **UI:** "Zvukové výstupy" row field `audio-output-gain` "Zisk (dB)"
  (`audio_outputs_gain.rs`, a child of `audio_outputs.rs`, at its cap;
  saved with the list; a value that is no number marked like the delay,
  "pole „zisk“ nie je číslo"; only a NEW value is written, so typing "-2."
  never snaps back); the form's `settings-program-ndi-gain` fieldset in the
  "outputs" category (`program_ndi_gain_field.rs`, sent only when changed,
  `output_gain::to_send`). A number input reports unreadable text ("-",
  "1e") as `""`, and `""` stored is 0 dB, so a blank or unreadable NDI gain
  is NEVER sent: `output_gain::refusal` shows "Zisk zvuku NDI SP-program
  musí byť číslo od −60 do +12 dB" (`settings-program-ndi-gain-error`) and
  blocks the form's save (review item 1). Frequency class: set once per
  site (deep).
- **Tests:** sp-core `output_gain_tests.rs`, `audio_outputs_tests_gain.rs`;
  `peak_limiter_tests.rs::at_rest_is_true_only_with_no_release_tail`;
  sp-server `output_gain_tests.rs` (exact gain, the ramp's first and last
  frame, +12 dB under the ceiling, the tail rule, silence),
  `audio_out_tests_gain.rs`, `audio_out_task_tests_gain.rs`,
  `api/settings_tests_gain.rs`, `program_tests_outputs.rs`; mock spec
  `e2e/settings-output-gain.spec.ts`.
- **The ASIO loop check judges the output AFTER its gain** (review item 5,
  a known limit, not fixed): `asio_loop.rs` taps what the output played, so
  at a deep negative gain more of the program sits under the blind floor
  (`FLOOR_MS`, −50 dBFS) and is not judged (`blind_s` grows). Judging
  against the pre-gain level would need the gain inside the host's
  analyzer and a floor lowered by it, and the return path's noise is then
  that much closer to the signal (false mismatches): rejected.
- **Deploy step (owner, #403):** set each site's output gain, then put the
  per-playlist gains AND `presentation_gain_db` (#389, the owner's ruling:
  that one was meant as the global gain) back to relative values on both
  nodes, or presentations are attenuated twice.

## The timestamped-audio rebuild, step 4: `delay_ms` counts from the stamp (#289, design 6814927800, 7939910050)

`delay_ms` = the time from a block's stamp to its sound leaving the device
(VBAN: the block's first sample leaving the PC). Nothing is added to it, so
equal numbers sound together. It takes fractions (0 to 2500 ms, stored to a
thousandth); a new output gets 85 (`sp_core::audio_delay`). Until step 4 the
number was added to a hidden part: two slots, plus the converter (VBAN), or
the resampler and the device (ASIO / Dante).

- **ASIO / Dante** (`asio_out_delay.rs`): the servo's target = the delay −
  the resampler's 2.667 ms − the device's latency (`beyond_100ns`). A device
  whose latency changes while it runs moves the target (`Servo::retarget`),
  never the sound. dstack's `Controller` has no setter for the target:
  `retarget` keeps a bias on the latency told to it, so the ratio takes the
  difference. `Asrc::delay_frames` is the NOMINAL one: rubato truncates it at
  the current ratio, a frame less for any negative correction.
- **VBAN** (`vban_timing.rs::Timing`): the first packet leaves at stamp +
  delay − the converter − the splice's 5 ms hold. No converter is padded any
  more; its delay is 119 / 239 / 260 / 520 frames at 44.1 / 88.2 / 96 /
  192 kHz (`vban_rate::conversion_delay_frames`).
- **The least delay**: ASIO / Dante 5 ms hold + a callback + 2 ms guard +
  10 ms hand-off + the resampler + the device; VBAN 15 ms + the converter. A
  shorter one is played at the least one, no fault: `min_delay_ms` and the
  `note` on the status, the yellow line under the field in Nastavenia.
- **The stored lists were moved over once** (`audio_out_seed.rs`,
  `seed_outputs`) into a key of its own, `audio_outputs_stamp` (`[]` on a box
  with none): its presence says the move ran. VBAN took its hidden part (+66.667 at
  48 kHz, +83.333 elsewhere; with the old low-latency switch on +15 …
  +17.708). An ASIO / Dante entry only got `hand_off_delay: true`: its hidden
  part contains the device's latency, which only an open device tells. Such
  an entry plays as before; after the servo's first measured window the
  output itself takes over the number from the stamp (`Run::settle`, the
  target does not move), reports `asio.stamp_delay_ms`, and the outputs task
  writes it (`settle`, only over the same entry) and keeps the output running
  (`plays_as`). A disabled entry, or one whose device is absent (PP), waits
  with the flag as long as it takes. If the move cannot be written, the
  outputs run the moved list from memory (`present`).
- **An older build on the moved database needs no step for the delays.** It skips an entry
  whose `delay_ms` has a fraction, so it must never see the moved list: its own
  rows, `audio_outputs` and `audio_low_latency`, are read once by the move and
  never written, and it plays every output at its old instant. Never write or
  delete those two. The lists part from there: what is changed under one
  version the other does not see (an output switched off since plays again
  under the older build). The move keeps the list it read in
  `audio_outputs_moved`; when `audio_outputs` no longer says the same, each
  start logs one WARN naming the outputs (`audio_out_seed::differing`). A PATCH of either old key is refused
  (`audio_delay::checked`; a dashboard tab loaded from the older version sends
  them, and its list would lose `hand_off_delay`), and one of the new key while
  the old list still waits for its move (`settings::moved_first`).
- **Rollback to a build from before step 4, on a box with a Dante output:** its
  `audio_outputs` still names the address out-4 had at the move, and it knows no
  adapter names. (1) Install the older build. (2) On it, set out-4's `ip` under
  the old key to the address the Dante adapter holds now: its dashboard, or a
  `PATCH /api/v1/settings` of the whole `audio_outputs` list (this version
  refuses that key, so not before the rollback). (3) `GET /api/v1/program`: the
  output runs. Back on this version its start then WARNs that out-4 differs;
  `audio_outputs_stamp` is the list that counts.
- The move and `settle` hold the settings' write lock
  (`playlist_fx::WRITES`), because `PUT /api/config` stores the whole list it
  read. The dashboard's save re-reads the list right before its PATCH
  (`save_refusal`); a delay settled between those two requests is written back
  with its flag, the output reopens once and settles again at the same instant.
- **A hole on a VBAN output** (`Stamps::see`): the receiver has no gap
  detection, so a stamp that does not follow is faded out and in inside the
  5 ms hold, and a hole forward counts in `vban.gaps` (ledger `gap`, a loss).
  Boundaries whose packets are still due are sent as silence on time
  (`fills`; at 66.7 ms and a block a slot ahead: two), a longer hole is only
  faded. A date step of the wall is no hole (`VbanClock::moved_100ns`).
- **Sound and silence on consecutive stamps** (the program's standby, a
  substituted block) are no hole but a step of the sound: faded like a jump,
  both ways, on VBAN (`Fades::coming`) and on ASIO / Dante (`Fed::silent`).
- **A stopped VBAN output** (its entry changed, went off, was removed) sends
  the 5 ms it still held, faded, in the first packets of the next boundary
  (`VbanSender::finish`), under 10 ms. The output built in its place normally
  sends its first packet later; the two overlap when the new delay is much
  shorter and the source hands over at the boundary, not a slot ahead (an NDI
  input, 66.667 → 20 ms). Left so: neither thread knows the other's schedule.
- **A stopped or rebuilt ASIO / Dante output** (`asio_out_stop.rs::fade_out`)
  plays its ring out, fades the splice's 5 ms and waits until the device has
  put the fade out, then closes: about its delay, at most 1 s (a longer rest is
  cut, WARN `unplayed_frames`), because the successor tries the held driver
  again after 2 s and the ASIO host waits 2 s at its exit. All on the worker
  thread; the callback is unchanged. Not faded: a close the driver forces
  (reset, stall) and the process's end, which does not wait for the workers.
- **A Dante entry's `latency_ms`** (#334, optional, 6–100): dstack's config
  latency. Unset = dstack's own. It is inside the delay, so a change moves the
  sound only when the least delay rises over `delay_ms`; with `hand_off_delay`
  set every change would, so the dashboard locks the field until it is gone.
- **The live gate** (`latencyRoomMs`): the latency within 50 ms of the delay
  while `slew_eta_s` counts, else within 3 ms (half a long callback + 2).
- The low-latency switch `audio_low_latency` (step 1) is deleted: type a
  smaller delay. A closed-loop sim of step 1 at a 15 ms ASIO target gave
  17–18 underruns in 900 s; since step 3 blocks come a slot ahead.
- The instants before the change are pinned as numbers measured on the old
  code (`BEFORE` in `asio_out_tests_instant.rs`, `vban_out_tests_instant.rs`).

## The timestamped-audio rebuild, step 2: the audio side on its own thread (#289, design 6814927800 + 7180172596)

Decide once, read twice. Nothing audible moves: every output still plays
at stamp + 66.7 ms (+ its delay, + FOH's conversion), because VBAN
schedules on the stamp and the ASIO / Dante servo reads latency as
buffered / rate + (handled − stamp). An earlier hand-off only grows the
margin.

- **The pacer hands each pair out at its commit** (`Pacer::new` =
  `with_lead(..).handing_ahead()`, `CommitLine::hand_ahead_100ns`): one
  slot before its stamp, the same pairs step 1 pinned
  (`pacer_tests_commit.rs::handed_out_at_the_commit_every_pair_is_the_same_one_slot_early`).
  `with_lead` keeps step 1's release at the stamp.
- **The bus decides once** (`ProgramCore::commit`, unchanged). With the
  audio side on (`ProgramBus::with_audio_ahead(AUDIO_LEAD_SLOTS)`, built
  so in `lib.rs`; `ProgramCore::new` / `ProgramBus::new` keep it OFF, so
  every older bus test is unchanged) each commit MOVES the boundary's
  audio into an `AudioJob` (`program_audio::take_audio`: a forward's
  block, a window boundary's two first blocks + `sample_span`, or the
  standby) on a bounded queue (10, the oldest dropped, `health.audio.coalesced`);
  the sender's job keeps its picture (`program_bus_audio.rs`).
- **The cut lead counts the sources' slot**: `strict_next(newest seen)` +
  (`CUT_LEAD_SLOTS` − lead) slots, the clock fallback read the lead ahead,
  so a click in (B, B + 1) still lands on B + 2
  (`program_bus_tests_audio.rs`).
- **The `program-audio` thread** (`program_audio::spawn_audio_thread`,
  Windows, MMCSS "Pro Audio", started in `start_program` before the
  `SP-program` port wait) runs `run_audio_loop`: each job through ONE
  `AudioSide` (the crossfade, the program's peak limiter with its reset
  rule, the limiter's overs for the ledger, `AudioOutputs::offer`, all
  moved verbatim out of `ProgramOutput`), the limited block into the
  stamp-keyed `AudioLine` (12 deep, the oldest dropped).
- **The sender** (`ProgramOutput::with_audio_line`) holds a job that came
  ahead to its stamp on its `SendClock` (`hold_to_stamp`; a job more than
  lead + one slot ahead goes at once, `HOLD_MAX_100NS`), then takes the
  block from the line (`LINE_WAIT` 5 ms for a fill committed as it took
  it; never found = the silence on NDI, `line.missing`; blocks it passed
  over = `line.stale`). MAX, the item, the trace and the NDI submit get
  B at B as before; `ready_late_us` is measured after the hold.
- **Not moved in step 2**: a fill is still released on the sender's wall
  (the one clock domain), so its audio reaches the outputs at the
  boundary as before; the NDI input "OBS manuál" stays stamped on its
  capture boundary (its + K stamp moves to step 4, where the outputs
  target the stamp itself).
- **Telemetry**: `health.audio {lead_slots, boundaries_ahead,
  margin_us_min (stamp − hand-off, µs, the window minimum; negative =
  after the stamp), coalesced, line {stale, missing, dropped}}` on
  `GET /api/v1/program`. To check on the box after the deploy (not yet
  observed): `boundaries_ahead` rising with `boundaries`,
  `margin_us_min` ≈ 30 ms with a playlist on program, `line.missing` +0,
  the audio ledger 0 losses. A boundary NDI got no block for reads its
  served instant as its hand-off (a margin ≈ 0): the loss itself is
  `line.missing`.
- **Telemetry that moved with it** (review round 1): the pipeline's
  `late_frames` / `max_late_us` (the paced consumer's delivery, floored at
  0) now see only a job more than a slot late, since every job reaches the
  consumer a slot early; `health.timing.vban_feed_late_us` is the audio
  thread's hand-off (its instant read off `fleet_shift::timeline_now_100ns`,
  the other marks off the sender's wall: the same registry, µs apart);
  `ready_late_us` is the sender's start after the hold.
- **Cost**: the hold is `SpinClock` (a sleep, then ~2 ms of spin per
  boundary on the `program-output` thread, ~6 % of a core); read the box's
  CPU before calling it free (#243: spin costs on PP).
- **The cut lead is per source** (`AudioAhead::cut_boundary`): a playlist
  (id ≥ 0) counts the lead, the NDI input (-1), Blank (-2) and a program
  fill none (the program's last boundary carries its source's), so a cut
  among sources not ahead keeps the whole `CUT_LEAD_SLOTS`. Residual: a
  playlist between two scopes (its consumer's fills are not ahead) reads
  as ahead, so a cut whose newest stamp is such a fill lands a slot
  earlier (no hole, no double: the ownership is decided at the offer).
- **The lost-boundary count**: the ledger's program `coalesced` loss is
  `health.coalesced` + `audio.line.missing`, each lost boundary once (an
  audio job the audio side coalesced shows as its missing block; a sender
  coalesce leaves its block stale, never missing). Never a largest-of: the
  ledger records each counter's growth, so a max hides a later loss in the
  smaller counters (review round 2).
- **A start's pair arrives back to back** (the step-2 regression, #289
  comment 7183138409, root cause 7183255195): the restored playlist's
  first boundary S is handed a slot ahead, at the instant the sender's wall
  reaches S − 1, so the fill of S − 1 and S reach the outputs within µs.
  The ASIO / Dante worker pushes a block handled within one slot of its
  priming (`Run::primed_at_100ns`, the same hand-off) before the driver's
  first tick; before, it dropped it and the next block hard-re-centred
  (deficit ≈ 30 ms, lateness ≈ −33 ms) once per start. Later blocks still
  wait for the tick (#233 PP). The bus's owed-fill rule for the same start:
  `audio-faults.md` "Owned fills". Tests: `asio_out_tests_timing.rs`
  (`a_start_pair_handed_back_to_back_primes_with_no_hard_recentre`,
  `a_driver_with_no_callback_after_the_priming_takes_no_later_block`).
  VBAN needs nothing: each packet is scheduled on its own block's stamp.
- **The audio thread starts first**, in `start_program` before the
  `SP-program` port wait, whatever the NDI sender does.
- **The tests' `ProgramOutput`** (no line) runs the same `AudioSide`
  inline: `program_output_tests_audio.rs` pins every output block and the
  NDI audio of one scripted run (hot blocks, a 300 ms fade, a fill) over
  the pre-step-2 sender, and requires the line path to give the same
  fingerprint.

## The timestamped-audio rebuild, step 3: the servo with blocks a slot ahead (#289, design 6814927800, ruling 6860359169)

Nothing audible moves in normal running: the target stays 66.7 ms + the
delay (step 4 then made it the delay less the device) (`BASE_LATENCY_100NS`), so every output's latency is what it was
(out-4 84.5 ms). What changes is what an output does AFTER a fault. VBAN has
no servo: it only got the margins and the ledger kinds.

- **A block that has not come is ONE silence under fades**
  (`asio_out_feed.rs::conceal`, the decisions `asio_state::conceal_frames` /
  `conceal_wait_100ns`). When the ring is down to one callback + 2 ms
  (`CONCEAL_GUARD_100NS`) with no block, the worker puts silence behind it
  through the splice (its 5 ms hold fades out), 5 ms further at a time,
  until a block comes and fades in. `step` returns the wait to that mark
  (0.5–10 ms), so the 10 ms poll never misses it. One callback, because the
  worker does not know the callback's phase: with a long callback the
  silence can start up to a period before it had to. Before, the card ran
  dry in one unfaded run (177 short callbacks for a 330 ms stall).
  LIMIT: a buffer of 42.7 ms (2048 / 48 kHz, 4096 / 96 kHz; `buffer_note`
  already WARNs over 11.1 ms) with blocks handed at their boundary (the NDI
  input) gave 2 false silences in 900 s of the closed loop. No PC runs one:
  pick a smaller buffer in the driver, there is no logic for it.
- **A jump of the program is always under fades** (`follows`: the block's
  stamp is not a slot after the last one's; also the first block). The
  resampler gives the old program's last 2.7 ms and then the change after
  any inserted silence, so `Splice::mute_change` mutes its whole window
  (5.3 ms, in its own place, no latency) and the fade in starts behind it.
  Before (since #233) the change stood half way up the fade in: a step of
  0.128 for a full swing of 0.5. A hole the floor cannot see (a lag after a
  stall, a delay) used to be spliced on unfaded (0.254); now it is faded,
  counted in `hard_recentres` with cause `missing` and 0 ms, and shortens
  the lag. It counts only when the latency fell by over half a slot: a step
  of the wall moves stamp and hand-off together and is no fault.
- **The next block after it** (`Observation::silent`): one that would play
  EARLY (boundaries that never came) is held to the target in the same
  silence (dstack `Controller::restart` → `Recentre::Prime`, no fault, the
  rate fit kept); one that is LATE keeps its lag and the ratio drains it
  (300 ppm at most: ~2 min for a slot, ~13 min for a 330 ms stall).
- **The cushion (#233 Q1) is deleted** with `cushion_ms`,
  `underrun_frames` and the chip "drží rezervu…": its reason (the drain
  re-exposed the next late block) is gone with the slot of lead.
- **The late edge is 11 slots, 366.7 ms** (`LATE_EDGE_100NS` =
  `PROGRAM_QUEUE_BOUND` + 1; the design had kept 4): at 4 slots a 330 ms
  stall SKIPPED 235 ms of the late audio, which the owner's later ruling
  forbids. Over 10 slots the program's own queues drop blocks anyway. The
  early edge stays 4 slots (`EARLY_EDGE_100NS`).
- **The floor** is `floor_100ns(target)`: under the target − a slot + the
  5 ms hold (at 66.7 ms the 38.3 ms it was: a missing boundary is one
  faded insert in its own place), never over 38.3 ms, never more than the
  early edge under the target. It is still a latency, read when a block
  comes; the design's "frames ahead of the playhead" floor is the silence
  above, which acts between blocks, where no observation exists.
- **The ring** holds the target + 11 slots + the slot of lead + one block.
  Step 2 had not grown it: a lag of almost 4 slots overflowed it (25 ms
  dropped without a fade).
- **Margins** (`output_margin.rs`): `outputs[i].margin_us {p50, p99, min}`
  over the last minute (p99 = what 99 % of the blocks had at least), refreshed
  once a second. VBAN: the hand-off to its first packet's due instant
  (`AudioOutputs::note_handed`); ASIO / Dante: the ring in front of the card
  less one callback, at the block (~93 ms for a playlist, ~60 ms for the
  NDI input or a fill). Counters `late_blocks` and `thin_margins` (< 5 ms)
  in `asio` / `vban`, the ledger's `late_blocks` (loss) and `thin_margin`
  (risk); the ASIO gate fails on a late block in its minute. The row's chip
  "oneskorené bloky N" shows once there was one.
- **The closed loop** (`asrc_servo_sim_tests_ahead.rs`): blocks a slot
  ahead, the measured lateness, on 64 / 48 kHz (dlink's app block), 128 and
  512 / 96 kHz, 256 and 1024 / 48 kHz: 0 underruns, 0 silences, 0 hard
  re-centres over the jitter, the pipe's 1 ms, singles to 40 ms, a start
  pair, a cut to a source that is not ahead and back, a 300 ms delay, a
  +33 ms step; a missing boundary one insert; a 330 ms stall one silence.
  `asio_out_tests_stall.rs` runs the real worker, resampler and splice and
  measures the silences and the largest step between two samples.
- **For step 4** (seen in the sim, not shipped): at a target of 0 the
  measured hand-off is clean with callbacks up to 5.3 ms, singles of
  28–40 ms cost a silence each; 1024 / 48 kHz needs a target over 20 ms; a
  target of −15 ms (a native Dante output at delay 0) is clean at 64 / 48 kHz
  but 512 / 96 kHz takes 2 silences in 15 min. The hold is INSIDE the
  target (a sample leaves target ms after its boundary), so the seed of
  today's delay adds no 5 ms for it.

## The timestamped-audio rebuild, step 0: measure (#289, design 6814927800)

Six steps, one deploy each (ROZHODNUTÉ 6860359169); step 0 changes
nothing audible, it only measures what the later steps are sized from:

- `outputs[i].device_latency_ms` (and `asio.device_latency_ms`): the
  device's own output latency after the worker hands it a frame —
  `AsioDevice::output_latency_frames` at the worker's rate
  (`asio_state::device_latency_ms`): an ASIO driver's `getLatencies`
  output at its rate, dlink's whole TX path for Dante at 48 kHz (the
  worker's rate there). Set at each open and every publish (so
  `kAsioLatenciesChanged` shows), kept while the output waits, `null`
  before the first open and for VBAN (its receiver's buffer is unknown to
  SongPlayer: it goes into `delay_ms` from the wall-vs-FOH measurement).
  Crosses the host pipe (`WireStatus`, `#[serde(default)]`). Step 4
  subtracts it from the servo's target; until then it is read only. Step
  4 must take it from the RUNNING worker (`Run::driver_latency_frames`),
  never from the status: the status keeps the last open's value while the
  output waits, and a reopen can be at another rate.
- Live gate: `post-deploy-audio-asio.spec.ts` logs each measured output's
  `[#289 device]` figure and runs `audio-outputs-gate.ts::deviceLatencyFailures`
  (a running ASIO / Dante output: a finite number ≥ 0 — a driver may
  report 0; a VBAN output: null).
- The pacer's emit-lateness histogram: `genlock.md`, "Emit lateness,
  bucketed".
- Tests: `asio_out_tests_timing.rs`
  (`the_device_latency_is_the_drivers_own_and_follows_its_change`),
  `wire_status_tests.rs`, `audio_out_tests.rs`, `program_tests_outputs.rs`.

## The drift servo and the ASRC (`asrc_servo.rs`, `asrc.rs`) — lane 2

Pure modules, no thread, no I/O: the ASIO worker (and the Dante output
through the same seam) calls `Servo::observe` once per program block, gives
the answer to `Asrc::set_correction_ppm` and (through `frames_from_100ns`:
positive = insert, negative = skip) `Splice::insert` / `skip`, and pushes
`Splice::process(Asrc::process(block))` into the card's ring.

**Since #285 step 3 the LAWS live in dstack-resample** (dstack tag v0.6.178,
MIT OR Apache-2.0, `crates/dstack-resample/src/asrc.rs` + `lib.rs` in the
dstack checkout): `Servo` is a thin ADAPTER over
`dstack_resample::asrc::Controller` (`Controller::new(target, floor 38.3 ms,
edge 133.3 ms, Basis::Arrival)` `.with_cushion_max_s(one slot)`
`.with_calm_zone_ms(calm_zone_ms_for(callback / rate))` `.with_priming()`;
per block `played_silence(underrun_frames / rate)`, then `observe(now =
handled − the first block's handled, depth = the latency, other = consumed
/ rate)`; `Step::{Hold, Prime, Recentre}` mapped onto `ServoAction` /
`Recentre`, a re-centre's size the exact 100 ns error), and `Asrc` over
`dstack_resample::Converter::drifting(48 000, rate, 2, 1600, Fixed::Input)`
(f64 channel-major core; the adapter converts SongPlayer's interleaved f32
in buffers sized once, `set_ppm` ramped; the adapter still REFUSES a
correction outside `1/1.001 ..= 1.001`, where dstack would clamp to
±1000 ppm). The public API the worker and the status read is unchanged:
the constants are dstack's re-exported (`MAX_PPM`, the regression's, the
level loop's, `CALM_ZONE_MS`, `LevelLoop`, `Offered`, `slew`,
`braking_ppm`), `RateRegression` wraps dstack's `RateFit`; SongPlayer's own
are the grid constants, the 100 ns observation, the `Splice` (dstack has
none) and the status: the adapter keeps a shadow of the controller's
window (it opens, closes and restarts where dstack's does) for the window's
mean latency and `slew_eta_s`, and shows `offset_ms` / `cushion_ms` on the
100 ns grain. The law description below is the one dstack carries over;
dstack v0.6.15 aligned priming, the stall check and the underrun fold with it.

The closed-loop sim (`asrc_servo_sim_tests.rs`), `asrc_tests.rs` (frame
counts, the 3 213-frame bound, the delay, THD+N, images), the ASIO worker's
ring pins and the Dante tests pass unchanged on dstack's code.

**The stage is compiled in dstack-resample** (it names rubato's generic
`Async::<f64>`): the workspace compiles it at `opt-level = 3` in the dev
profile (`[profile.dev.package.dstack-resample]`; test and mutants inherit
it), and rubato's AVX / SSE / NEON dot kernels in rubato
(`[profile.dev.package.rubato]`). Unoptimized, the 256-tap cubic stage took
tens of ms a block and 20–110 s per ASIO test (#233, when sp-asrc carried
it; sp-asrc is deleted). Read a slow test's time in the
`mutants-report-shard-*` artifact's per-mutant logs; the Test job's `cargo
test` prints only the binary's total.

**The observation** (per block, on the program wall, 100 ns): when the block
was handled, its boundary (stamp), the frames buffered for the card (the
ring + the splice's 5 ms hold), the frames the splice has still to skip
(`Splice::pending_skip_frames`), the frames the card consumed since the
output opened, and the frames it played silence for (`underrun_frames`,
#233 comment 6056680979 Q1: the worker's underrun callbacks × the driver's
buffer, a short callback counted whole — an overcount of at most one
buffer per event, accepted). The pending skip is counted OUT of the buffered frames,
SIGNED: the splice skips at most one block per call, so a 100 ms skip runs
over three blocks, and without it the servo would ask for the rest again
(review round 1: 150 ms of excess skipped 397 ms in 10 re-centres); after a
worker stall the frames still to skip can outnumber the buffered ones, and
a `saturating_sub` read that as more to skip (review round 3: a 300 ms stall
re-centred 15 times, 13 while a skip ran; signed: twice, none).

(#289 step 3: `underrun_frames` is gone; the observation carries `silent`
instead, see that section.)

**The latency target is two grid slots (66.7 ms, VBAN's send budget) + the
entry's `delay_ms`, NOT the spec's "2–3 driver buffers".** The program hands
one 33 ms block per boundary, 10–33 ms late in normal operation, so a ring
held at a few 1.3 ms driver buffers underruns on every block (plan decision
1, main-session ruling 1). latency = buffered/rate + (handled − stamp); it
is jitter-invariant (a late block finds the ring that much emptier), so the
servo controls it, not the raw fill (`fill_ms` in the status = this latency,
ruling 7).

**camera-box's constants** (`camera-box/src/asrc_bench.rs`,
`vendor/obs-studio/libobs/media-io/asrc-compensator.h`), pinned by
`the_constants_are_camera_boxs`:

| Constant | Value | asrc_bench.rs | .h |
|---|---|---|---|
| `MAX_PPM` | 300 | 204 | 42 |
| `MAX_SLEW_PPM_PER_S` | 5 | 209 | 48 |
| `REGRESSION_SPAN_S` | 600 | 223 | 62 |
| `REGRESSION_MIN_POINTS` | 30 | 228 | 67 |
| `REGRESSION_LOCK_SPAN_S` | 60 | 235 | 76 |
| `REGRESSION_CAP` | 640 | 243 | 82 |
| `WINDOW_100NS` (WINDOW_S) | 1 s | 470 | 120 |
| `STEP_RESIDUAL_S` | 10 ms | 284 | 149 |
| `LEVEL_KP_PPM_PER_MS` | 2 | 373 | 232 |
| `LEVEL_KP_MAX_PPM` | 50 | 380 | 239 |
| `LEVEL_EMA_TAU_S` | 10 s | 392 | 251 |
| `LEVEL_KI_PPM_PER_MS_S` | 0.0002 | 264 | 130 |
| `LEVEL_INTEGRAL_MAX_PPM` | 3 | 271 | 137 |
| `MAX_SANE_WINDOW_PPM` (MAX_SANE_INSTANTANEOUS_PPM) | 100 000 | 447 | 109 |

SongPlayer's own: `SLOT_100NS` = one grid slot (333 333; was
`GROSS_STEP_100NS`), `BASE_LATENCY_100NS` (666 666,
two slots; since #289 step 4 only the target of an entry from before); superseded by #289 step 3 (its section): `HARD_FLOOR_100NS` 383 333 (38.3 ms, the splice's hold
`SPLICE_FADE_S` + one slot, Q2; 166 666 before, and `HARD_DEFICIT_100NS`,
relative to the target, before that), `HARD_EXCESS_100NS` 1 333 333 (4
slots + 1), `CUSHION_MAX_100NS` = `SLOT_100NS` (Q1), `CALM_ZONE_MS` 1.0,
all pinned against their sources by the same test. (`RECENTRE_100NS` / `RECENT_BLOCKS`, the
window-mean re-centre, are gone with the owner's ruling below.)

**Sign:** a POSITIVE correction makes MORE output per input (the card runs
fast, or too little is buffered); rubato's relative ratio is `1 + ppm·1e-6`.

**The loop:** rate point per closed 1 s window = (mean handled − origin,
mean consumed/rate − (handled − origin)); the OLS slope over ≤ 600 s is the
card's ppm, used once 30 points span 60 s; P on a 10 s EMA of the
window-mean error, ±50; I ±3, frozen while |rate + P + I| ≥ 300 (I's own
share counts; the plan's form — camera-box freezes on its estimate + bias +
I, without P); clamp ±300, slew ≤ 5 ppm per second of wall (dt = the 100 ns
between applied windows, floored at 0, not capped: after a forward wall
step the slew may move 5·step ppm in one window).

**The owner's ruling (8.10.2026, #233 comment 6053850076; design
6054367985): the resampler absorbs a difference SMOOTHLY, by its ratio,
never by a skip or an insert.** It reverses ruling 6 of the plan (which
accepted a 5 ms fade → gap/skip → fade "re-centre" for a block one slot off
or a window mean 10 ms off). SNV's DVS had 45 such re-centres in 3.5 h
(comment 6053745381), each audible. Now:

- **Jitter never moves the output.** The latency reading is jitter-invariant
  (before block k the ring holds target − 5 ms − L_k), so a late or clumped
  block within the ring's cushion (~61.7 ms) reads the target and moves
  nothing; the level loop reads the 1 s window's mean, never one block.
- **A lasting offset is slewed by the ratio.** A window mean beyond the calm
  zone adds `braking_ppm` = √(2 · 5 ppm/s · (|err| − calm)) (1 ms =
  1000 ppm·s): the fastest correction that can still stop at the zone's edge
  decelerating at the existing 5 ppm/s slew limit. A date step's remainder
  (forward, ≤ one slot) and the sawtooth of a callback period are drained
  within ±300 ppm (≈ 0.5 cent); the excess an underrun leaves is KEPT up
  to one slot (the cushion, below), and a missing boundary is a hard
  re-centre since Q2. A +33 ms step is back within ±2 ms in ≤ 145.4 s
  (model; the trapezoid optimum is ~171 s to null it, ~150 s to reach
  1 ms). NOT
  slewed (review round 2): a changed `delay_ms` changes the entry, so the
  outputs task REBUILDS the output (`same_but_name`: a gap of ≥ 2 s while
  the old worker releases the driver, then the priming); a driver's buffer
  change is a reset (`close_reason`): a reopen and the priming. Whether a
  delay change should retarget the running servo instead is the main
  session's call (#233 comment 6055539144, Q3).
- **The calm zone** (`calm_zone_ms`): 1 ms, or half the driver's callback
  period when that is longer (2.67 ms at 512 frames / 96 kHz, SNV's DVS since
  the owner's change): the window mean of a reading that saws by a period
  wanders by a fraction of it, and the stop curve's steep gain near 0 would
  otherwise kick the ratio ±5–30 ppm on that noise. Inside it camera-box's
  level loop (P on the 10 s EMA, ±50; I ±3) acts alone, as before; its I
  anti-windup counts the slew. The worker builds the servo
  `.with_callback_frames(opened.buffer_frames)`.
- **The cushion** (#233 comment 6056680979, Q1: up to a slot of an
  underrun's excess kept) is DELETED since #289 step 3: the ratio drains
  every lag whole.
- **The last resort** (dstack `Step::Recentre`): a block whose
  latency is under 38.3 ms (`HARD_FLOOR_100NS`, the splice's 5 ms hold + one
  slot, Q2: a missing program boundary at delay 0, −33.3 ms, which with
  the sub-millisecond hand-off only a real stall makes, reads under it and
  is ONE faded insert, counted and logged as a fault, instead of a run of
  unfaded underruns while the slew restores the ring — the owner's "last
  resort when the buffer would run dry", comment 6053850076)
  or more than four slots off the target either way (since #289 step 3 more
  than 11 slots LATE, 366.7 ms, `LATE_EDGE_100NS`, or 4 slots, 133.3 ms,
  EARLY, `EARLY_EDGE_100NS`: under it a delayed output would play that early for
  many minutes, review round 3: an 8-slot resync at a 300 ms delay was
  slewed for ~15 min) re-centres AT ONCE by its error, through the splice.
  The floor is ABSOLUTE (review round 2): an entry's delay raises the
  target, never the floor, so a delayed output 50 ms short still holds its
  delay in the ring and is slewed (the old edge, relative to the target,
  spliced it); up to a delay of 105 ms the mirrored edge is at or below
  the floor and changes nothing (at delay 0 it is −66.7 ms). A deficit
  therefore means too little buffered: the ring would run dry, or a
  delayed output played over 4 slots early (its dashboard cause "v
  zásobníku chýbal zvuk", review round 4). It is a fault:
  `hard_recentres` (renamed from `recentres`), a WARN at most once per 5 s
  (`asio output: a hard re-centre (a fault)…` with cause, ms, the hand-off
  lateness and the count held back), and `last_hard_recentre {cause, ms,
  lateness_ms, ago_s}` in the status (`ago_s` keeps counting while the
  output waits to reopen). A date-step remainder is forward (`genlock.md`),
  so it never reaches the floor.
- **The first block's priming** (`Recentre::Prime`) inserts to the target the
  same way and is NO re-centre (an open or a reopen used to count one).
- The status also shows `offset_ms` (the last window's latency less the
  target, positive = later) and `slew_eta_s` (`slew_eta_s`: accelerate / cruise /
  brake within the room the card's rate leaves on the side the slew works:
  300 − rate for more output, 300 + rate for less; `None` inside the calm
  zone).

The action's `recentre_100ns`: insert > 0, skip < 0 (priming or hard only);
the window and the EMA restart; the regression is untouched (the card's
consumed count did not move). A window whose wall goes back before its first point starts over (it would
otherwise stay open the step + 1 s). Known limit (review round 4, not fixed):
a pure wall step of ≳ 110 ms landing mid-window makes that window read over
100 000 ppm and FLUSHES the regression — the lock returns 60 s later, the
correction slewing to P + I meanwhile; the same step at a window start only
re-bases. A restart on a forward gap would need dense observations in every
unit test (they feed 1 s-sparse ones). A rate point more than 10 ms off the fit (once the
fit has 30 points) RE-BASES the regression: that point stays out, and the
NEXT point REALIGNS — the offset moves by its whole residual, the slope stays
(`Offered::Realigned`, checked before the step test, so one step re-bases
once and `rebases` counts steps; with the offset moved only there, no
equivalent mutant hides in a second offset update): the same straddle splits a step
across two window means, and a remainder under 10 ms would otherwise sit in
the regression as a level shift (~17 ppm of rate bias for a span). Before the
fit has its points a step RESTARTS it. A window measuring > 100 000 ppm (a
stalled card) FLUSHES it and holds the correction; `status()` reads the rate
and the lock from the regression, so the flush shows at once. A whole step
< 10 ms (a dropped callback, a 9 ms jump) enters the regression as a point —
camera-box's design, and its blind spot: the rate bias is ≈ 1.5·step/span
with the span growing from 60 s, so an early step weighs most (model, 20 ppm
card, before the ruling: −9.9 ms at 75 s peaked the correction at 133 ppm,
still 9.5 ppm off at 900 s; since the ruling the offset slew drains the level
itself, so the bias only costs the I term's share). A lower re-base residual for SongPlayer's absolute window-mean
readings (much less noisy than camera-box's cumulative increments) is a
main-session decision, not taken here. A wall stepped back past the last window gives
no time: `dt` is floored at 0, so the EMA and the integral do not move (an
EMA over −10 s divides by zero, and the NaN would stay).

**The splice** (`Splice`, the priming and a hard re-centre ONLY): 5 ms fade
out of the held tail, the silence or the skipped frames (a skip may span blocks; nothing is emitted while it eats a
whole block), 5 ms fade in; one silent frame where the fade out ends. It
holds its last 5 ms back always (counted as buffered). A re-centre that
comes while still muted fades nothing twice.

**The ASRC** (`Asrc`): ONE rubato 5.0.1 `Async` band-limited sinc in the
lane's measured setting (`asrc_params`, pinned by
`the_resampler_runs_the_measured_sinc_setting`; rubato documents no
"highest" setting, only cubic as its best quality per oversampling): 256
taps, the sinc table oversampled 256× (`ASRC_OVERSAMPLING`; rubato's
default is 128),
BlackmanHarris², cubic between the table's rows, the automatic cutoff (0.947
of the lower Nyquist: 22.7 kHz at 48 → 96 kHz), `FixedAsync::Input` of 1600
frames. 512 taps were not needed: the bar below holds with 22 dB to spare,
and they would double the CPU and the 2.7 ms delay. **Measured** (the owner:
"a SOTA resampler, never skip/copy a sample"), through the outputs' own code,
48 → 96 kHz (`asrc_tests.rs`, `vban_rate_tests.rs`; each test writes its
figure to the CI log, the instruments `playback/resample_quality.rs` are
checked against known signals): a 1 kHz tone at −1 dBFS at −300 / 0 /
+300 ppm keeps a THD+N ≥ 120 dB, and a 20 kHz tone leaves nothing above
−120 dBFS between 24 and 48 kHz (its image would be at 28 kHz). The scratch
numpy model of rubato's two stages (sinc tables, cubic, the FFT filter;
f32 emulated): `Asrc` ~142 dB THD+N (152 dB in f64, the f32 output's floor
~150), images ≤ −149 dBFS (−146 at oversampling 128); the VBAN `Fft`
converter ~148 dB and ~−178 dBFS. Ratio room
±1000 ppm (`ASRC_MAX_RELATIVE` 1.001: rubato accepts `1/1.001 ..= 1.001`, so
−1000 ppm itself is refused), ramped across the next block. Delay
`sinc_len·ratio/2` (256 frames at 96 kHz; it follows the ratio: 255 at
−250 ppm). Its output count is NOT `1600·ratio` per block: the first block
gives 3 196 at 96 kHz (start index −255), so totals run 2·ratio frames short
plus half a block of the first ramp — derive pins from a model of rubato's
`calculate_output_size` / `step_index` (plain f64, exact), never a ±N guess
(the plan's 300-block "±4" failed at +100 ppm by 1).

**The closed-loop simulation** (`asrc_servo_sim_tests.rs`, since the
owner's ruling; #289 step 3: the worker's silence is modelled between
blocks, the cushion and the excess re-centres below are gone, and the
pessimistic profile costs 14–18 silences and no underrun; since review
round 2 the observation counts the splice's
5 ms hold as buffered while the card plays only the ring, as the worker
does; since Q1 the card counts its underrun frames as the worker does, a
whole buffer per short callback once the first block primed the ring):
**0 hard re-centres** in every case —
- **the measured hand-off, the nominal case** (`Lateness::Measured`, #233
  comment 6056680979: SP-program's 4 h trace, p50 70 µs, p99 141 µs,
  p99.9 242 µs, max 9.36 ms, none over 10 ms; uniform between the
  quantiles, from an assumed 30 µs): at 128 and 512 frames, 96 kHz, on a
  0 and a 20 ppm card, 0 underruns, the latency within 1.6 / 1.4 / 4.7 /
  5.2 ms, the correction within 2.9 / 1.4 / 3.1 / 3.4 ppm of the card
  after 300 s (`STEADY_S`; model 2.79 / 1.32 / 3.00 / 3.35). Before the
  lock settles (up to ~200 s) it can be up to ~39 ppm off: a near-constant
  hand-off sits at one phase of the callback grid, so the regression's
  short early span sees the grid's beat;
- cards −50 / 0 / +50 ppm (latency ≤ 2 ms after 70 s, |final − card| ≤
  5 ppm); ±1 ms steps at three window phases;
- a +33 ms step (a date step's forward remainder) at three phases on a 0
  and a 20 ppm card, back within ±2 ms in ≤ 150 s (model 138.9–145.4 s),
  0 underruns;
- a hand-off late WITHIN the cushion (singles 40–56 ms, clumps of 2: 0
  underruns, latency within the sawtooth, the correction never more than
  1.3 / 2.5 / 1.8 ppm off the card after 120 s — no kick);
- **the pessimistic hand-off, the stress case** (`Lateness::Realistic`:
  the old sender's 10–33 ms, singles 40–80 ms 1 in 900, clumps of 2 / 3):
  29 / 13 / 13 / 30 underrun callbacks in the four configurations (97 /
  33 / 33 / 99 while the stop curve drained each excess), latency ≤ 22 ms
  off, the correction never more than 38 ppm off the card after 120 s
  (model ≤ 37.01), a cushion held;
- a callback period 128 → 512 mid-run with no reopen; a dropped callback;
  a 100 ms forward step; a 1024-frame driver at 48 kHz with a 20 ms step;
  a 48 kHz card at +50 ppm;
- a 150 ms stall at four distinct phases of the slot (0 / 8.3 / 16.7 /
  25 ms): never a splice; ONE SLOT of its excess is kept (`max_cushion_ms`
  33.3333, the rest slewed away), still 18–23 ms 400 s later (model
  18.9–22.0), the correction under the card by P + I (≤ 53 ppm).

The ring-limit cases force exactly one each: a missing boundary (−33 ms,
under the floor since Q2; three phases on a 0 and a 20 ppm card: 0
underruns, no block more than 2 ms off after the insert), a 300 ms worker
stall at the same four phases (excess) and a 100 ms pause (deficit); the
cushion their underruns left goes with the re-centre. A stall near
200 ms is AT the ring's limit (its excess is 4 slots ± the phase: none at
500.0 / .01 / .02 / .011 / .022 / .033 s, one at 500.03 s), so no test
pins it. 900 s each;
every case also asserts |ppm| ≤ 300, the slew and no skip asked twice. The
`Lateness` profiles draw from the same LCG as the scratch model, so the
underrun counts are exact pins. **Envelope for
lane 3:** a driver callback period well under one grid slot (≤ 512 frames
at 48 kHz, ≤ 1024 at 96 kHz; 2048 at 48 kHz saws past the per-block
threshold) — lane 3 reads the driver's preferred buffer and cannot change
it, so it should surface a larger one in the status. Harness rules learned
here:

- draw the hand-off jitter ONCE per block and run the card's callbacks due
  by then first; the plan's loop redrew it on every callback, which ran
  callbacks due after the hand-off before it (±20 ms phantom latency);
- check the slew on the 100 ns instants the servo saw, not the float wall:
  rounding gives a 5e-7 ppm "over-move";
- model the splice as the worker will run it: an insert at once, a skip
  from each later block's output, the pending skip in the observation;
  an instant re-centre hides the double-skip;
- sweep a step over ≥ 3 window phases: the straddle bug passed at the one
  phase the plan pinned;
- count what the worker counts: it observes the ring + the splice's hold,
  the card plays the ring alone (a harness without the hold had 5 ms more
  cushion: 57 underruns where the worker's model has 97, and a 200 ms
  stall pinned at its one lucky phase).

The pre-ruling scratch model's fuzz (240 runs: cards ±120 ppm, jitter
0–30 ms, steps −35…+150 ms at random window phases, drops, 44.1–96 kHz,
buffers 64–1024 up to 10.7 ms) held: no underrun within the budget,
|ppm| ≤ 300, the slew, no skip asked twice, |final − card| ≤ 5 ppm when
undisturbed. (Its re-centre counts no longer apply: the ruling's cases are
listed above.)
Outside the envelope, by physics: a backward step larger than the target
minus the hand-off lateness (48 ms on 30 ms of jitter) can underrun (one
event, phase-dependent) — the audio does not exist yet; `delay_ms` widens
the margin.

**Mutation shape** (a model with one switch per listed mutant kills every
viable one): the fit centres x once and sums `dx·y` (a second centring has
equivalent mutants); eviction is `drain` past the cap, then a `while let`
that pops by span (every pass pops: no mutant can spin); the origin
subtraction `handled − origin` is only shift-visible, so
`a_wall_far_from_zero_is_measured_from_the_first_block` (wall 4.7e18) makes
its `+` mutant overflow; the splice always resizes by `insert` (an
`if insert > 0` guard has an equivalent `>=`); DC test signals hide a missing
fade, so the splice tests pin the exact silent-frame count and the final
level; the 8-block ring is pinned through alternating block errors (its
index arithmetic only shows when the blocks differ). The scratch model must
fold sums left to right: Python 3.12's `sum()` of floats is compensated and
disagrees with Rust in the last digits.

**A possible redesign (not taken; main-session call):** camera-box tests
each window's INCREMENT against the fitted slope (`asrc_bench.rs` ~1150), so
a step inside a window shows whole in one point; contiguous windows (each
starting at the previous one's closing observation) with that residual would
remove the realign.

**rubato** `=5.0.1` (newest; MIT OR Apache-2.0; rust-version 1.87, CI builds
on stable): its LICENSE-MIT, verbatim, is in
`src-tauri/resources/THIRD-PARTY-NOTICES.txt` (its own MIT/Apache
dependencies get none, like every other Rust crate the project links),
pinned against the `Cargo.toml` version by
`the_installer_notice_carries_the_pinned_rubatos_license` — re-copy the
notice when the pin moves. Added to the lock with `cargo update --workspace`
(it adds exactly the new tree).

## The list (`audio_outputs_stamp`) and the network rate (`audio_network_rate`) — lane 1

- ONE setting, a JSON list of `sp_core::audio_outputs::OutputEntry`:
  `{id, name, type, enabled, rate ("network" | Hz), delay_ms (0..=2000),
  vban: {host, port, stream_name, format: int16|int24|float32}}`. Limits: 16
  outputs, 8 VBAN (the per-type caps sum under 16: a const assert in
  `audio_out_config.rs`); ids `[a-z0-9-]{1,32}`, unique; `out-N` from the
  dashboard (`next_id`, saturating). An entry is built by `OutputEntry::vban`
  or the server parser only (a new transport's field touches only those).
  Two VBAN entries may not send to the same destination: host (ignoring
  case) + port + stream name (ignoring case), a switched-off one included
  (`destination_taken`, "pole „nastavenie VBAN“ je už použité iným výstupom
  VBAN (rovnaký cieľ, port aj názov streamu)"; release review): the PATCH
  and the dashboard refuse it (`validate_list`); the lenient stored read
  does not skip such an entry, so a list stored before the check keeps
  running both.
- `audio_network_rate`: 44100 / 48000 / 88200 / 96000 / 192000, default 48000;
  SNV = 96000 (MAIN SESSION OPS after the deploy). An entry at `"network"`
  runs at it.
- A PATCH is parsed strictly (`audio_out_config::parse_list`, through
  `Box<RawValue>` maps, never `serde_json::Value`): every error names the
  entry, the sanitized id (`shown_id`: a-z 0-9 - else `?`) and the field,
  never the value (serde's text can quote input); a value that is no list
  gives line and column only (serde_json 1.0.149 counts a top-level object
  as column 0). 400 refuses the whole PATCH, nothing written
  (`api/settings.rs::prepare` runs `checked` before the exchange check).
  Stored normalized (every default written out).
- The same rules in Slovak for the dashboard: `ListError::sk()`
  ("Výstup 1 (out-1): pole „cieľ“ je prázdne": the field as `pole „…“`, so
  every problem text agrees with the neuter "pole"; #233 review round 2).
- The outputs task (`audio_out_task.rs`) makes one pass (`tick`) every 5 s:
  the migration until it has run (below), then the list, read leniently
  (`parse_stored`): an entry this version cannot read is skipped and named
  in `outputs_problems` (a WARN once per new problem); the rest run. A
  stored value that is no list at all (`not_a_list`) changes NOTHING but the
  problem: what runs keeps running (Review Focus 3, never "all outputs
  off"; `a_stored_value_that_is_no_list_keeps_what_runs`).
- An entry identical to a running one UP TO ITS NAME (`same_but_name`, and
  built for the same rate) is KEPT: thread, queue, frame counter (`plan` →
  `Step::Keep`); the kept output takes the new entry, so a rename only
  relabels it. The exception: an output whose thread could not start
  (`RunningOutput::start_failed`, a failed UDP bind or spawn) is rebuilt on
  every pass until it starts. Only a new or changed entry is rebuilt; a network-rate
  change rebuilds only the `"network"` entries. So a dashboard save, a
  rename, or the post-deploy probe entry never disturbs FOH (Review Focus 2,
  `apply_keeps_an_unchanged_output_when_another_is_added`,
  `renaming_an_output_keeps_it_running_under_its_new_name`). A rebuilt
  entry's new output starts its frame counter at 0 (a receiver sees one
  jump). A replaced or removed output is stopped with `discard`: its queue
  is dropped and a stopped output takes no later push (`apply` replaces the
  list before it discards, so a boundary can still push into the old
  snapshot), so a delay lowered from 2 s to 0 sends at most the ONE block
  its thread already holds, on its OLD schedule (up to the old delay later),
  next to its successor (same host and stream name), and nothing after it;
  only the shutdown's `stop_all` drains
  (#233 review rounds 4–5). The slew's ±100 ppm per packet interval holds
  for FOH's 48 kHz INT24; its 100 ns steps are a larger share of a shorter
  interval (up to ~±250 ppm at 192 kHz).
- A built output's thread is started through a PARAMETER (`StartThread`):
  `start_outputs` passes `start_vban_thread` (the MMCSS thread on Windows),
  every unit test a no-op or a recorder. Before, `build` spawned the real
  thread itself, so on the Windows test job (`cargo test --workspace` on
  `windows-latest`) the apply tests got a live VBAN thread taking
  their queued blocks. Any new `cfg(windows)` OS-thread spawn reached from a
  unit-tested fn needs the same seam (`rust-workspace.md`).
- An output's thread loop holds a `RunGuard` (`audio_out_queue.rs`) for its
  whole run: its drop clears `running`, and on an unwind sets the start
  error "the VBAN | ASIO thread stopped: it panicked", so a panicked output
  reads "waiting" with that reason (never "running" for good) and the
  outputs task rebuilds it on its next pass (`start_failed`; release
  review, `a_vban_thread_that_panics_is_not_running_and_says_why`).

## Migration (first start, `audio_out_migrate.rs`)

`vban_enabled` / `vban_stream_name` / `vban_targets` → one entry per target
(the first 8 non-empty ones #210 used), `rate: 48000` (fixed, NEVER
"network"), `int24`, the stream name as #210 put it on the wire
(`wire_stream_name`), `enabled` as #210 was (only `"true"`), named after its
`host:port`. A target #210 could never have resolved is skipped and named.
It runs on the outputs task's first pass, ONLY while `audio_outputs` (the older
versions' list, which step 4's move then reads) is ABSENT and an old key
exists, and writes that list with `INSERT OR IGNORE` (a
list a PATCH stored meanwhile wins). A pass whose migration FAILED (a busy
or unreadable database) tries it again on the next pass (5 s), never only
at the next restart (`a_failed_migration_is_tried_again_on_the_next_pass`).
A target is read as #210's `ToSocketAddrs` read it (`split_target`: the
whole target trimmed, nothing next to the colon), so "h : 1" is skipped,
never migrated as h:1. **The `vban_*` keys are DELETED** (ruling 4, after
release 0.74.0 put the list on main, SNV and PP): they are no settings any
more (`sp_core::config::SETTING_VBAN_*` are gone; their names live once, as
`sp_core::audio_outputs::LEGACY_VBAN_KEYS`, for this move and the
dashboard's pending guard). The write that stores the list deletes them in
the same transaction (`store_list_if_absent`; a list stored meanwhile leaves
them, nothing written), and V32 deleted them on every box that already had
the list (a box with no list keeps them for this move). A rollback to
≤ 0.73.0 no longer finds them (until 0.74.0 they were kept for one).

## The fan-out (`audio_out.rs`)

The audio side (`program_audio::AudioSide::process`: the crossfade → the
limiter → the feed, ONE `Arc<[f32]>` copy of the limited block,
`ProgramBlock`, `audio_out_block.rs`; #289 step 2: on the `program-audio`
thread) → (the sender) MAX → video side + NDI submit. `AudioOutputs` (owned by `ProgramBus`,
`outputs()`) holds the running list as one `Arc` snapshot swapped whole by
the task; `offer` pushes into every running output's own drop-oldest queue
and never waits. Every output's queue is ONE type,
`audio_out_queue::BlockQueue` (a `VbanOut`'s and an `AsioOut`'s; #210's
VBAN queue moved there in lane 3's review round 1, `VbanTake` re-exports its
`Take`), and `audio_out_queue::lock` is the outputs' one poison-tolerant
lock helper. Pinned:
`program_output_tests_order.rs::every_output_has_the_block_before_the_ndi_submit`
and `audio_out_tests.rs` (no cross-output drops). `ProgramOutput::with_vban`
is a `#[cfg(test)]` shim over `AudioOutputs::single_vban` (#210's tests).

## VBAN per destination (`vban_out.rs`, `vban_packet.rs`, `vban_rate.rs`)

- `VbanFormat`: SR index (48k=3, 96k=4, 192k=5, 44.1k=16, 88.2k=17), sample
  type (INT16 0x01, INT24 0x02, FLOAT32 0x04), packets = the largest divisor
  of `rate/30` within 256 frames and 1436 payload bytes (96k INT24: 16 × 200,
  one every 1/480 s; 192k INT16: 25 × 256; 48k FLOAT32: 10 × 160). Packet k
  at `due + L + delay + k·slot/packets`, floored. The geometry (frames per
  packet, packets per block, packet length) is computed once in
  `VbanFormat::new` and stored (`with_geometry`; `PROGRAM`'s literal
  200 / 8 / 1228 pinned against it).
- 48 kHz INT24 = `VbanFormat::PROGRAM`: no converter, #210's bytes — pinned
  against a verbatim copy of the 0.72.0 encoder (`vban_packet_tests_legacy.rs`,
  `vban_out_tests_dest.rs::a_migrated_foh_entry_sends_the_0_72_datagrams`).
- (#289 step 4 replaced the padding and the schedule below: its section.)
- Other rates (#285 step 3): dstack-resample's sinc `Converter::new(48000,
  rate, 2, 1600, Fixed::Input)` (the same 256-tap filter as the ASIO path;
  48→96 measured THD+N 152.6 dB, images −163 dBFS) into a FIFO the
  destination drains by exactly `rate/30` frames a boundary. The FIFO
  starts with `rate/60` minus the converter's own delay frames of silence
  (`fifo_prime_frames`), so the delay stays `rate/60` frames = 16.7 ms
  (`fft_delay_frames`, the old rubato `Fft` path's). ROZHODNUTÉ with
  camera-box, 3.11.2026: FOH's VBAN timing stays exactly as it was, since
  the CG song's audio and its NDI video line up at the venue through it.
  The converter alone would be 2.67 ms. A silent or malformed block goes
  through the filter as zeros.
- The delay: the sender's send latency is `L + delay`, and its wait cap is
  `VBAN_MAX_WAIT_100NS` (4 × L = 8 slots) PLUS the delay (`plan_wait_up_to`;
  the 8-slot cap alone sent a delayed output's first packet early). That
  wait is slept in steps of at most 7 slots (`VBAN_SLEEP_STEP_100NS`,
  `sleep_until`, at most `VBAN_WAIT_STEPS` = 10), the clock read between two
  of them and each next step planned from that read: a step plus an
  oversleep of under a slot passes at most 8 boundaries, the wall's tick cap
  per read (`BoundaryTicker`; an 8-slot step could pass a 9th, review round
  2), and an oversleep never adds up. A FOH wait (≤ L) is one sleep, as in
  #210
  (`the_longest_delay_is_waited_for_whole_in_sleeps_the_wall_can_tick`,
  `a_wait_is_slept_in_steps_the_wall_can_tick`). The queue bound grows with
  the delay (`queue_bound`: the program queue's 10 + `ceil(delay / slot)`).
- A converter rubato refuses (none of the supported rates) sends silence
  and logs one WARN (`VbanSender::new` reads `failed()`); since the release
  review it also sets the output's `fault`, "the {rate} Hz rate converter
  could not be built ({why}): the output sends silence", so the output
  reads "waiting" with that reason and `reason_code` `converter`.
- Each output's thread is `vban-<id>` (`vban_thread_name`) and runs inside
  `info_span!("vban_out", id, target)`; the push WARN names `id` and
  `target` too (it was one `vban-output` name for every destination).
- One `VbanOut` per entry, ONE target (`VbanConfig::for_dest`,
  `resolve_dest`); `VbanStallLog`'s buckets count packets, so at 96 kHz
  `late_max_us` covers 30–60 s (ruling 11).

## Telemetry

`GET /api/v1/program` → `outputs[]` `{id, type, name, enabled, state
(running|opening|waiting|disabled, `vban_state`; a thread that could not
start — Windows: the UDP bind or the spawn failed — is "waiting" with
`VbanOut::start_error` as its reason, never "opening" for good, and is
rebuilt — retried — on the outputs task's next pass, `RunningOutput::start_failed`), reason, rate, format,
channels, delay_ms, latency_ms (#289 step 4: the delay it plays at), min_delay_ms, blocks_sent, blocks_dropped, vban: {#210's VbanStatus +
blocks_sent}}`, `audio_network_rate`, `outputs_problems`; the cut answer
carries them too. A waiting VBAN output also carries `reason_code`
(`vban_reason_code`, release review): its cause — `not_built`,
`not_started` (a failed start or a panicked thread), `converter` — else
`unresolved` (its target's resolve failed) or `resolving`; the dashboard
reads it in Slovak (`sp_core::audio_outputs_save::vban_reason_sk`). An ASIO
output's code stays under `asio.reason_code`. The top-level `vban` is gone (ruling 5). Its readers were
the mock, `settings-vban.spec.ts` (deleted), `program_tests_max.rs` (now
reads `outputs`) and the MAX box gate in `gpu-max.md` (now FOH's
`outputs[i].vban`).

## Dashboard (`sp-ui` `audio_outputs.rs`)

Release review (the decisions pure in `sp_core::audio_outputs_save`,
unit-tested; the mock specs in `settings-audio-outputs.spec.ts`):

- right before its PATCH the save re-reads `GET /api/v1/settings` and
  refuses in Slovak, sending nothing, (1) while the migration is pending
  (`audio_outputs_stamp` absent and an older version's list or a `vban_*` key
  present: a stored list would
  stop the migration for good, FOH with it), (2) when the stored list
  changed since the page loaded it (compared as lists: the server stores it
  normalized), (3) when the rate changed elsewhere and this save would send
  one; a failed re-read refuses too (`NOT_CHECKED`). "Loaded" is the store
  after this section's own last save;
- the rate is sent only when it is not the one loaded (`rate_to_send`), so
  an untouched select never overwrites a rate set elsewhere;
- a delay or an ASIO channel typed as no whole number is marked per row id,
  field and slot and refused at save ("Výstup 1 (out-1): pole „oneskorenie“
  nie je celé číslo"), never stored as 0 or ignored; removing a row's last
  entry of its id forgets its marks (the next added row may take the id);
- "Uložené" shows only while the rows and the rate are what was saved
  (`shown_message`);
- "Odobrať" removes ONE entry of a repeated id (`remove_one`; a keyed list of
  duplicate ids is no state the page renders reliably, so this is a unit
  test only);
- a waiting VBAN row reads its reason in Slovak by `reason_code`
  (`vban_waiting_text`: "čaká · cieľ sa nedá preložiť na adresu"), the
  server's English text staying the tooltip. Mock: `/__mock/vban-state {id,
  reason_code, reason}`, reset by `/__mock/settings-reset`.


Nastavenia "Zvukové výstupy", after the main form: its own PATCH of only the
two keys (`patch_json_empty`), validated with
`sp_core::audio_outputs::validate_list` and shown as `ListError::sk()`
before anything is sent; rows keyed by id, every cell reading the list by
id; each row's live state from `outputs[]` (`Program::outputs`, the app's one
poll, every 1 s, #379). The main form
MERGES its save into `store.settings` (replacing it blanked the list:
Review Focus 1, `settings-audio-outputs.spec.ts`). Each section re-reads
only ITS keys through a `Memo` (the section the two output keys, the form
every other key), so neither section's save resets the other's unsaved
edits. Every `<option>` of a select carries a reactive `selected`: tachys
sets `prop:value` BEFORE the options mount, so a row read back from the
store showed its select's FIRST option ("podľa siete", "16 bitov") until
#233 review round 1 (the playlist picker's pattern). Nothing is saved
before the Settings page LOADED the settings (`loaded`: `None` while
`GET /api/v1/settings` runs, `Some(false)` when it failed, passed to both
sections): an empty list shown before the load would replace the stored one
(FOH's entry with it), and the form's fields would hold defaults; a failed
load shows "Nastavenia sa nenačítali — …" on both. The same holds over a
stored list this dashboard cannot read (`load_error`, the rows reset to
none). Each save is stopped twice: by its disabled button AND by its
handler's own guard (`loaded` / `load_error`), the specs reaching the
guards past the buttons (`sp-ui-frontend.md`). The message span is
`audio-outputs-status` (`.save-status` is the form's alone: five Nastavenia
specs read it unscoped, Playwright strict mode). A stored entry missing from
`outputs[]` reads "uložený, nespustený" with its `outputs_problems` line as
the tooltip, marked "Hlásenie servera: …" (an unsaved one "neuložený").
A running row's latency reads the same on every type,
`sp_core::audio_outputs_save::latency_sk`: "oneskorenie N ms" (whole ms,
half away from zero; "oneskorenie: meria sa" at 0), so a VBAN row reads
"beží · oneskorenie 83 ms" and an ASIO row's chip "oneskorenie 71 ms"
(review round 2; VBAN read "beží · 83 ms" before). The row is split into
`OutputRow` + `AsioFields` / `VbanFields` / `LiveState` (no wrapper
element: the same DOM). A new row's id is above every
row AND every stored entry (a removed, unsaved row still runs under its id).
`style.css` gives the section the form's fieldset look, one framed grid
block per output. The mock refuses the cases the dashboard can send in the
server's order and words (every entry read first, then the counts, the host,
the port and duplicates; the id through `shown_id`'s rule) — a SUBSET of
the server's checks, never a stand-in for its tests, serves `outputs[]`
from the stored list with a `vban` object per enabled entry, and has two
knobs: `/__mock/fail-mode {kind: "settings"}` and `/__mock/outputs-skip
{ids}` (both reset by `/__mock/settings-reset`).

## Live gates (`e2e/post-deploy-audio-outputs.spec.ts`)

lv1 is OFF (#350, the owner 23.11.2026: lv1 is on the Dante network through
dsg's bridge now): a stored VBAN entry to `lv1.lan:6980` must be disabled,
read `disabled` and send nothing between two reads 2 s apart
(`audio-outputs-gate.ts::lv1OffFailures`); no such entry passes too. The
VBAN code stays (the owner: switch the output off, never delete the code).
FOH left VBAN on 5.11.2026 (#257). Then a temporary `e2e-96k` entry to a UDP receiver on
127.0.0.1 reads index 4, 200-frame INT24 packets, a contiguous counter
(480/s); `finally` restores the list stored NOW (an operator may have
saved one meanwhile) without the probe. The probe needs a STORED list first:
with none its PATCH would store one and the migration (only while no list
is stored) would never run, FOH off for good. Its loopback receiver takes a
4 MiB buffer. The file records no trace (it reads the settings). PP's
subset does not run it (PP has no FOH entry).

## ASIO outputs (`asio_out.rs`, `asio_win.rs`, `asio_format.rs`, `asio_state.rs`) — lane 3

**The entry.** `type: "asio"`, `asio: {driver, channels: [left, right]}`,
0-based (the dashboard shows them 1-based through
`sp_core::audio_outputs::{asio_channel_index, asio_channel_shown}`,
wrapping: a typed 0 is stored as u32::MAX, refused "musí byť 1 až 512" and
shown as 0 again, never read as channel 1). The driver is 1..=128
characters with no control character; the channels are ≤ 511 and different.
At most 4 ASIO entries (`MAX_ASIO_OUTPUTS`; the per-type caps sum under 16,
the const assert). ONE entry per driver, a switched-off one included (DVS
takes one ASIO client): `validate_list` / the stored read refuse a second
(`driver_taken`, "pole „ovládač“ je už použité iným výstupom ASIO"). The
entry's `rate` is kept as stored and unused: `build_rate` is 0, so a
network-rate change never rebuilds an ASIO output.

**azo 0.4.0** (main-session ruling 10, `default-features = false`: no
`oneshot` host): `driver::Metadata::enumerate` reads HKLM\SOFTWARE\ASIO
(no COM, `list_drivers`); `driver::SafeHandle::new(&clsid)` initialises COM
as an STA on the calling thread and uninitialises it in its own `Drop`,
which runs BEFORE its interface field is released (`!Send`: it lives on the
output's worker). So the device holds the thread's STA itself
(`asio_win::ComApartment`, its last field, from `new` until it is dropped):
every driver release happens inside the device's apartment (review round
1; azo's own host does the same, `host.rs:105-111`; azo 0.2.1's InitGuard,
which iemmixer ran, dropped the driver first). A failed `SafeHandle::new`
leaks azo's own init count; inside the device's STA that init cannot have
failed, so `open` balances it. `use azo::driver::Driver` for the methods;
`dispose_buffers`. azo-sys 0.3.2: the sample-type codes (Int16/24/32LSB
16-18, Float32LSB 19, Int32LSB16/18/20/24 24-27), `Callbacks` = four
context-less `unsafe extern "system"` fn pointers. azo-sys needs bitflags
≥ 2.13.2, so the lock moved bitflags 2.11.1 → 2.13.2.

**The worker** (`asio_out.rs`, `AsioWorker::step`, one thread per entry,
`run_asio_worker`, NOT an MMCSS thread: it must never pre-empt the driver's
own callback thread and the ring holds two slots or more):

- closed: open when the backoff allows (2 / 10 / 30 / 60 / 60 … s, a run of
  60 s resets it, the count saturates); the driver's rate (admitted 8–384 kHz),
  preferred buffer, output channels and one sample type are READ (the
  `AsioDevice` trait has no setter); a new servo, `Asrc` and `Splice` for
  that rate; a ring of target + 11 slots + the slot of lead + one block; start. A failed open
  releases the driver and shows its reason.
- running: each block → `Servo::observe` (the ring + the splice's 5 ms hold,
  the splice's pending skip, the hand-off lateness, the card's consumed
  frames) → `Asrc::set_correction_ppm` (the slew lives here) + the priming or
  a hard re-centre through
  `frames_from_100ns` into `Splice::insert` / `skip` (an `Ordering` match:
  `if > 0` / `else if < 0` would give a `>=` mutant that inserts 0, an
  equivalent survivor) → the ring. A closed output drops the blocks it is
  handed.
- open drops the blocks queued while the driver opened (stale by the open's
  duration; an INFO, never `blocks_dropped`), so the servo's first block is
  fresh.
- **a driver that gives no clock** (the owner's ruling, #233, 8.10.2026,
  verbatim on the ticket: it must not get stuck, loop or crash, and must
  work by itself once DVS runs). Found live at PP: DVS opens but never
  calls back while PP's network has no Dante PTP clock. Before the fix
  every 2 s "stall" run piled blocks into a ring nobody took (an excess
  hard re-centre every few slots: `hard_recentres` 25 → 49 in a minute)
  and reopened with the escalating backoff. Now (`asio_state::clock_step`,
  pure, its edge table in `asio_state_tests.rs`; `AsioWorker::step`):
  - the driver's TICKS count from the priming (`Run::consumed_at_prime`,
    the frames the card had taken when the first block primed the ring;
    the glue counts every buffer switch, primed or not): a burst of
    callbacks at the open, then nothing, is no clock (review round 8), at
    the first open and at every reopen during a wait (review rounds 9-10:
    `clock_step` takes `primed`, and a tick while waiting before the run's
    priming is `Quiet`, so the output never flips to running for a burst);
  - after the priming, a block goes to the servo and the ring only once
    the driver ticked; until then it is dropped and the ring keeps its
    priming (no re-centre, no overflow). Deliberately NOT "a tick since
    the last block": a callback period over one slot (2048 frames at
    48 kHz, 42.7 ms) would lose real blocks;
  - no tick 2 s after the open (`NO_CLOCK_100NS`): `waiting`, reason
    `no_clock` ("ovládač nedáva hodiny — napr. DVS nebeží alebo chýbajú
    hodiny Dante PTP"), ONE WARN, the driver kept open, `retry_in_s` none;
  - still no tick 60 s after an open (`NO_CLOCK_REOPEN_100NS`): closed and
    opened again at once, every 60 s for as long as it lasts, a DEBUG each,
    `clock_waits` counting them — never a reset, a backoff or a fault; a
    reopen during the wait logs at DEBUG (its "opened again" line and the
    count of stale queued blocks it drops; review round 10: that count was
    an INFO, up to 1 440 a day) and keeps reading `waiting`;
  - the first tick ends the wait: ONE INFO, `running`, and the servo starts
    afresh (its run so far observed one block, up to a minute earlier; the
    next block it observes primes it to the target). Known limit (review
    round 10): the card then first plays what the run's priming left in
    the ring, ~62 ms of silence and the run's first block, up to 60 s old,
    once per clock arrival;
  - the stall watch runs only for a driver that ticked: one that ticked
    and stops is a stall (2 s, `stalled`, `resets`, the 2 / 10 / 30 / 60 s
    backoff), as before;
  - tests: `asio_out_tests_silent.rs` (never ticks: waiting from block 60,
    reopened at blocks 1800 / 3602 / 5404 / 7206; ticks only before the
    priming; ticked then stops; a card that starts late) and
    `asio_out_tests_clock.rs` (silent 5 min, then ticks: running from the
    next block, 1 WARN + 2 INFO — the first open and the clock — read from
    a scoped `tracing_subscriber` writer, the reopens at DEBUG; a burst
    at every reopen stays waiting; the clock's arrival starts a fresh
    servo, so a ring left under the floor only primes; a reset during the
    wait ends it, the reopen a fresh open; a reopen during the wait logs
    its stale blocks at DEBUG; a clock reopen keeps the closed run's
    counters, review round 11).
- **a card that ticks far off its driver's rate** (#229, the owner's
  ruling 9.11.2026: PP's SoundGrid server is off on purpose outside
  services, and SongPlayer must wait calmly on it — no hard re-centres, no
  ledger losses; the main session's option H, comment after 6780869565).
  Measured on PP: Waves SoundGrid with its network off opens at 44 100 Hz /
  1024 frames (96 000 Hz with it on), calls back every 23.2 ms and takes
  ~2.9 % (~29 000 ppm) more than its rate — ~100× the servo's ±300 ppm,
  so the floor spliced silence in every second. Now (`asio_state::RateWatch`,
  pure, `asio_state_tests_rate.rs`; the worker's side in the child module
  `asio_out_rate.rs`, `asio_out.rs` being at its cap):
  - every run compares the frames the card took with the clock in
    back-to-back windows of max(10 s, 500 driver buffers)
    (`rate_window_100ns`: one buffer stays under 0.2 % of a window; PP's
    1024 / 44.1 kHz = 11.6 s), from a quarter second of ticks after the
    run's tick base (`rate_settled`: the open's first callbacks never weigh
    in); a read at the window's start instant keeps it, one that goes back
    starts it again; over 1 %
    off (`OFF_RATE_PPM`, `consumed_ppm`) is no usable clock;
  - a gap in the card's callbacks (a driver stall, under the 2 s stall
    watch) is no rate (review round 2: a 1 s stall across a window's edge
    read short in BOTH windows and stopped a healthy playing card):
    `RateWatch::track`, called at every rate step, starts the windows and
    the strikes again when the card moves after more than 100 ms or three
    buffers (`rate_gap_limit_100ns`) without a callback. While a stall
    lasts it cannot be told from a slow card, so a window closing inside
    it is still judged (a silent proof's one strike; a playing run's first
    strike, which the gap then clears);
  - an open at the network's rate PLAYS AT ONCE, as before (a healthy
    card's run is unchanged: every older pin held); there the verdict
    needs two off windows in a row (`OFF_RATE_STRIKES_PLAYING`: a driver
    stall straddling a window's edge clears the strikes, below), then
    `waiting`, reason
    `clock_off_rate` ("karta neberie zvuk svojou frekvenciou — hodiny sa
    nedajú použiť (napr. SoundGrid bez siete)"; Dante: "zariadenie Dante
    neberie zvuk …"), ONE WARN, and the driver is closed and opened again
    at once (its primed ring would drain into underruns) to wait silently;
  - a SILENT open feeds nothing (no priming, so no underrun is counted, no
    servo, no re-centre) until ONE window proves the rate: a reopen at the
    rate and buffer the card was found off at, or an open at a rate other
    than `audio_network_rate` (the `rate_note` condition; the outputs task
    passes the network's rate to an ASIO output only,
    `AsioOut::with_network_rate`, carried in `AsioSpec::network_rate`
    across the host's pipe — a Dante output has none and never proves
    silently). It reads `opening` while it proves, then `running` (one
    INFO; the next block primes), or `waiting` `clock_off_rate` (the WARN
    once per wait), the driver kept open and opened again 60 s after its
    open (`reopen_for_clock`, the `no_clock` cycle, decided by the wait
    alone: a card found off is always a silent run; a DEBUG,
    `clock_waits`, never a reset, a backoff or a fault);
  - a silent proof decides on ONE window, a playing run on two (review
    round 1): the error budget of a healthy card is ~0.4 % (one buffer at
    each window edge, 2/500) + ≤ 0.33 % (a date step's remainder, ≤ one
    slot per 10 s) + a late callback at an edge; a false verdict there
    costs only a 60 s calm wait of a card that is silent anyway (one off
    the network's rate), while a playing card's false verdict would cut
    live audio, hence its second strike;
  - the cost, named (review round 1): at the network's rate an off-rate
    card plays ~20.5 s (two windows) before the verdict, ~1 hard re-centre
    a second meanwhile (ledger losses), once per output build; a card off
    the network's rate is silent for ≥ 10.25 s (up to ~23 s at 2048 /
    44.1 kHz) after every open, a reopen after a stall or reset included;
  - a silent run takes its tick base at its first step
    (`Run::clock_base`; the priming keeps a base already taken), so a
    burst at the open then nothing is still `no_clock`;
  - an open at another rate or buffer than the one the card was found off
    at is a fresh open (SoundGrid's network back: 96 kHz runs at once);
  - the ledger records nothing of the wait (`out:<id>` is gated in only
    while running), and the live gate counts a `clock_off_rate` output
    like a `no_clock` one (`waitingForClock`);
  - known limit: the network's rate is read when the output is built; an
    ASIO output is not rebuilt on a network-rate change (`build_rate` 0),
    so it keeps the old rate for the silent-proof choice until its entry
    changes or SongPlayer restarts;
  - tests: `asio_out_tests_rate.rs` (PP's case at ±29 000 ppm from the
    first open: opening, waiting from block 358, reopened at blocks 1800 /
    3602 / 5404 / 7206, no fault, no block sent, WARNs: the buffer's note +
    one; a reopen at 96 kHz runs at once; a 48 kHz card on a 96 kHz
    network proves itself in 10 s then runs; ±29 000 ppm at the network's
    rate caught at block 611, nothing moving after it; ±300 and ±9 000 ppm
    run on for 80 s; a 1 s callback stall across a window's edge plays on;
    only an ASIO output carries the network's rate).
- close: a reset request or a buffer-size change (answered 0: never
  resized live), a rate change of 1 Hz or more (`sampleRateDidChange(0)` =
  a lost clock, code `clock_lost`, "ovládač stratil hodinový signál": a
  slot marks a report with its own flag, since 0.0's bits are 0), or 2 s
  with no callback from a driver that ticked (`StallWatch`; one that
  never ticked waits for its clock, above). "waiting", the reason and the retry are
  published BEFORE the device is closed (a vanished driver can block its
  stop or release; review round 2), and the closed run's ppm, rate_ppm,
  lock and latency are cleared (the counters and the last open's driver
  rate / sample type stay; since the ruling `offset_ms` and `slew_eta_s`,
    are cleared too). EVERY counter (underruns, overloads,
  overflows, hard re-centres, resets) counts since the output was built: a
  run's device, servo and ring count from 0 again, so the worker adds each
  closed run's into one `Closed` (review round 3). `kAsioLatenciesChanged`
  re-reads the driver's output latency
  (`AsioDevice::output_latency_frames`), so `latency_ms` follows it.
- a lost clock stays a lost clock: ONE predicate, `asio_state::lost_clock`
  (under 1 Hz), names a rate report (`close_reason`, through `rate_change`)
  and a read (`admit_rate`), and `getSampleRate`'s ASE_NoClock is one too
  (`sample_rate_error`, pure; the glue only calls it): a reopen during the
  outage reads `clock_lost` again, never a refused rate or "the rate
  changed to 1 Hz" (review rounds 3–4). Its text: "the driver lost its
  clock (no rate)".
- a close publishes the run's counters with it (`Closed::write`): a driver
  that never comes back still shows what the output did.
- the backoff runs from the step that decided the close, not from the end
  of the release: a release that blocks for seconds reopens right after
  it; a driver still busy then is refused `busy` and the next wait is
  10 s. Kept (the worker step takes one instant; a busy driver costs one
  retry).
- one holder per driver in the process (`asio_hold`, `asio_win::HELD`): a
  device holds the driver's name before it reads the registry or loads
  anything, and gives it back after the driver is released. A rebuilt
  entry's successor starts while its predecessor still releases the same
  driver (`apply` starts the new output before it discards the old), so it
  is refused `Reason::Held` (code `held`, "predchádzajúci výstup ešte
  neuvoľnil ovládač") and asks again every 50 ms, for 2 s, then every 2 s (#289): never two
  instances of one driver in one process (review round 1; before, it
  waited only if the driver happened to refuse the second init).
- the process exit does not wait for the release: the box stops SongPlayer
  with `taskkill /F` (every deploy, the scheduled task), which no
  in-process join could cover, so the driver is torn down with the process
  and the next start opens it like any other open (busy → the backoff). Box
  evidence for DVS: the MAIN SESSION OPS read the entry after the deploy
  that follows its addition.
- every open, failed open and close is logged with the reason and the retry.

**The glue** (`asio_win.rs`, `#[cfg(windows)]`, excluded in
`.cargo/mutants.toml`): 8 static callback slots, two per entry (a replaced
output's old worker may still hold its slot while its successor starts).
The buffer switch pops its frames from the `rtrb` ring into a scratch
allocated at start, writes L/R into the two configured channels in the
driver's type and zeroes every other channel and the frames the ring did not
deliver (`asio_format::fill_channel`), counts an underrun only once primed,
and only counts in atomics — no allocation, lock, log or syscall. Messages
are counted and answered by `asio_state::reply` (iemmixer's table). `close`
stops a STARTED driver (a driver whose start never ran is not stopped),
unhooks the stream, frees it only once no callback is inside it, disposes
the buffers, drops the driver (inside the device's COM apartment), gives
the driver's hold back, THEN releases the slot. Its wait for the in-flight
callback PUMPS the thread's messages (a driver may need them to finish a
callback; iemmixer `asio.rs:484-504`, review round 5; the bound is 1 s,
iemmixer's 2 s). A callback still inside after that second PARKS the
device (iemmixer `asio.rs:487-500`, review round 2):
the stream is leaked, the buffers are not disposed, the driver is
forgotten (never released), the slot stays claimed (its in-flight count
is the callback's) and the hold is kept for the process's life, marked
parked (`DriverHold::park`, `DriverHolds::is_parked`); every later open of
that driver — this device's, or the output that replaces it — is
`Reason::Parked` (code `parked`, "ovládač zamrzol — pomôže len reštart
SongPlayera"), never retried: the worker keeps the output closed for good
(`NEVER`), `retry_in_s` is None and the WARN is logged once (review round
5). It parks only when no read of the in-flight count saw 0 within the
bound (once 0 was read, the unhooked slot gives a later callback no
stream). Known limit (iemmixer's too): a driver whose `stop()` never
returns (its callback stuck) hangs the worker before the park check; the
row stays at its last waiting reason with a frozen "ďalší pokus o N s", an
edited entry's successor reads `held`, and only a restart of SongPlayer
helps. Two more edges, kept (review round 6): a device that parks INSIDE a
close shows the close's normal countdown until its next open answers
`Parked` (at most the backoff, ≤ 60 s); and a parked device's thread pumps
no messages any more (the worker stays closed), so a callback blocked on
this thread for good stays blocked — both inside a state only a restart
ends.
`outputReady` is not called: the plan allows it from the callback, but
one driver buffer (1.3 ms at DVS's 128 frames / 96 kHz) is noise against
the 66.7 ms target, and the call would go through a raw pointer to a
`!Send` STA handle on the driver's thread, a path no CI runner can
exercise (no driver). `poll` pumps the thread's window messages. The rate,
the clock source and the panel are never touched: the Test Integrity job
fails on the names `set_sample_rate` / `set_clock_source` /
`open_control_panel` / azo-sys's raw `control_panel` anywhere under
`crates/` (word boundaries: a method call, a UFCS call or a spaced one).

**Status** (`outputs[i]`): `rate` = the driver's, `format` = its sample type,
`latency_ms` = the servo's + the resampler's + the driver's output latency
(66.625 + 4 = 70.625 ms on the scripted 96 kHz / 128-frame driver; 0 until
the servo measured its first 1 s window), `asio`
= `{driver, channels, driver_rate, buffer_frames, out_channels,
sample_type, ppm, rate_ppm, locked, latency_ms, offset_ms, slew_eta_s,
underruns, late_blocks, thin_margins, resets, hard_recentres, last_hard_recentre {cause, ms,
lateness_ms, ago_s}, overflows, overloads, retry_in_s, reason_code,
clock_waits, resyncs, callback_gap_max_ms, late_callbacks, fast_callbacks,
last_late_callback {gap_ms, ago_s}}` (the last five: "Resync requests and
the callback timing" below; the
servo's fields: the owner's ruling above), and while it runs a `note`
when the driver's rate is not `audio_network_rate` or its buffer is over a
third of a grid slot (1/90 s, lane 2's envelope); the task WARNs a note once
per change. Off Windows an ASIO output never opens: "ASIO runs on Windows
only" (`start_output_thread` → `start_asio_thread`). The task's
`StartThread` takes the built `OutputSink`, so a unit test on the Windows job
starts no real worker. `GET /api/v1/audio/asio-drivers` = `{drivers: […]}`
(the registry, on the blocking pool; empty off Windows). An absent
`HKLM\SOFTWARE\ASIO` key (HRESULT 0x80070002 / 0x80070003,
`asio_state::registry_key_absent`) is an empty list; any other registry
error answers 500 "the ASIO driver list could not be read: {why}"
(`drivers_answer`, release review), so the dashboard's "Zoznam ovládačov
ASIO sa nenačítal" names a real failure, never "no driver". The mock's
`asio-drivers` fail-mode answers the same text.

**Resync requests and the callback timing** (PP's Waves SoundGrid output
pops, #233 design comment on the ticket; `asio_out_events.rs`, a child
module of `asio_out.rs` for its 1000-line cap):

- `kAsioResyncRequest` (answered 1 by `asio_state::reply`; the slot's
  `resync` flag, `DeviceEvents::resync`) is COUNTED and WARNed only
  (`Resyncs::note`): `resyncs` since the output was built (a worker
  counter, like `resets`; several requests inside one 10 ms poll are one),
  one WARN per resync, at most one per 5 s with the count held back
  (`WarnLimiter`). The drift servo, the ring and the driver run on
  untouched: no rebase, no priming, never a close and a reopen (a
  SoundGrid driver takes ~10 s to open again). The main session's
  decision (#233, measurement first, "no change ships on a guess"): a
  rebase was built and dropped, because a fresh servo's priming splices
  the small error (a ~10 ms fade dip per resync). What to do about a
  resync is decided on PP's measured evidence (`resyncs` next to the pops,
  `last_late_callback`, the underruns). Tests: `asio_out_tests_resync.rs`
  (the count; a twin worker fed the same blocks with no resync: the same
  status but the count and the same samples played; no close or reopen;
  two runs with a resync in each, no other counter moved).
- The buffer switch times itself (`asio_win.rs`, atomics only): an
  `Instant` (QueryPerformanceCounter) read against `CALLBACK_EPOCH`, a
  `OnceLock` the first `start` sets OUTSIDE any callback (the callback only
  `get`s it); `note_callback` swaps the slot's `last_callback` (`-1` =
  none yet this run, set by `clear_counters`), keeps the gap as the poll's
  max (`fetch_max`, swapped to 0 by `poll`) and counts its kind by the pure
  `asio_state::callback_gap_kind(gap, period)`: over TWO buffer periods
  `Late`, under a QUARTER `Fast` (a catch-up burst), both bounds `Normal`
  (pinned at 10 000 and at DVS's 13 333 = 128 frames / 96 kHz). The period
  is `frames_to_100ns(buffer_frames, rate)`, stored by `start`.
  `DeviceEvents` carries `callback_gap_max_100ns` (per poll),
  `late_callbacks` / `fast_callbacks` (per run, monotonic; the fake counts
  scripted ones per run like a slot).
- The worker (`CallbackTiming`, `Run::count`): `callback_gap_max_ms` = the
  longest gap since the output was built; `late_callbacks` /
  `fast_callbacks` add each closed run's like the overloads (`Closed`);
  `last_late_callback` = the longest gap of the last poll that saw a new
  late buffer switch, and its age, which keeps counting while the output
  waits — to line it up with a pop. Tests: `asio_out_tests_timing.rs`, the
  glue's on the Windows job (`asio_win_tests.rs`).
- The dashboard's first ASIO line shows "resynchronizácie ovládača N"
  (`asio-resyncs`, `sp_core::asio_resampling::RESYNCS_TIP`) once N > 0;
  the callback timing is API-only.

**Dashboard.** "Pridať výstup ASIO" (waits for the driver list) adds an ASIO
row on the first listed driver, channels 1 / 2. Each row shows its type and
only its own fields (`<Show>` on a `Memo` of the type); a stored driver the
box does not list stays, marked "(nenájdený)" only once the list was READ
(`sp_core::audio_outputs::asio_driver_options`: an unknown list — still
loading, or its GET failed — marks nothing, #225's "claim only what you
were told"); "Pridať výstup ASIO" is off while the list loads, after a
failed read ("Zoznam ovládačov ASIO sa nenačítal", mock: `/__mock/fail-mode
{kind: "asio-drivers"}`) and on a box that lists no driver ("V systéme nie
je žiadny ovládač ASIO"), its title from
`sp_core::audio_outputs::asio_add_refusal`; the rate reads "podľa
ovládača". A
running ASIO row is two lines of chips (the owner, comment 6053701047: "chýba
mi resample informácia"; pure in `sp_core::asio_resampling`, each figure
with its own Slovak tooltip, " · " between them so a line also reads whole):
"beží · oneskorenie 71 ms · výpadky 0 · núdzové skoky 0" ("oneskorenie:
meria sa" while the server reads it 0), then the resampling — "48 → 96 kHz"
("48 kHz bez prevodu" at the program's rate), "karta +0,4 ppm voči
SongPlayeru (odhad zamknutý)" ("… odhad sa ešte meria" before the lock),
"korekcia −0,7 ppm (uberá vzorky)" / "(pridáva vzorky)", "oneskorenie v
cieli" or "dorovnáva
odchýlku +12,3 ms · ešte asi 45 s", and "posledný
núdzový skok pred 3 min: +65,0 ms (v zásobníku chýbal zvuk)" after a fault
("zásobník by pretiekol" for an excess).
Numbers the Slovak way (tenths half away from zero, a decimal comma, a true
minus). Mock knob `/__mock/asio-resampling {id, …}` (reset by settings-reset);
a waiting one its reason in
Slovak (`asio_reason_sk`, by the server's `reason_code`; every
`Reason::code` has its text, pinned on the server) and its next try, none
for `parked` (`asio_waiting_text`). Mock: two drivers (or a 500, the
fail-mode above), the server's ASIO refusals, an enabled ASIO entry running
at the network rate, `/__mock/asio-state {id, reason_code, reason,
retry_in_s}` and `/__mock/asio-measuring {ids}` (latency 0), both reset by
`/__mock/settings-reset`.

**Tests.** The worker over a scripted `FakeDevice` (`asio_out_fake.rs`);
every exact pin (the 5 436-frame ring after the card's callbacks, 8 636 after
the first block, the 56 623-frame overflow of a block stamped a second ahead,
133 underruns, the busy retries at 0 / 2 / 12 / 42 / 102 / 162 s, two
overflowing runs reading 56 623 then 113 246, the 61-slot stall)
comes from a scratch model of the worker over lane 2's servo and rubato
models. The
servo's own latency figure is 66.625 ms whether the held frames are added or
subtracted: only the RING pin sees that mutant. The glue runs on the Windows
job (`asio_win_tests.rs`: the copy-only buffer switch over heap buffers,
every slot's four callbacks, messages, a 0 Hz report, a closed device
releasing its slot, a held driver refused before the registry is read, a
device holding its thread's STA until it is dropped, a callback stuck
past 1 s parking the device, its successor told the driver is parked,
`close` pumping the thread's messages while a callback finishes — a
"callback" a 10 ms thread timer's proc lets leave).
`asio_hold_tests.rs`
pins the holds on Linux.

**Live gate** (`e2e/post-deploy-audio-asio.spec.ts`, SNV's suite and PP's
subset): DVS is registered — checked only while an enabled ASIO output
plays on it (`dvsExpected`; #332, 18.11.2026: DVS is uninstalled on SNV
and PP, Dante runs through the native `dante` output); exactly
`SP_ASIO_OUTPUTS_EXPECTED` enabled ASIO-worker outputs (`asioCount`, #229
ROZHODNUTÉ 11.11.2026; SNV "1" and, since #332, PP "1": the native Dante
output; ci.yml / deploy-pp.yml). An
output in a calm wait for its driver's clock (`waitingForClock`: `no_clock`
or `clock_off_rate` — its device or network is off, PP's SoundGrid outside
services, run 43001397048) is an enabled output behaving correctly: on a
box with `SP_ASIO_CLOCK_WAIT_OK` "1" (deploy-pp.yml ONLY; review F1: on
resolume-snv a Dante / DVS output with no clock is a fault and fails) it
COUNTS, is named in the log (`[#233 asio] counted 2: measured ["out-3"],
waiting for a clock (not measured) ["out-2 (clock_off_rate)"]`) and is
NOT measured; a count that is off reads `asioCountReading`'s
"1 (measured: …; waiting for a clock: …)". Any other state of a
measured output (`gatedAsioOutputs`), a missing output, resets /
underruns / hard re-centres still fail. Each measured output runs, then a minute (1 800 blocks) at its
driver's rate with no underrun, no reopen, no hard re-centre (review
round 2), |ppm| ≤ 300 and a latency
over 0 and under the entry's delay + 1 s (`asioGateFailures`, unit-tested
in the mock suite; every output over the SAME minute, so the gate's time
does not grow with the outputs; the driver's `overloads` are logged with
the two reads, not gated: a driver's CPU-overload report is the box's
load, not the output's fault, and the gate fails only on what the output
does — underruns, reopens, the correction, the latency; `rate` vs `driver_rate` is a consistency check of two
fields the server fills from the same driver read). A failed read of
`GET /api/v1/program` never counts as zero outputs.

## The ASIO host process (`sp-audio-host.exe`, `crates/sp-server/src/audio_host/`) — #233, the spawn finding

**Why.** Measured on PP (11.10.2026, the ticket's ROOT CAUSE comment): every
child process SongPlayer spawned — the 10-min playlist sync's yt-dlp, a
`POST /api/v1/youtube/probe`, ffmpeg, the python workers — made the Waves
SoundGrid driver, loaded IN SongPlayer's process by its ASIO output, send
`kAsioResyncRequest` (+2…+5 resyncs per spawn, the deficit hard re-centres
= the pops, LV1's error counter). The same yt-dlp spawned from a shell: 0.
The owner's ruling: a systemic fix, "impossible in principle", never "spawn
less". ROZHODNUTÉ: no ASIO driver lives in SongPlayer any more; EVERY ASIO
output runs in the ASIO host process, which spawns nothing, whatever the
in-process mechanism was (handle inheritance was the leading hypothesis).
VBAN outputs stay in SongPlayer (no driver).

**The cause, measured after the host shipped** (0.80.0-dev, PP): with the
SoundGrid driver only in `sp-audio-host` (its module list), a
SongPlayer-spawned yt-dlp still caused 1–3 resyncs on out-2 every time —
the live spawn gate below caught it. An A/B/A run with a kernel trace
proved Windows Defender's scan of each process SongPlayer launches as the
cause, not the driver's process; Defender is off on PP and SNV, and a
separate production-environment guard (Defender / firewall / edition)
covers it. The owner kept the separate audio engine as the architecture:
no ASIO driver in the process that launches children, and the spawn gate
stays.

**Shape.** `sp-audio-host.exe` is a second `[[bin]]` of the Tauri package
(`src-tauri/src/bin/sp-audio-host.rs`, three lines: `sp_server::audio_host::
run_host_main`), so it links the same sp-server library and runs the
existing ASIO output UNCHANGED — `AsioWorker` / `run_asio_worker`, the
`asio_win` device and its callback slots, the servo, the ASRC, the splice,
the ring, `asio_hold`, the parked-driver rule. Only the block source and the
status sink are new. Why a Tauri bin and not an sp-server one: Tauri's NSIS
bundle installs every non-main bin of its package next to the main exe
(`MediaPlayer.exe` since #361, `SongPlayer.exe` before)
(tauri-cli 2.12 `get_binaries`: every `[[bin]]` + `src/bin/*.rs`;
tauri-bundler 2.10 `generate_binaries_data`: every non-main one into
`$INSTDIR`), it is built by the same `cargo tauri build` with SongPlayer's
own profile (unwind, line tables: `crash-diagnostics.md`) and gets the same
manifest (tauri-build links its resource into every bin,
`rustc-link-arg-bins`, so Common-Controls 6.0 for the Spout imports holds
too). `default-run = "SongPlayer"` names the main one (with two bins Tauri
marks none main otherwise). An sp-server bin would need its own release
build in CI (the root profile's LTO) and an `externalBin` with a target-
triple name.

Each ASIO entry has an `AsioOut` on BOTH sides, built from one `AsioSpec`
(`asio_out_remote.rs`, a child module of `asio_out.rs` for its cap: id,
driver, channels, delay; `AsioOut::from_spec`, `for_entry` builds one):
SongPlayer's side takes the program's blocks into its queue exactly as
before (`AudioOutputs::offer`), the host's side is the worker's.

- **SongPlayer** (`audio_host/client.rs`): the outputs task's ASIO starter
  (`start_asio_thread` → `client_win::start_remote`, Windows) registers the
  output with the process-wide `HostClient` under a numeric HANDLE (never
  the id: a rebuilt entry's successor, same id, is added before its
  predecessor is removed) and starts its forwarder thread `asio-fwd-<id>`
  (TIME_CRITICAL; `run_forwarder`: the output's queue in order, `RunGuard`
  like the worker; its stop — a removal, a replace, the shutdown — detaches
  it and the host discards its side). `send_block` never waits: a down host
  or a full data queue (256 frames) drops the block, counted ON THE OUTPUT
  (`AsioOut::note_unsent` → `blocks_dropped`, a WARN first and every 1000th;
  review round 1: a client-wide count the API never showed). The session
  (supervisor, writer, reader) runs on its OWN thread `asio-host-link`
  (TIME_CRITICAL, the 1 ms timer, a current-thread runtime of its own: a
  stall of SongPlayer's shared runtime never delays a block; review round
  1). The host's status reports (`Report::Status`, ~2 Hz) land in the
  output's live state (`AsioOut::apply_remote`: state, reason,
  `AsioStatus`, `blocks_sent`; the host's queue drops add to SongPlayer's),
  so `GET /api/v1/program` `outputs[i]`, the notes and the dashboard read
  as before; a host worker's START ERROR (a failed spawn, a panic: its
  `RunGuard`) crosses too and becomes the output's start error
  (`sp-audio-host: …`), so `RunningOutput::start_failed` rebuilds the
  output — a fresh worker in the host — never "running" with frozen
  figures (review round 1). The host's log lines are re-logged at their
  level under the target `sp_audio_host` (the line carries no level of its
  own: `.with_level(false)`).
- **The host** (`audio_host/host.rs`): reads SongPlayer's frames ONE at a
  time, in order (a read is never raced in a `select!`: `read_exact` is not
  cancel-safe), the hello first (its protocol must match, else the session
  fails), an add → `AsioOut::from_spec` + the worker
  (`asio_win::spawn_asio_thread(out, id, clock)` on a `RemoteClock`, below;
  a second add under a handle discards the first), a block → the output's
  queue with its boundary UNTOUCHED and its anchor taken as the session's,
  a remove → `discard`. A status task sends `Alive` and every output's
  status (with its start error) every 500 ms; ONE writer task sends the
  statuses and the log lines. At the pipe's end (SongPlayer gone) or a
  protocol error every output is discarded and `serve` returns them — a
  protocol error first sends `Ending {why}` (bounded at 1 s), so
  SongPlayer's session names the cause: the host's main gives the workers
  2 s to release their drivers, then exits. Its log filter is SongPlayer's
  (`info,sp_server=debug`, or `RUST_LOG`). The host runs at
  HIGH_PRIORITY_CLASS (like SongPlayer, #203), installs the panic hook
  (`sp-audio-host-panic.log`) and logs to `sp-audio-host.log` (both in
  `%ProgramData%\SongPlayer`, `launch::host_data_dir`; #261: both rotate
  to `.1` at 10 MiB, the log during a run too, `log_rotate`,
  `cache-sweep.md`) AND over the pipe, so a host whose pipe is down still
  leaves its log.

**The protocol** (`audio_host/protocol.rs`): one local named pipe per host
start, `\\.\pipe\songplayer-audio-host-<SongPlayer's pid>-<start>` (a new name
per restart; created by SongPlayer as the ONLY instance with remote clients
rejected; the host opens it, retrying a busy pipe for 5 s). Frames =
a little-endian `u32` body length, 1 ..= 65 536 (`check_len`, BEFORE the
body is allocated), then the body, its first byte the kind:

- 1 control (SongPlayer → host), typed JSON `Control`: `hello {protocol,
  anchor}` (protocol 3 since #289 step 3), `add {handle, spec}`, `remove {handle}`;
- 2 a block (SongPlayer → host), binary, built in ONE buffer (12 838 bytes
  with its prefix, `BLOCK_FRAME_BYTES`): handle `u64`, the boundary `i64`
  (SongPlayer's timeline, untouched), SongPlayer's time anchor (`i64`
  timeline + `i64` counter, written by the session's writer), flags `u8` (1
  samples, 2 substituted; `KNOWN_FLAGS` = 0x03, a literal pinned by a
  test), then exactly 3 200 LE `f32` when samples follow and nothing when
  not (anything else is refused); a block whose samples are not one
  program block is sent as silence, marked substituted (`BlockFrame::of`;
  the worker plays it as silence anyway);
- 3 a report (host → SongPlayer), typed JSON `Report`: `status {handle,
  snapshot}` (`wire_status.rs`: `AsioSnapshot` with its fixed words as
  text, read back against the known sets — an unknown state reads waiting,
  an unknown sample type "", the cause typed — the reason code taken from
  the decoded reason, every float sent finite: serde_json writes NaN as
  `null`, which the typed decode would refuse with the whole frame; plus
  the host worker's `start_error`), `log {level, line}` (one formatted
  event, ≤ 4 KiB cut on a character), `alive` (every 500 ms: a session
  that hears nothing for 5 s, `REPORT_SILENCE`, ends — a hung host is
  restarted) or `ending {why}` (the host ends the session; its last
  frame).

Never `serde_json::Value` (the `raw_value` rule): every JSON body is a typed
struct; `Reason` derives `Serialize`/`Deserialize`. A malformed frame ends
the session (the stream cannot be trusted after it). A clean end between
frames is `None`, a cut header or body `Truncated`.

**The clock across the pipe** (`audio_host/remote_clock.rs` +
`mono.rs`, review round 1: ONE source of truth). Every wall's timeline is
UTC − D(K), K the fleet relabel (`fleet_shift.rs`, #224 part 2), and K is
per PROCESS: a host with walls of its own would follow each date step
itself and could register an N one apart from SongPlayer's — every block a
slot off, a ~33 ms deficit under the 38.3 ms floor, a pop (the first
round's settled-offset `stamp.rs` was deleted for that). So the host makes
NO wall and reads NO relabel (`host_tests::the_host_makes_no_wall_and_reads_no_relabel`
scans `host.rs`, `host_win.rs`, `remote_clock.rs`, `asio_win.rs`):
SongPlayer pairs a reading of its own timeline (the link thread's
`WallVbanClock::new(WallClock::system())`, ticked at every write — the
in-process worker's old clock) with the box's ONE monotonic counter
(`mono::mono_100ns`: QueryPerformanceCounter, the same in every process)
— an `Anchor` — in the hello and on every block its writer sends; the host
keeps the latest (`SharedAnchor`) and every worker's `RemoteClock` reads
`anchor.timeline + (counter now − anchor.counter)`, never back (through a
wall's hold it waits for the line). The block's boundary crosses
untouched. A date step, a slew or a hold of SongPlayer's wall reaches the
host's "now" with the next anchor (a jump of the remainder r, as the old
worker's wall jumped), never whole slots.

**Lifecycle** (`client.rs::supervise`, `client_win.rs`, `restart.rs`).
SongPlayer starts the host when its FIRST ASIO output is built (a box with
no ASIO entry never starts it): `sp-audio-host.exe` next to SongPlayer's
own exe (missing → a waiting reason that names the path, never a crash), no
window (`CREATE_NO_WINDOW`), null stdio, at once into a Job object with
JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE (it dies with SongPlayer, `taskkill /F`
included; the deploy steps wait for `sp-audio-host.exe` too, `app-gone.ps1`,
before the installer runs), then its connect, bounded at 10 s, and the pipe's client
checked to be that process (`GetNamedPipeClientProcessId`,
`launch::pipe_client_is_host`: any other is refused). Ending a host is a
kill and the job's close, never a wait on the link thread. A start that
fails or a session that ends (the host died, closed its pipe, said
`ending`, or sent nothing for 5 s; a protocol error) →
every output reads waiting, reason `host_down` (`Reason::HostDown(why)`:
"the ASIO host process (sp-audio-host) is not running: …", Slovak "zvukový
proces ASIO (sp-audio-host) nebeží — SongPlayer ho spúšťa znova", no
`retry_in_s` shown), an output attached meanwhile too, and the host is
started again after the outputs' own backoff (`after_host_end` =
`failures_after_close` + `backoff_100ns`: 2 / 10 / 30 / 60 / 60 … s, a
session of 60 s resets it). The counters count since the HOST's output was
built: a host restart starts them at 0 (the spawn gate below reads that as
a failure). Not set on the Job: `JOB_OBJECT_LIMIT_ACTIVE_PROCESS` = 1 would
make a spawn impossible at the OS level, but an ASIO driver that starts a
helper process would then fail to open — a main-session decision.

**The host spawns nothing** — `audio_host/no_spawn_tests.rs` scans the
host's code path (the bin, `mod.rs`, `host.rs`, `host_win.rs`, the protocol
and status, `remote_clock.rs`, `mono.rs`, `log_forward.rs`, `launch.rs`,
`panic_hook.rs`, `log_rotate.rs`, the ASIO output and its glue, the servo, the ASRC, the
queue, the clocks, `pipeline_paced.rs`, `vban_out.rs`, `vban_packet.rs`,
`audio_out.rs`, `program_output.rs`, `mmcss.rs`; comments are not
scanned; dstack-resample's source is outside this repo) for `Command::new`, `process::Command`, `tokio::process`,
`CreateProcess`, `ShellExecute`, `WinExec`, `posix_spawn`. A new file the
host runs goes on that list; `client_win.rs` (SongPlayer starting the host)
is deliberately not on it.

**Tests.** `protocol_tests.rs` (every frame round-trips; malformed blocks,
unknown kinds and JSON refused; the length checked before a read; a clean
end vs a cut frame, a failed read; the log line cut; the block frame's
size), `wire_status_tests.rs` (a full snapshot unchanged through the JSON,
the start error, every fixed word, the reason's code, a non-finite figure
as 0), `remote_clock_tests.rs` (the anchor carried on the counter;
SongPlayer at K 5 where a host of its own would read K 4: the host reads
SongPlayer's timeline; a follow's jump, a hold never back; the sleep),
`restart.rs` (2 / 10 / 30 / 60 / 60,
the 60 s reset), `launch.rs` (the exe beside SongPlayer's, the pipe name
per start, `--pipe`, the data dir), `log_forward.rs` (one event = one
report at its level, through a real fmt layer; a full queue drops it),
`asio_out_remote_tests.rs` (the spec round trip, the host's report with
both sides' drops, host-down clears the run's figures and keeps the
counters), `host_tests.rs` — SongPlayer's client and the host's frame loop
over `tokio::io::duplex` on a multi-thread runtime, the test thread making
the blocking reads: blocks reach the host's output in order with their
boundary untouched and the host's clock on SongPlayer's latest anchor, the
stop removes it there; the host's status IS the output's status and its
start error makes `start_failed`; SongPlayer's end ends the host and
discards its outputs; the host's end leaves every output waiting
`host_down` (and one attached after); a silent host ends the session; a
host's `ending` names why, and the host sends it on a protocol error; a
host frame only SongPlayer sends ends the session; a block no session
takes is dropped on its output, and a stalled host pipe (the writer stuck)
never holds a forwarder: past the data queue's 256 every block is dropped
and counted at once; the hello / protocol / report refusals,
the session clock and add / replace / remove on `on_frame`; and the REAL
worker in the host over the scripted driver (`AutoCard`, draining on every
poll) on a `RemoteClock`, playing SongPlayer's blocks, SongPlayer's output
reading it running at 96 kHz Int32LSB.

**The live gate** (`e2e/post-deploy-audio-asio.spec.ts`, SNV and PP, third
test; the decision in `e2e/asio-spawn-gate.ts`, unit-tested in the mock
suite by `asio-spawn-gate.spec.ts`): every gated ASIO output running
(`spawnCounters`: enabled, not waiting for a clock, running; with the
calm-waiting ones they make `SP_ASIO_OUTPUTS_EXPECTED`, `spawnReady`, #229,
and with none running the probe is skipped), its
`resyncs` + `hard_recentres` + `blocks_sent` read, `POST
/api/v1/youtube/probe` (one SongPlayer-spawned yt-dlp, 200 whatever
YouTube answers; it FAILS when the answer says yt-dlp is not ready yet,
`probeSpawnFailures`: nothing was spawned), ONE bounded 5 s
settle (`SETTLE_AFTER_SPAWN_MS`: the host reports every 500 ms, the spawn's
resyncs came within ~2 s on PP; an absence cannot be polled), read again:
FAIL when any output's resyncs or hard re-centres grew, its counters or
its `blocks_sent` went back (the host restarted: a restart with 0 / 0
counters shows only there) or it no longer runs (`spawnDisturbances`).

**CI / packaging.** Build Tauri checks BOTH exes' embedded manifest for
Common-Controls 6.0 and lists the NSIS installer with 7-Zip: no
`sp-audio-host.exe` in it fails the build. `.cargo/mutants.toml` excludes
`audio_host/client_win` and `audio_host/host_win` (Windows glue); every
decision is in the Linux-tested modules.

**Box acceptance (MAIN SESSION OPS, PP; Defender off, above).** With the
0.80.0-dev.1 counters:
a `POST /api/v1/youtube/probe` and a `POST /api/v1/playlists/<id>/sync`
cause 0 resyncs and 0 hard re-centres on out-2 (Waves SoundGrid), the
10-min periodic sync passes silently on LV1, Dante out-3 stays clean;
`Get-Process sp-audio-host` runs at High, is gone after
`taskkill /F /IM SongPlayer.exe` (the exe is `MediaPlayer.exe` since #361).

**Notices.** rtrb 0.4.0 (MIT OR Apache-2.0; its LICENSE-MIT has no copyright
line, its Cargo.toml names the authors), azo 0.4.0 and azo-sys 0.3.2 (MIT,
identical LICENSE files) are in `THIRD-PARTY-NOTICES.txt`, each pinned
against `Cargo.toml` by a test in `asio_out_tests.rs`.

**Start-up underruns (release review, item 1 of the closing lane): not
pinned from the code, no counter change** (the owner's slew ruling above
answers SNV's other finding, the 45 re-centres). Before block k the ring holds
target − 5 ms (the splice's hold) − L_k (block k's hand-off lateness), not
anything the first block left: the resampler's first process (3 196
frames at 96 kHz), the servo's start re-centre against `Splice::new`'s
max insert (the ring's capacity) and a late or bursty first block all
leave that relation intact. An underrun then needs a block over ~61.7 ms
late or a missing boundary. What a box measurement must show to name the
cause (design comment 6053021913 on #233): `GET /api/v1/program/trace`
rows that are late or missing, together with `outputs[i].asio.underruns /
hard_recentres / last_hard_recentre / latency_ms / blocks_sent` and
`health.resyncs` polled every
200 ms over the first 60 s after a restart.

Ruling 4 closed (#233 lane B): the `vban_*` keys and
`sp_core::config::SETTING_VBAN_*` are gone (the migration section above;
V32, `db/mod_tests_v32.rs`).

## The SoundGrid loop check (`asio_loop.rs`, `asio_loop_search.rs`) — #233, 12.10.2026

**Why.** The owner's ruling (design comment "a SoundGrid loop check" on
#233): PP's LV1 loops PP's SoundGrid outputs back to PP's SoundGrid inputs,
and the driver's own resync requests proved no sufficient error detector
(LV1 counted errors while `resyncs` stood still). So an ASIO output can
compare what it sends with what returns, sample by sample, and name every
difference with its UTC time.

- **The entry:** `asio.loop_check: bool`, off when absent; sp-core's
  `AsioDest` writes it ONLY when on (`skip_serializing_if`), so every list
  stored before it, and the dashboard's PATCH bodies, stay byte for byte;
  the strict parser reads it (`asio.loop_check has the wrong type`). A
  changed value is a changed entry: the outputs task rebuilds the output
  (one driver reopen). It crosses the host's pipe in `AsioSpec`
  (`#[serde(default)]`, protocol unchanged). No dashboard control: PP's
  out-2 gets it through the API (MAIN SESSION OPS).
- **The taps** (`asio_win.rs`): `AsioDevice::tap_loop(LoopTaps)` (default
  no-op; the fake and the glue keep them) before `start`; the glue's start
  also creates the buffers of the driver's first `min(inputs, 8)` inputs
  (one supported sample type, else ONE WARN and the output plays
  unchecked) and says how many (`Started::loop_inputs`). The buffer switch,
  after the outputs, copies what it wrote (`copy_played`: the ring's frames
  through `clean_f32`, zeros for the frames it did not deliver) and each
  input read back (`asio_format::read_channel`, the inverse of
  `fill_channel`; `AsioSample::decode`, unclamped, a non-finite float
  silent) into buffers allocated at start, and pushes BOTH rings or
  NEITHER (`LoopTaps::push`, a full ring counts an overflow): the streams
  stay frame-aligned, still no allocation, lock, log or syscall. The rings
  are 1 s each (`loop_rings`, the received one sized for 8 inputs); a
  closed run's taps go with the device's stream (the analyzer sees them
  abandoned and its run ends).
- **The thread** `loop-<id>` (`spawn_loop_thread`), started ONCE per
  output by the worker through its seam (`AsioWorker::with_loop_start`; a
  recorder in every unit test), never the worker or the driver's thread;
  each driver start's rings reach it over a channel (`LoopLink::run`), and
  every worker step copies its status (`LoopLink::status`) into
  `outputs[i].asio.loop` (`asio_out_loop.rs`, running and waiting). It
  drains the rings every 10 ms (`LoopCore::tick`) and ends when the worker
  drops its link.
- **The search** (pure): which input carries the sent L and which the sent
  R, the round trip to the exact frame (≤ 0.5 s, rounded down to a whole
  coarse step: 22 048 frames at 44.1 kHz) and each least-squares gain, its
  polarity included. Coarse to fine: box sums over 16 frames at every
  16th lag (normalized correlation), the best 4 lags kept one per ±32
  frames (`offer`), refined at full rate ±32 frames, then the assignment;
  only lags whose sent window is over −50 dBFS (`has_energy`); a lock only
  on a window the judge reads `Ok`. One attempt per 0.5 s of returned
  audio while searching, over the last 8 192 returned frames, its range
  what the sent history holds: ≤ ~27 M multiply-adds an attempt at 96 kHz
  with 8 inputs (`search_work`), none while locked. A lock at a new round
  trip after a search the bad run started is a `slip` of the change
  (positive = the return comes later); a new driver run starts afresh (its
  first lock is no slip).
- **The judge** (`verdict`, one predicate for the search and the blocks):
  a 256-frame block is blind when every tapped channel's sent side is at
  or under −50 dBFS (mean square 1e-5); a return at or under 40 dB below
  what was expected (gain² · Σ sent²) is a `dropout`, a residual (return −
  gain · sent) over it a `mismatch`. A run of one kind is ONE event (its
  frames = the run's length, its UTC time its first block's); 8 bad blocks
  in a row search again (`RESEARCH_AFTER`). `no_return` = 10 s of sent
  energy with no lock. The judge walks a COUNT of whole blocks (never a
  cursor: a mutant cannot hang it). An overflow drops this drain and the
  next on both sides and keeps the lock (the stream counts stay aligned;
  the judge resumes where both sides are whole).
- **UTC:** an event's time is the drain's UTC less the frames after its
  first block, at the driver's rate — it lags the real moment by the input
  latency and up to one driver buffer. One WARN per event, at most one per
  5 s with the count held back (`WarnLimiter`, keyed on the event's time).
- **Status** `outputs[i].asio.loop` = `{state: off|searching|locked|
  no_return, inputs: [l, r] (0-based, null = none), delay_frames, gain_db:
  [l, r], checked_s, blind_s, mismatches, dropouts, slips, overflows,
  last_event {kind, utc_ms, ago_s, frames}, recent: [≤ 32]}`; the counters
  count since the output was built (across its driver's reopens). `gain_db`
  is per channel (the spec's one figure cannot hold two fitted gains).
  Across the pipe it is typed (`WireStatus::loop_status`, every float
  through `finite_loop`, `#[serde(default)]`).
- **Known limits:** a strictly periodic program (a test tone) can lock a
  period off (the search keeps the first of equal lags), and the next
  sound that is not periodic re-locks as a slip; a gain changed on the
  console reads as a mismatch run, then a lock at the same round trip; a
  parked driver keeps its taps, so the analyzer keeps its last state.
- **Tests:** `asio_loop_tests.rs` (a scripted loop at 8 kHz fed 10 ms a
  drain: the schedule, the lock, every verdict, runs, the slip, no_return,
  an overflow, a new run, the 32-event list, a multi-block drain, the
  44.1 kHz range), `asio_loop_search_tests.rs` (the edges, between coarse
  steps, one channel, no lock on a foreign or mismatched return, shapes,
  the exact work, the 96 kHz bound, DC ties), `asio_out_tests_loop.rs` (the
  worker: taps per start, one thread per output, the status running and
  waiting, the closed run's taps), `asio_format_tests.rs` (decode /
  `read_channel` per sample type), `wire_status_tests.rs`, the glue's
  `the_buffer_switch_taps_what_it_wrote_and_the_inputs_it_read` (Windows
  job). Pins from a scratch Python model of the analyzer and the search.
- **Follow-up (owner, once measured):** PP's ASIO gate fails on any loop
  event during its minute.

## The native Dante output (#285)

- **Live on resolume-snv since 1.11.2026, never on PP** (the owner's hold).
  Since dstack v0.6.12 (dstack #102, 3.11.2026) every dstack crate is MIT OR
  Apache-2.0 (checked in the checkout's Cargo.toml files), so the license no
  longer keeps #285 off `main`. `THIRD-PARTY-NOTICES.txt` names dstack
  0.6.215 (dlink, dstack, dstack-audio-io, dstack-resample) with its
  LICENSE-MIT verbatim (it named 0.5.11 under the GPL until step 3).
- `type: dante` in the list, at most one, `DanteDest {device, ip}`: the
  device name by Dante's own rule, the `ip` one IPv4 of this PC (a second
  address beside DVS, `Place::Ip`).
- **`dante.nic` (#382): the network adapter by its Windows name** (`Dante70`),
  instead of the address. An optional serde field, no migration: a list stored
  before it reads and writes back byte for byte. Keep `ip` filled all the same:
  it guards the Dante network while the adapter is not found. It does nothing
  for a rollback: a build from before #289 step 4 reads its own `audio_outputs`
  ("Rollback" in step 4's section). With `nic`, `ip` may be empty and only
  picks one of several addresses on that adapter; a stale one does no harm.
  `DanteDevice::open` looks the address up in the guard's last read (at most a
  second old, never an interface listing on the output's thread). None, an
  unknown name or several: `Reason::Place` (`no_address`, `no_adapter`,
  `many_addresses`), a look every 2 s, no backoff, one WARN per reason.
  `poll` follows it: address gone = the device keeps running; another one =
  `address_changed`, closed and opened there after 2 s. An address that is not
  the entry's `ip` counts only after 5 s unchanged (`leg::SETTLE`, reason
  `address_settling` at an open): `if-addrs` lists Preferred addresses only, so
  one read can miss `ip` while the adapter holds a second one. An output off
  its `ip` goes back to it once it is there again for 5 s. So a renumbering is
  followed about 8 s after the new address appears. dlink's own
  `Place::Iface` neither waits nor follows. `outputs[i].dante.ip` in
  `GET /api/v1/program` is the address it runs on. Naming an adapter gives the
  whole adapter to Dante (`lan-mdns.md`, the guard).
- `DanteDevice` (`dante_device.rs`) implements the `AsioDevice` seam **in this
  process**, on every platform, with no `sp-dante-host` (the owner's ruling):
  `asio_out`'s worker, ring, `asrc_servo` and status serve it, so a second servo
  never appears. dstack by git tag (v0.6.298 since 16.12.2026, #401), no Dante protocol code here.
  #328 (dstack#366): every test Dante device serves on 127.0.0.1 —
  `.cargo/config.toml` `[env] DSTACK_TEST_LOOPBACK = "1"` reaches cargo test,
  nextest and cargo-mutants, and the stack then refuses any other address the
  lookup finds; `dante_device_tests.rs::test_ipv4()` is `LOCALHOST`. Never probe
  the routed address for a test device again: it announced mDNS onto dev1's
  LAN / Dante legs (dasio#127). A live test on a real network sets
  `DSTACK_LIVE_TEST=1` itself; a test binary run directly has no variable.
  The `[env]` reaches `cargo run` / `cargo tauri dev` too: never run SongPlayer
  through cargo on a PC with a Dante output (its device would be refused);
  the installed exe never sees the variable (dstack reads it at runtime).
  #285 step 2 (the owner's ruling via dstack #90: one rate conversion, in
  dlink, for every app): `DanteParams.rate` is `PROGRAM_RATE` (48 kHz, what the
  worker writes) and `network_rate` the entry's effective rate; `config()` sets
  `.sample_rate(rate).network_rate(network_rate)`, so dlink's `Rated` converts
  on the device's clock (fixed ratio) and the worker's `Asrc` runs at ratio 1,
  following drift only. The worker sees `buffer_frames` = the device block at
  48 kHz (64; block 128 since dlink v0.6.20, its pump threads at THREAD_PRIORITY_HIGHEST) and a latency of dlink's whole TX path
  (`Config::split().tx_path_ns`: dlink's budget is the app's TOTAL, the Dante
  latency, the margin and the converter's delay inside it; 15 ms since v0.6.28,
  10 ms in v0.6.22-27: P 8.36 ms, W 6 ms, a 0.64 ms half-band converter, after
  P 4.01 ms left a receiver 137 late packets in 1 h 50 min). The worker's own
  rate is therefore 48 kHz (`outputs[i].rate` / `asio.driver_rate`); the
  dashboard's conversion chip names the device's conversion instead (below). Step 3 (dstack
  v0.6.25): `asrc_servo.rs` and `asrc.rs` are adapters over dstack-resample's
  `asrc::Controller` and `Converter::drifting` (lane 2's section above; dstack v0.6.15 aligned
  the priming, the stall and the underrun fold with ours); sp-asrc is deleted. `RingProcess`
  is the stack's callback: like a buffer switch it allocates, locks and logs
  nothing. Two TX channels at the network rate on `dlink`'s defaults (24-bit,
  block 128, a 15 ms budget for the whole path, the `normal` profile). `Link`
  sets up and starts in one call, so a refused address fails the seam's `start`;
  only a refused config fails `open`. `Link` hides `PumpStats`, so a panicked
  callback no longer reads `faulted`: the worker's 2 s stall watch ends that run.
  The FOH console, read by dstack, judged dlink v0.5.1 on 2.11.2026: 3 h 17 min,
  8782 windows, late 0 in every one, peak max 4365 us, p99 3719 us, median
  2208 us at 10 ms latency. So the `normal` profile stands; the 31.10 rule
  against it applied to the old pump, not to dlink.
- **The control ports come from the first free dstack slot** (#324, design
  7004285679): slot k = ARC 4440 + k, CMC 8800 + k, flows 4455 + k, process
  id k, k in 0..15 (`dlink::slots`, re-exported by `dante_slots.rs` since
  #342; SongPlayer keeps only its own chooser: the lingering predecessor's
  ports, the holder naming). `DanteDevice::open` probes AFTER it holds `HELD` (a predecessor of
  ours has stopped and given its ports back), each port on the device's IP
  and then on the wildcard address (ConMon's 0.0.0.0:8800, dstack #200), and
  builds the stack's config on `Some(slot)`; no slot free = `None`,
  Dante's defaults, and the stack names the port. The RX / TX flow ports
  follow the slot by dlink's rule (29800 + 64k). A predecessor whose stack
  was still stopping after dlink's stop wait leaves its ports in
  `LINGERING`: its successor takes those same ports (fails its start on
  them and retries on the backoff, never a second slot beside our own
  device), cleared by the next start, and dropped when a start on them is
  refused on a port ANOTHER program holds (`keep_lingering`: the holder's
  pid is not ours), so the next open probes. A test device's own `ports`
  (`claim_slot`) is kept and nothing is probed. One INFO at the start
  (`device announced`, with arc / cmc / flows / process_id and `source`
  given / lingering / probed / defaults);
  `outputs[i].dante` carries `arc`, `cmc`, `flows`, `process_id`. A stack
  refusal (`"<what> on UDP <port>: …"`) is named with the port's holder
  where Windows tells (`dante_slots::holder_text`; the IP Helper's
  `GetExtendedUdpTable` + the owner's image in `dante_slots_win.rs`, no
  process spawned): "…; UDP 4440 is held by Arena.exe (pid 812)". The UI
  shows none of the four (no device-field list there).
- One Dante device at a time in the process (`dante_device::HELD`): `open`
  takes the hold, `close` (also at a drop: a dropped `Link` does not stop its
  stack) gives it back after the stack stopped. A rebuilt entry's successor
  starts while its predecessor still stops, so it reads `Reason::Held` and tries
  again on the backoff (2 s first), instead of failing on the Dante ports or
  announcing the name twice. A stack still running after dlink's 5 s stop wait is
  left to end (a WARN) and the hold goes back: a successor that finds the ports
  bound fails its start and retries on the backoff, never a parked output (the
  band's in-ears must return with no restart).
- `outputs[i]` = the ASIO worker's line under `asio` plus `dante`
  (`sp_core::dante_status::DanteFigures`) while a device runs: read through
  `DanteLink`, which the worker sets at the start and clears at the close, from
  `ctl::status`. Nothing on the audio path takes its lock. **The
  stack's status flags are 0 / 1, not booleans**: a typed `bool` fails the
  whole line (only the test on the real stack caught it).
- The dashboard's texts: `dante_status.rs` rewrites the ASIO chips by whole
  phrases (`karta` is feminine, `zariadenie` neuter: a word swap broke the
  grammar), and a test keeps `karta` / `ovládač` / `ASIO` out. A
  changed ASIO tooltip can need a new phrase there. Chip keys stay `asio-*`
  (#285 design 6809328088, item 3: the dashboard's tests and the mock key on
  them; only the words change).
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
