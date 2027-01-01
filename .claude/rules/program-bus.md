---
paths:
  - "crates/sp-server/src/playback/program_bus*.rs"
  - "crates/sp-server/src/playback/program_on_air*.rs"
  - "crates/sp-server/src/playback/program_authority*.rs"
  - "crates/sp-server/src/playback/runtime_pipeline.rs"
  - "crates/sp-server/src/playback/engine_play.rs"
  - "crates/sp-server/src/api/routes_status.rs"
  - "sp-ui/src/components/player.rs"
  - "e2e/player-off-program.spec.ts"
  - "crates/sp-server/src/playback/scene_catalog*.rs"
  - "crates/sp-server/src/playback/ndi_health_expect*.rs"
  - "crates/sp-server/src/playback/program_output*.rs"
  - "crates/sp-server/src/playback/program_audio*.rs"
  - "crates/sp-server/src/playback/program_trace*.rs"
  - "crates/sp-server/src/playback/program_video_quiet*.rs"
  - "crates/sp-server/src/playback/handle_pipeline_event*.rs"
  - "crates/sp-server/src/playback/paced_output*.rs"
  - "crates/sp-server/src/api/program*.rs"
  - "sp-ui/src/components/program.rs"
  - "sp-ui/src/components/program_control.rs"
  - "e2e/program-control.spec.ts"
  - "crates/sp-core/src/program_refusal.rs"
  - "crates/sp-server/src/playback/ndi_feed*.rs"
  - "crates/sp-server/src/playback/picture*.rs"
---

# Program bus + NDI `SP-program` (#209, B1 of EPIC #174)

SongPlayer is the master switcher: its own NDI output `SP-program` carries the
playlist cut to it. Design record: #209 comment 5844972899. #221 lane 3:
`SP-program` is SongPlayer's ONLY NDI sender — a playlist pipeline has no NDI
output of its own and feeds this bus alone (`pipeline-testability.md`).

The full text of this rule is in `.claude/rules-reference/program-bus.md`, which is not loaded automatically: before you change this area, grep that file for the topic, or take the line number from the index, and read that section there.

## Index of the full text (line number: section)

- 10: How a boundary reaches the program
- 44: Ownership, order, fill (all pure, `ProgramCore`)
  - 46: One clock domain: the stamps.
  - 74: Cut state = `(first_stamp, pid)` segments.
  - 80: #215: every cut ALSO opens a transition window (a crossfade of both sources over `n` boundaries, `ProgramJob::Mix`); a Cut is the…
  - 85: A stamp-ordered reorder buffer releases strictly one boundary after the other: the new source's first frame waits for the old source's last…
  - 87: A missing boundary is filled with the program's own standby pair: on the offer path only when its owner already touched/offered a LATER…
  - 94: An owned frame for an already-served boundary is `late_dropped`.
  - 97: Bounds: program queue 10 (a full 8-slot gap fill + the frame), reorder buffer 16 (over it the missing boundary is forced).
