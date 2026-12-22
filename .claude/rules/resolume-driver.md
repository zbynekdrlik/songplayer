---
paths:
  - "crates/sp-server/src/resolume/**"
  - "crates/sp-server/src/playback/recovery.rs"
  - "crates/sp-server/src/playback/title.rs"
  - "crates/sp-server/src/playback/title_timers.rs"
  - "crates/sp-server/src/playback/handle_pipeline_event.rs"
  - "crates/sp-server/src/playback/seek.rs"
  - "crates/sp-server/src/playback/pipeline_types*.rs"
  - "crates/sp-server/src/playback/tests_title_seek.rs"
  - "e2e/resolume-reach-gate*.ts"
  - "e2e/post-deploy-resolume-reach.spec.ts"
---

# Resolume host driver — poll policy, NOT READY mapping, stale ids, RecoveryEvent, the wall title (#157, #217)

`resolume/driver.rs::HostDriver` is one task per Arena host. The steady state
runs only the light `GET /api/v1/product` liveness probe, every ~10 s with
jitter, and (#275, below) a by-id read of SongPlayer's tracked clip params
(~140 B each) every 30 s. The ~14 MB `GET /api/v1/composition` (the clip map) runs only when the
pure `FullRefreshReason::decide` asks for it (#157). Inside a not-ready
episode's fast window the driver ticks every 2 s instead (#217 addendum 2).

The full text of this rule is in `.claude/rules-reference/resolume-driver.md`, which is not loaded automatically: before you change this area, grep that file for the topic, or take the line number from the index, and read that section there.

## Index of the full text (line number: section)

- 12: SongPlayer never triggers an Arena clip (owner's ruling, #223, 9.10.2026)
- 24: Arena's REST answers before its composition has loaded (#217)
  - 31: An empty mapping is NOT READY, never a success.
    - 38: What the driver does now (`refresh_mapping(now)`):
    - 40: A not-ready refresh leaves `last_full_refresh_ok_at` / `last_full_refresh_ts` alone.
    - 44: It still calls `apply_outcome(true)`, because the REST answered.
    - 46: `decide` returns `NotReady` (log `reason="not-ready"`) on every tick for `NOT_READY_FAST_WINDOW` (120 s) from `not_ready_since`, skipping…
    - 49: The 2 s cadence (#217 addendum 2).
    - 59: **The cost.** A composition that never gets SongPlayer's clips costs 1 + 59 + 3 = 63 fetches in 5 min (0..118 s every 2 s, then 180, 240…
    - 65: A 2 s episode opens the breaker sooner.
    - 69: The fast path needs an ANSWERED last attempt
    - 85: Precedence: forced command > breaker-closed > NotReady > startup / TTL.
    - 88: The refresh that finds a SongPlayer token clears `not_ready_since` and fires a `RecoveryEvent` when the map changed and the step has not…
    - 92: A FAILED fetch with no SongPlayer clip mapped is not ready too
    - 120: An evicted map is not ready too.
- 133: A push answered 404 = a stale clip map (#217 addendum 2)
  - 135: Arena gives every clip and text param a NEW id on each relaunch
    - 141: Detection at the push choke point.
    - 145: **Only 404.** A 500 or a timeout is Arena's REST choking; a refresh would not help and costs ~14 MB…
    - 147: **The push step** (`driver_push.rs::run_push`, every title/subtitle command is its own driver step and clears `recovery_sent_this_step`)…
    - 159: How each push is retried (`retry_push`):
    - 172: `finish_push` is the one end of a push:
    - 175: The SAME clips came back = a refused id, not a stale map (`refused_ids_at`).
    - 191: **Logs.** The stale-map WARN is logged only when the refresh runs; a 404 that the retry window holds, or on a refused id, logs at debug (a…
    - 194: A HideTitle that 404s near a song's end
- 201: A relaunch with no push: the one-param probe (#217 addendum 3)
- 231: #275: SongPlayer's clip — tracked at each refresh, polled by id every 30 s
  - 236: **A full refresh** (`refresh_mapping`'s Ok arm, `note_sp_clips`): the body `fetch_mapping_inner` already parsed is handed to…
  - 243: **The poll** (`poll_sp_clips`, the LAST step of `on_tick_at`, after the tick's refresh): only with the breaker closed, an answered probe on…
  - 258: **A 404** = a stale map: `refresh_stale_map(now)` (`driver_push.rs`, the tail `run_push` had: the refused-id 60 s hold…
  - 270: **Any other failure** (a 5xx, a transport error, the budget): `unknown` until the next read; nothing counted, nothing refreshed.
  - 278: **The outage:** opening the breaker (`apply_outcome`) also calls `forget_sp_clips` (tracked `NotLoaded`, `unknown`) next to evicting the…
  - 281: **Publication:** `ResolumeRegistry::add_host` builds each driver `.with_sp_clip_store(sp_clip_store::global())`; one INFO per change of the…
  - 286: **Tests:** `driver_sp_clips_tests.rs` on the synthetic clock: the body read, the 30 s cadence (29.999 / 30 s), a relaunch caught by a 404…
- 295: The driver owns the wall title (#217 addendum 3)
  - 305: **States:** `Unknown` (startup; new title clip ids), `Hidden`, `Shown(text)`, and `FadingIn(text)` / `FadingOut`.
  - 310: `plan`, act only on a difference
  - 323: The state holds only for its clips.
  - 330: **No title clips mapped:** nothing runs and the state is kept.
  - 332: A `Resync` supersedes the title commands queued before it
  - 341: **A batch holds the tick.** `run` handles the whole drained batch (at most the 64-command channel, each fade ~1 s) before `select!` looks…
  - 344: `handlers::show_title` takes the formatted text
- 349: The RecoveryEvent forwarder (#217 addendum 3)
- 376: A write batch goes out on the endpoint its handler resolved (#217, `endpoint cache empty`)
- 402: Subtitle clips: blank, never skip (#217 addendum 2)
- 411: RecoveryEvent: only on a real recovery, one per driver step
  - 413: Only a real recovery fires one (#217 addendum 2):
    - 420: The accepted cost (design item 2).
    - 427: `show_title` fades opacity from 5 % to 100 %, so a SECOND `ShowTitle` while the title was up was a visible blink.
    - 434: **Why per step:** the engine's re-push for an event queues on the driver's own mpsc.
    - 439: **How:** `send_recovery_event` sets `recovery_sent_this_step`, and `on_tick_at` / the `RefreshMapping` arm / `run_push` clear it at the…
    - 442: **Rejected guard:** `consecutive_failures > 0` cannot be the guard.
    - 445: **The breaker close:** the probe's `apply_outcome` fires its event on the close, and the breaker-closed refresh in the same tick that finds…
    - 448: Counting events in tests:
    - 451: **Every host re-pushes.** The engine's `handle_resolume_recovery` ignores `host`, and the Resolume command forwarder sends to every host.
- 456: Engine side (`playback/recovery.rs`)
  - 462: The dedup DOES record a push the driver skipped against an empty clip map ("no Resolume subtitle clips found … skipping push"), and the…
  - 467: `ShowSubtitles` for each one whose display plan has a line at the cached position;
  - 469: ONE `HideSubtitles` only when none of them has a line (a blank plan position, or a song with no `lyrics_state`).
  - 474: that same one `HideSubtitles` when NO SongPlayer playlist plays on program.
  - 478: Otherwise a stale text Arena restored from its saved composition stays until the next line change, for the whole song, or over the next…
  - 481: The title is ONE `Resync` (#217 addendum 3), sent first.
    - 492: One clock: `TitleClock { video_id, show_at, hide_at }`
    - 500: A clock can have no window (review round 4, `TitleClock::shows`).
    - 505: Every `PipelineCommand::Play` calls `PlaylistPipeline::begin_play(start)`
    - 520: A Play on program re-syncs the wall at once (review round 4, `resync_after_play`, after every Play).
    - 533: The clock follows the song's REAL position (#217, residual 5861473237).
    - 585: **A title is due** when its pipeline plays on program with its own clock (`PlaylistPipeline::on_air_clock`) and that clock is…
    - 588: Read first, decide at the send (review round 2).
    - 597: The scene-on re-arms at the decision instant, before the send (review round 3).
    - 603: Every title sender puts Resolume first and never waits for cg OBS
    - 613: Why not the position (review round 1, 🔴).
    - 625: **Between songs.** `begin_play` cleared the clock, and a skip's late Position events do not matter any more.
    - 630: A scene-on re-arms the timers
    - 638: Both timers write the clip only on program, and a pause cancels them
    - 667: **One candidate at most** (#221 lane 2): a re-sync's title candidate is the wall owner's alone (`recovery.rs::title_candidate`, an…
    - 674: **The text** comes from `format_title_text` (one formatter, see above).
    - 678: **`cached_position_ms`** is the subtitle and pause position only.
    - 693: Pinned in `tests_scene_change.rs` (`Window::{Due, BeforeShow, AfterHide, OtherSong, NotStarted}`, the Play re-sync on and off program, the…
- 699: Testing the driver
  - 701: **One clock.** `on_tick_at(now)` → `run_full_refresh(reason, now)` → `refresh_mapping(now)` stamps `last_full_attempt_at`…
  - 707: **A composition sequence** is two mocks on the same path.
  - 711: A "steady state" fixture must carry a SongPlayer clip.
  - 714: Pin exact fetch counts from a scratch Python model of `decide` + the tick loop.
  - 717: The 2 s cadence without `run`
  - 723: A push step on the synthetic clock:
  - 725: Mount every route a push test PUTs to.
  - 727: Mount the tracked clip params in a test whose composition carries a SongPlayer (Spout) or NDI clip
  - 732: Mount the probed param in every failing→ok tick test
  - 737: A title test starts from a state:
  - 742: An engine window test sets the song's clock
  - 755: Give `None` a type (`[None::<String>]`) in an `assert_eq!` against a `Vec<Option<String>>`.
  - 757: **A failed title read:** `engine.pool.close().await` makes every read fail (`PoolClosed`, at once).
  - 761: **A clock with no window:** build "both instants ahead" with the hide point AFTER the show point (`now + hour`, `now + 2 * hour`).
- 765: The reach gate (#343)

<!-- rules-split 6011965a 41fc3264 dde70995 ec85e9b0 9ce6bc9e b7b1b47f fc99995b 8fb55927 90e97c49 7c1bc2b4 2f1404d0 32619fd1 a025990f fc1c77b4 87691983 5561b3b7 324813f8 935102c3 ac08f010 62a77283 2b392ca1 f58df8b2 736ffc7f 6160dc3d 3e5a94f7 ed26c632 52813197 6479108d d4a93149 abe5a8ed -->

## Newest sections, in full

## Engine side (`playback/recovery.rs`)

**The title is ONE `Resync` (#217 addendum 3), sent first.** A recovery and
a Play send it through `resync_wall_title`; the scene-on
(`push_title_for_playing`) calls `decide_wall_title` + `send_resync` itself,
to re-arm the timers in between. It names the title that SHOULD be up, and
the driver compares it with what it did (above). A scene-off with another
playlist still on program (#221 L4b, `scene_off.rs::wall_after_scene_off`)
calls `decide_wall_title` too: a due title is a `Resync`, none due is a
`HideTitle` (`title::push_hide`, which also clears cg OBS's text), so the
outgoing title fades instead of being cut by a `Resync(None)`; its lines
are the recovery's `on_program_lines`.

[… the earlier parts of this section are in the reference file]

- **One candidate at most** (#221 lane 2): a re-sync's title candidate
  is the wall owner's alone (`recovery.rs::title_candidate`, an `Option`),
  and with no owner ("OBS manuál" on program) there is none, so a Resync
  names no title. #221 lane 3 deleted the old highest-playlist-id
  tie-break: `due_title_video` takes that one candidate (main ROZHODNUTÉ
  6002459249 (4)). The "several due" residual of #217 — two SongPlayer
  playlists sharing the clip on one cg OBS scene — cannot happen any more.
- **The text** comes from `format_title_text` (one formatter, see above).
  The OBS text source follows the Resync: the title, or cleared, as the hide
  timer clears it. A failed read of the due title sends nothing: a transient
  error must not hide a title mid-song.
- **`cached_position_ms`** is the subtitle and pause position only. The
  `Started` handler no longer zeroes it: a Pause before the first Position
  report recorded 0 and resumed the song from its start (review round 1).
  `begin_play` sets it to the Play's start (0, or the resume's position),
  and a `Position` before the new song's `Started` (no title clock yet) does
  not move it: that is the old song's last report, sent before its
  pipeline read the Play (`Position` names no video; review round 4).
  Pipeline events name no Play. Since the #229 follow-up (design record
  6029071745, `open-failures.md` "Which Play an answer belongs to") the
  engine counts the Plays not answered yet. A `Started(A)` handled after
  Play B was sent is ignored whole: it fixes no clock for B, so A's queued
  reports move nothing until `Started(B)`. `Ended` is no answer, but an
  `Ended(A)` handled while B is unanswered is dropped whole (#385,
  `stale_end`, `open-failures.md`): it no longer replaces, restarts
  or stops B.
- Pinned in `tests_scene_change.rs` (`Window::{Due, BeforeShow, AfterHide,
  OtherSong, NotStarted}`, the Play re-sync on and off program, the failed
  reads, the window-less resume), `title_tests.rs` (the clock's instants and
  both sides of each boundary, `shows`, the senders with a full cg OBS
  queue) and `a_recovery_follows_the_title_clock_not_a_lagging_position`.

## Testing the driver

- **One clock.** `on_tick_at(now)` → `run_full_refresh(reason, now)` →
  `refresh_mapping(now)` stamps `last_full_attempt_at`, `last_full_refresh_ok_at`
  and `not_ready_since` with the SAME synthetic `now`. Drive every policy test
  with `base + Duration` (never `Instant::now() - x`: that underflows on a
  freshly booted Windows runner). A real `Instant::now()` stamp mixed with
  synthetic ticks shifts every window by the test's runtime.
- **A composition sequence** is two mocks on the same path. Mount the first
  with `.up_to_n_times(1)` first. wiremock 0.6 sorts mocks by priority, and
  the sort is stable, so at equal (default) priority mount order decides. The
  first mock wins while it has a use left.
- **A "steady state" fixture must carry a SongPlayer clip.** `{"layers":[]}`
  is NOT READY and is fetched again on the next tick
  (`driver_poll_tests.rs::loaded_composition`).
- Pin exact fetch counts from a scratch Python model of `decide` + the tick
  loop. The storm test's 15 kills the `<` → `<=` window mutant; a `≤ 15` bound
  would not.
- **The 2 s cadence without `run`** (`run` is `mutants::skip`, real time):
  simulate its loop, `now += driver.tick_period(now, secs(10))` with the
  jitter fixed, and pin the fetch instants
  (`a_not_ready_episode_refetches_every_2_s_then_falls_back_after_120_s`).
  Bound the loop (`for _ in 0..200`): a mutant whose period is zero would
  otherwise hang the test instead of failing it.
- **A push step on the synthetic clock:** call `run_push(&cmd, base + secs(n))`;
  `handle_command` stamps `Instant::now()`.
- **Mount every route a push test PUTs to.** wiremock answers an unmatched
  request with 404, which the driver now reads as a stale id and refreshes.
- **Mount the tracked clip params in a test whose composition carries a
  SongPlayer (Spout) or NDI clip** (#275, `driver_sp_clips_tests.rs::params_answer`):
  a tick 30 s after the last read polls them, and an unmounted one answers
  404 — a stale map and a refresh. The older fixtures carry text clips
  only, so nothing is polled there.
- **Mount the probed param in every failing→ok tick test** that keeps a
  ready map (`GET /api/v1/parameter/by-id/{id}` → 200). An unmounted route
  answers 404, which the probe reads as a relaunch: an extra refresh, and
  a not-ready episode the test did not mean
  (`a_single_failed_composition_then_an_ok_probe_fires_no_recovery_event`).
- **A title test starts from a state:** `WallTitle::at(state, clips)`
  (`#[cfg(test)]`), then reads the wall's request sequence
  (`driver_title_tests.rs::put_sequence`: `opacity 100 = 0.0`,
  `text 900 = ""`). The "no flash" test feeds `take_queued` from a real mpsc,
  like `run`.
- **An engine window test sets the song's clock** (`tests_scene_change.rs`,
  `play` + `clock_for`). Its instants are the test's `Instant::now()` or an
  hour ahead, and past the hide point is `hide_at = now` (with `show_at =
  now` too, that clock has no window: `Window::AfterHide`). Never subtract from
  `now`: a freshly booted Windows runner's monotonic clock underflows. A
  window test of the real-clock engine is then deterministic, even under a
  ptrace stall. Pin the boundaries on `TitleClock` itself
  (`title_tests.rs`: `base + 1499 ms` / `base + 1500 ms`), and a timer-arming
  boundary with an explicit `now` on a clock WITH a window (`show_at = now`,
  `hide_at = now + hour`: `arm_title_timers(7, now)` arms the hide only,
  `arm_title_timers(7, now + hour)` nothing). A boundary clock with
  `show_at == hide_at` has no window, so `arm_title_timers` returns before
  either comparison and their `>` → `>=` mutants survive (review round 5).
- Give `None` a type (`[None::<String>]`) in an `assert_eq!` against a
  `Vec<Option<String>>`.
- **A failed title read:** `engine.pool.close().await` makes every read
  fail (`PoolClosed`, at once). A per-video failure cannot be built
  (`get_video_title_info` panics on a bad column type rather than erring), so
  pin the due and the not-due case with one candidate each.
- **A clock with no window:** build "both instants ahead" with the hide
  point AFTER the show point (`now + hour`, `now + 2 * hour`). Equal
  instants are a window-less clock, which arms nothing.

## The reach gate (#343)

- **resolume-pp runs TWO Arenas.** `Arena.exe` (user `newlevel`,
  composition "Songs PP", webserver 8100) and `Arena-Bridge.exe` (user
  `bridge`, started by AutoHotkey, composition "Bridge PP": SP-program-MAX +
  ProPresenter + NDI to DeckLink SDI, the LED wall, webserver 8090).
  SongPlayer's host `127.0.0.1:8090` is **Arena-Bridge**. That is where its
  `#sp-subs*` / `#sp-title` clips are.
- **Arena's webserver can stop while Arena keeps rendering.** On 19.11.2026
  at 18:44 CET, Arena-Bridge stopped accepting connections on 8090: the
  listener stayed, every connect was refused, and 150–170 sockets sat in
  CLOSE_WAIT. It keeps no log. Only a new start clears it. The dashboard
  read `Resolume: neodpovedá`, but no gate read SongPlayer's own reach.
- **The gate:** `e2e/post-deploy-resolume-reach.spec.ts` in SNV's suite and
  PP's subset. It runs the pure verdict `e2e/resolume-reach-gate.ts`, polling
  `GET /api/v1/resolume/health` for ≤ 60 s until every host has
  `last_refresh_ok` with its breaker closed, measured in elapsed time (the
  reads' own 10 s timeouts count). An enabled host is the operator's setup,
  so the gate fails on it whether or not an Arena runs.
  `/api/v1/wall` `read.arena_running` is only logged: it sees `Arena.exe`
  alone and would hide PP's Arena-Bridge (review 🔴).
- **`last_refresh_ok` is also written by a failed `/composition` read**
  (`driver.rs`), not only by the liveness probe. A host whose map cannot be
  read is "not reached" too: with no map SongPlayer pushes nothing.
- **A reach failure on PP with 8090 still LISTENING = a hung Arena-Bridge**
  (9.12.2026, deploy-pp 48379602416): `Get-NetTCPConnection -LocalPort 8090`
  showed one Listen + 184 `CloseWait`, the process burned ~3.6 cores and every
  connect was refused. Restart it by hand (owner 23.11.2026, never automated):
  `Stop-Process -Id <Arena-Bridge pid>` — the NL_STARTUP AHK loop relaunches it
  within seconds as user `bridge`; then `/api/v1/product` on 8090 answers 200
  and one re-run of the PP E2E job is the check. Port 8100 is Arena "Songs PP",
  never touched. NL_STARTUP itself autostarts (a `newlevel` Startup shortcut +
  AutoAdminLogon; the `bridge` 4624 logon ~30 s after `newlevel`'s proves it ran).