- 101: The sender + startup order
  - 103: `program_output.rs::run_program_loop` (Windows thread `program-output`, `mutants::skip`) wakes 1 ms after every grid boundary…
  - 106: #210: `ProgramOutput::serve` hands each boundary's audio block to VBAN FIRST, then the video side (the NDI submit), for every job kind…
  - 123: #251 step 4: right before `submit_ndi`, `serve` waits while the boundary lies in the quiet window after the PRIMARY display's vblank…
  - 149: #223 S2: between `feed_outputs` and `submit_ndi`, `serve` offers the boundary to `SP-program-MAX` (`offer_max` → `program_max::MaxOut`…
  - 161: `start_program` runs in `lib.rs::start` AFTER the startup pipelines (`startup_pipelines.rs`).
  - 177: A dead program sender (no NDI SDK, sender creation failed) shows as `health.submitted` not rising and a stale `last_stamp_100ns` on `GET…
  - 180: The selected source persists as setting `program_source` (written BEFORE the cut; a failed write cuts nothing) and is restored with…
- 184: `SP-program` is ALWAYS 1920×1080 (#223)
  - 194: Where the size comes from.
  - 201: #279 P5 deleted the CPU canvas that made this picture before (the fit in row bands, the NV12 blend, the UYVA conversion): there is no…
  - 203: Tests: `program_output_tests.rs::the_production_output_sends_1920x1080`; `ProgramOutput::new(sender, w, h)` takes a small size…
- 207: A boundary's picture: in RAM or a ring frame (#279 P2)
- 219: NDI from the GPU readback: the one-slot delay line (#279 P1b, P5)
  - 228: **Every boundary**: the pair HELD at b − 1 goes out with `MaxOut::ndi.take(b − 1)` (its limited audio moved in, the standby silence for a…
  - 235: **A missing picture** (the worker late, a coalesce, a failed compose) or one not whole UYVA repeats the last one sent (`ndi.repeats`)…
  - 238: **A stale readback** (`ndi_feed::readback_stale`): no picture kept for more than `NDI_FEED_STALE_SLOTS` = 30 boundaries (1 s; a late one…
  - 245: `health.timing.submit_us` is the NDI submit alone; the trace's `wire_100ns` names the stamp NDI got (b − 1's; b's own at the first…
  - 248: `GET /api/v1/program` → `ndi {delay_slots, fourcc, stale, repeats, readback_late, readback_late_events, feed_coalesced, readback_us_p99…
  - 256: Transparent bars on NDI (#388)
    - 267: **The alpha is coverage, the colour straight**: both are the compositor's and its UYVY pass's (`gpu-max.md`, "#388: the pass writes…
    - 273: **The black before any picture** is a cached opaque UYVA black (`ndi_feed::BlackUyva`, `NdiLine::black`).
    - 275: #407: the alpha's cost, measured with an in-memory switch.
    - 288: **Consumers**: the A/V gate's own recorder (#415; it takes the luma of UYVY and UYVA alike), a cg OBS where there is one, the Presenter and PP…
- 292: API + UI
  - 294: `GET /api/v1/program` → `{ndi_name, source, previous, cut_boundary_100ns, health{forwarded, filled, late_dropped, resyncs, coalesced, cuts…
  - 311: #228: both answers also carry `burn_on`, `burned_boundaries` and `on_air_item` (the item the sender last put on the wire); `POST…
  - 315: `cut_refused` (both answers): every playlist a cut refuses now, in id order, `reason` `playlist_inactive` / `no_scene`…
  - 319: The ONE cut path is `program_bus::persist_and_cut` (persist first, then cut).
  - 326: #221 B4 step 6 deleted `ProgramBus::legacy_cg()` (`playback/legacy_cg.rs`, SongPlayer's record of what it told cg OBS, the `legacy_cg…
  - 329: The stamps `ProgramBus::status()` and the cut answer show (`cut_boundary_100ns`, `health.last_stamp_100ns`…
  - 335: `/api/v1/ndi/health` stays an array of per-pipeline snapshots (consumed by sp-ui + e2e); #221 lane 3 removed its sender fields…
  - 339: sp-ui `ProgramControl` (#379: the program bar of EVERY page, its state, cut and button in `components/program.rs`, `sp-ui-frontend.md`…
- 370: What is on air (#221 L1, design record 5873773896 §1b, §1d)
  - 372: `ProgramBus` publishes an `OnAir {seq, source, scene}` on a `tokio::sync::watch` (`playback/program_on_air.rs`; `on_air()` = a receiver…
  - 380: Always `send_modify`, never `send`: `send` DROPS the value while no receiver exists, and `restore_selected_source` runs in `start_program`…
  - 384: Every publisher names the scene: `persist_and_cut(pool, bus, pid, scene)` / `ProgramBus::cut(pid, now, scene)` / `select_initial(pid…
  - 393: `program_on_air::program_scene_name(&OnAir)` is the ONE name resolver: the scene, else the label of Blank or the screen share, else…
  - 396: The scene catalog (`playback/scene_catalog.rs`): a scene is a PLAYLIST scene when exactly one ACTIVE playlist's `ndi_output_name` equals…
  - 401: `ProgramBus::switch_order` (a `tokio::sync::Mutex`) orders the cuts of the #221 switch path (`control-api.md`).
  - 405: Blank, SongPlayer's own black (#245)
- 424: The playback authority (#221 L4b, design record 5873773896 §1e)
  - 432: **On air** = `program_on_air::on_air_set(&on_air)`: SP-program's source when it is a playlist, ALONE (Blank and the screen share are none), so the set…
  - 441: **The task** `program_authority::run_program_authority` (spawned in `start_program`, after the restore) watches `ProgramBus::on_air()`.
  - 453: The engine drops a stale event
  - 469: **The wall after an OFF** (`scene_off::wall_after_scene_off`, review rounds 3-4): with a playlist still on program (in the diffed set) its…
  - 475: **One wall owner** (release 0.69.0 review 🟡 2, design record 5908252887 item 2).
  - 554: **A runtime pipeline** (`EnsurePipeline`) of a playlist already on air whose scene is not flagged runs `handle_scene_change(pid, true)`…
  - 560: A manual ▶ claims nothing
  - 572: The WS state follows a scene flip
  - 590: **`/api/v1/status`**: `active_scene` = the one resolver, `active_playlist_ids` = the on-air set (at most one playlist…
  - 599: No startup re-mirror any more.
  - 604: Tests: `program_on_air_tests.rs` (the set + changes tables, SP-program's playlist alone owns the wall), `program_authority_tests.rs` (the…
- 613: The per-boundary trace (#147, design record 6051091817)
  - 620: **The ring** (`playback/program_trace.rs`, pure, Linux-tested): `ProgramTrace` on `ProgramBus::trace()`, a preallocated ring of the last…
  - 627: **One writer.** `ProgramTrace::writer()` hands out the only `TraceWriter` (a flag; dropping it frees it).
  - 633: **A record:** the boundary (timeline), its wire stamp (under the K_F read at the write, just after the submit: only a date step registered…
  - 640: The source is decided when the bus COMMITS a boundary
  - 650: **The song mark.** The engine's `Started` arm calls `trace_song_start` before any await (`handle_pipeline_event.rs`): a playlist in the…
  - 662: **The API** `GET /api/v1/program/trace?from_utc_ms=&to_utc_ms=` (`api/program.rs` → `TraceAnswer::build`): the records whose `utc_ms` is in…
  - 672: **The clump detector** (`ClumpFlags`): `late` = the job taken more than one slot (33 333 µs) after its boundary; `close` = the submit…
  - 677: **The minute line** (`playback/program_trace_log.rs`, a task started by `start_program`): every 60 s it sums the records written since the…
  - 683: **Reading it on the box** (main session ops): pull the 2 min around a bursty strih 5 s audit line and find the song start (`song`).
- 692: SP-program's receiver (#221 B4 step 6, `ndi_health_expect.rs`)
- 726: Tests
- 751: The standby black is marked, so MAX draws it as Black (#279 P3a)
- 760: The picture and the sound chosen apart (#450, `program_bus_sound.rs`)

<!-- rules-split 91686260 f376c9ad a4ae8d56 9ce6bc9e 7b6b7d26 296d111d adcec19f 5a195c4f 16353c55 f3e3efbd d273a16b 6afbd804 1551f60f 85ffd734 435e73d2 dcc46cd6 8b1a2bca 33e04aa8 20ad0637 8b72cd49 172a5b30 7bffb9ef -->

## Newest sections, in full

## The per-boundary trace (#147, design record 6051091817)

[… the earlier parts of this section are in the reference file]

- **The source is decided when the bus COMMITS a boundary**
  (`ProgramCore::commit(job, source)`; the queue holds `(ProgramJob,
  Option<i64>)`, `take_queued`, `Take::Job(job, source)`): the owner of a
  forwarded boundary, a held window boundary's `from`, a mix's `to`; a
  fill names the side on air (`fill_source`: a window whose cue waits or
  was frozen names its `from`, as its held boundaries do; any other fill
  its owner, none before a source is selected). Never `owner_of` at take
  time: the outgoing source's segment is pruned as soon as its own last
  boundary is committed (the next boundary is the new owner's), so its
  last boundaries would read as nobody's (`program_trace_tests_bus.rs`).
- **The song mark.** The engine's `Started` arm calls `trace_song_start`
  before any await (`handle_pipeline_event.rs`): a playlist in the
  authority's on-air set, not paused, with a `current_video_id` →
  `ProgramTrace::mark_song(pid, video_id)` (the DB `videos.id`). The writer
  puts it on that source's next LIVE record (a live forward, or a fade whose
  incoming pair is live), once. `pipeline_paced.rs` sends `Started` before
  the song's first live emit, so that is normally its first boundary on
  program. A resume (a Play from a position) answers with a `Started`
  too, so it is marked the same way: `song` (and `clumps.songs`) is every
  decoder open on program, not only a new song. A mark not taken within
  300 boundaries (10 s) is dropped. The engine `lock`s the mark; the
  writer only `try_lock`s it (a held mark goes on the next boundary).
- **The API** `GET /api/v1/program/trace?from_utc_ms=&to_utc_ms=`
  (`api/program.rs` → `TraceAnswer::build`): the records whose `utc_ms` is
  in `[from, to)`, oldest first, as compact rows: `{from_utc_ms, to_utc_ms,
  clamped, max_span_ms, capacity, held, oldest_utc_ms, newest_utc_ms,
  clumps{boundaries, late, close, songs}, columns[12], rows[[…]]}`. `to`
  defaults to now, `from` to 2 min before `to`. A window over 2 min ends at
  `from` + 2 min with `clamped: true` (page on with `from` = the last
  `to`). The bounds are taken as text and parsed there: a non-integer or a
  `from` after `to` is a 400 with a fixed text, never the value sent. The
  mock (`e2e/mock-api.mjs`) serves the same shape with no rows.
- **The clump detector** (`ClumpFlags`): `late` = the job taken more than
  one slot (33 333 µs) after its boundary; `close` = the submit returned
  under 10 ms after the record before's (timeline instants, not the
  offsets). A window's first row is compared with the record before it in
  the ring.
- **The minute line** (`playback/program_trace_log.rs`, a task started by
  `start_program`): every 60 s it sums the records written since the last
  summary (`MinuteLog`, which carries the last record across the edge) and
  writes ONE INFO `program trace: a minute held clumped boundaries …`
  (`boundaries`, `late`, `close`, `songs`, `from_utc`, `to_utc`) only when
  one of them was late or close. Never a line on the boundary path.
- **Reading it on the box** (main session ops): pull the 2 min around a
  bursty strih 5 s audit line and find the song start (`song`). A run of
  `late` rows followed by `close` ones is a clump the sender made:
  `taken_us` large with `submitted_us − submit_start_us` small is upstream
  of the sender (a late source or release); `submitted_us −
  submit_start_us` large is the NDI submit.
  `wire_100ns` is the stamp strih's FIFO sees. Rows with no clump in a
  bursty strih window put the cause after the sender.

## SP-program's receiver (#221 B4 step 6, `ndi_health_expect.rs`)

Every consumer takes `SP-program` (NDI: the Presenter, strih, the stream)
or `SP-program-MAX` (Spout: the LED wall); a playlist has no NDI output of
its own (#221 lane 3, `obs-ndi-health.md`). So the receiver the box must
have is SP-program's:

- `health.connections` = the `SP-program` sender's receiver count, polled
  about once a second by the program thread (`ProgramBus::set_connections`);
  0 until the first poll, which `health.receivers_polled` (serde-skipped)
  tells apart; with no sender at all (no NDI SDK, the sender or its thread
  could not be created) `spawn_program_thread` sets a polled 0 at once
  (review round 2), so the reason below is named instead of never;
- `GET /api/v1/program` → top-level `degraded_reason` =
  `program_degraded_reason(source, polled count)`: `"no NDI receiver on
  SP-program"` while a source is on program and the
  polled count is `< 1`, else `null` — also before the first poll (review
  round 1: it used to name the initial 0 for about a second after a start).
  #279 P5: with a receiver, a stale readback names itself there
  (`ndi_feed::READBACK_STALE_REASON`, `ndi.stale` above);
- `ProgramCore::set_connections` logs `log_program_receivers`: a WARN when
  SP-program turns dark (a source on program with no receiver: the first
  poll, the last receiver gone, or a source come on program with none —
  `receivers_dark` keeps the state between polls), an INFO when the first
  poll finds a receiver or the first one comes back — decided by the pure
  `ndi_health_expect::receiver_log` (tested; the logger is `mutants::skip`);
  a start with a source on program logs the WARN, then the INFO when the
  receivers re-attach (the first poll runs on the first served pair);
- the post-deploy E2E gates it (`e2e/ndi-health-gate.ts::programReceiverVerdict`,
  `post-deploy.spec.ts` "SP-program has a live NDI receiver",
  `post-deploy-dabing.spec.ts`); the mock serves `degraded_reason` from
  `/__mock/program-connections` (reset by `/__mock/program-reset`).


## Tests

`program_bus_tests.rs` drives `ProgramCore` + a real `ProgramOutput` over
`MockNdiBackend`: source A frames are 4×2 NV12, B 8×2, the program's standby
black 2×2. Every picture on the wire is the sender's own 2×2 (the readback,
or the black), so the wire size never names a boundary's owner: the rig's
`Program` records the size of the job each boundary handed the sender
(`shown_dims`: a source's own size, the standby's 2×2, a mix's incoming side
else its outgoing side), and `shown_dims` also asserts that every wire
picture IS 2×2. Keep that pattern for any new case. Its rig
helpers (`b`, `job`, `frame`, `program`, `drain`, `shown_dims`, …) are
`pub(super)` and reused by the #215 siblings `program_bus_tests_transition.rs`
and `program_bus_tests_cue.rs`.

- **A held or slow `SP-program` NDI submit (#210):** `program_output_tests_order.rs`
  `HookedNdi` wraps `MockNdiBackend` and runs a hook inside every `send_audio`
  (the pair's first NDI call): a gate that holds the submit, or
  `SettableClock::advance` for a submit that costs N on a wall the test holds.
  Reuse it rather than adding a hold to sp-ndi's mock (a new `test_util`
  accessor needs its own sp-ndi test, `rust-workspace.md`).
- **Mock call-log gotcha (CI fail 26.9.):** a test that asserts the mock sender's LAST
  call (e.g. `send_video_flush`) must keep the owning output alive past the assertion —
  a thread closure that drops it appends `send_destroy` after the flush. Return the output
  from the thread (`let _out = thread.join().unwrap();`).

## The standby black is marked, so MAX draws it as Black (#279 P3a)

A pipeline's ONE standby black (`frame_buf::BlackNv12`: the idle fill,
the pre-roll, the consumer's fills) is built with
`SharedFrame::standby_black` (`is_standby_black()`); the program offers it
to MAX like any picture, and MAX composes it as Black (`gpu-max.md`, "The
producer device, the GPU sides on the API, the standby black"). A decoded
picture that happens to be black is not marked.
