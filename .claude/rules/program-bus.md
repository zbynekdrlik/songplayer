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
  - "crates/sp-server/src/playback/program_canvas*.rs"
  - "crates/sp-server/src/playback/program_uyva*.rs"
  - "crates/sp-server/src/playback/band_pool*.rs"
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
  - 106: #210: `ProgramOutput::serve` hands each boundary's audio block to VBAN FIRST, then does the video side (#223: a source picture's canvas…
  - 124: #251 step 4: right before `submit_video`, `serve` waits while the boundary lies in the quiet window after the PRIMARY display's vblank…
  - 151: #223 S2: between `feed_outputs` and `submit_video`, `serve` offers the boundary to `SP-program-MAX` (`offer_max` → `program_max::MaxOut`…
  - 164: `start_program` runs in `lib.rs::start` AFTER the startup pipelines (`startup_pipelines.rs`).
  - 180: A dead program sender (no NDI SDK, sender creation failed) shows as `health.submitted` not rising and a stale `last_stamp_100ns` on `GET…
  - 183: The selected source persists as setting `program_source` (written BEFORE the cut; a failed write cuts nothing) and is restored with…
- 187: `SP-program` is ALWAYS 1920×1080 (#223)
  - 197: **The canvas** (`playback/program_canvas.rs`, `Canvas`): the program's ONE picture layout, w×h NV12, stride w, w·h·3/2 bytes.
  - 203: **Every picture** `ProgramOutput::submit_video` sends is a canvas picture (#279 P1b: from the GPU readback NDI sends the compositor's FHD…
  - 216: **Pass-through.** A picture with the canvas's size and stride and AT LEAST its bytes (a decoder buffer may carry slack; the buffer's OWN…
  - 222: **The fit.** Any other picture is fitted into the canvas: placed by `nv12_fit::aspect_fit` (aspect kept, centred on even offsets, bars Y 16…
  - 235: #392 gap 3: an item's mode
  - 247: **Plans.** One `FitPlan` per source layout and mode; the canvas keeps the `FIT_PLANS_KEPT` = 2 used last (both sides of a fade fit every…
  - 254: **Cost, on the box.** The fit is video-side work: `serve` = `split` → `feed_outputs` → `submit_video`, so VBAN gets the boundary's block…
  - 303: **Out of this slice** (later #223 slices, comment 5872871751; revision 3, 5979609879): `SP-program-MAX` is a fixed 3840×2160 picture…
  - 308: Tests: `program_output_tests_fhd.rs` (the production canvas: 2560×1440, 1280×720 and 2560×1080 sources → 1920×1080 stride 1920, the…
- 323: A boundary's picture: CPU or a ring frame (#279 P2)
- 344: NDI from the GPU readback: the one-slot delay line (#279 P1b)
  - 352: The effective source, per boundary.
  - 372: **From the canvas**: `submit_video`, stamped b, exactly as before (#388: UYVA).
  - 374: **From the GPU**: the pair HELD at b − 1 goes out with `feed.take(b − 1)` (its limited audio moved in, the standby silence for a standby…
  - 382: **A switch**: to the GPU, b is held and nothing goes to NDI (one missing frame).
  - 392: `health.timing.submit_us` is the NDI submit alone from the GPU (both submits at a switch to the canvas); the trace's `wire_100ns` names the…
  - 397: `GET /api/v1/program` → `ndi {setting, source, delay_slots, fourcc, repeats, readback_late, feed_coalesced, switches, readback_us_p99…
  - 406: Transparent bars on NDI (#388)
    - 417: **The alpha is coverage**, the compositor's rule: the composition's black weight (the standby, Blank, a fade's missing side: opaque) plus…
    - 436: **The colour is straight.** The fused kernel still paints the NV12 premultiplied composite (its pins untouched); where 0 < α < 1 — a pixel…
    - 448: **The conversion** `uyva::nv12_to_uyva_into(canvas, nv12, cover, pool, out)`: each UYVY row takes its luma row and the NV12 chroma row `y /…
    - 459: **Where** (`program_output_canvas.rs`, an impl split of `ProgramOutput`, #388 moved the video side out of program_output.rs, at the cap)…
    - 467: **Cost**: one banded byte shuffle per boundary (`width · height · 3` written) after the fit / fade, inside `health.timing.submit_us`; a…
    - 470: #407: the alpha's cost, measured with an in-memory switch.
    - 483: **Consumers**: the A/V gate's own recorder (#415; it takes the luma of UYVY and UYVA alike), a cg OBS where there is one, the Presenter and PP…
    - 487: **Tests**: `program_uyva_tests.rs` (exact pins worked by hand: the layout, `alpha8`, `straight`, the cover, an opaque picture, a pillarbox…
- 498: API + UI
  - 500: `GET /api/v1/program` → `{ndi_name, source, previous, cut_boundary_100ns, health{forwarded, filled, late_dropped, resyncs, coalesced, cuts…
  - 517: #228: both answers also carry `burn_on`, `burned_boundaries` and `on_air_item` (the item the sender last put on the wire); `POST…
  - 521: `cut_refused` (both answers): every playlist a cut refuses now, in id order, `reason` `playlist_inactive` / `no_scene`…
  - 525: The ONE cut path is `program_bus::persist_and_cut` (persist first, then cut).
  - 532: #221 B4 step 6 deleted `ProgramBus::legacy_cg()` (`playback/legacy_cg.rs`, SongPlayer's record of what it told cg OBS, the `legacy_cg…
  - 535: The stamps `ProgramBus::status()` and the cut answer show (`cut_boundary_100ns`, `health.last_stamp_100ns`…
  - 541: `/api/v1/ndi/health` stays an array of per-pipeline snapshots (consumed by sp-ui + e2e); #221 lane 3 removed its sender fields…
  - 545: sp-ui `ProgramControl` (#379: the program bar of EVERY page, its state, cut and button in `components/program.rs`, `sp-ui-frontend.md`…
- 576: What is on air (#221 L1, design record 5873773896 §1b, §1d)
  - 578: `ProgramBus` publishes an `OnAir {seq, source, scene}` on a `tokio::sync::watch` (`playback/program_on_air.rs`; `on_air()` = a receiver…
  - 586: Always `send_modify`, never `send`: `send` DROPS the value while no receiver exists, and `restore_selected_source` runs in `start_program`…
  - 590: Every publisher names the scene: `persist_and_cut(pool, bus, pid, scene)` / `ProgramBus::cut(pid, now, scene)` / `select_initial(pid…
  - 599: `program_on_air::program_scene_name(&OnAir)` is the ONE name resolver: the scene, else the label of Blank or the screen share, else…
  - 602: The scene catalog (`playback/scene_catalog.rs`): a scene is a PLAYLIST scene when exactly one ACTIVE playlist's `ndi_output_name` equals…
  - 607: `ProgramBus::switch_order` (a `tokio::sync::Mutex`) orders the cuts of the #221 switch path (`control-api.md`).
  - 611: Blank, SongPlayer's own black (#245)
- 630: The playback authority (#221 L4b, design record 5873773896 §1e)
  - 638: **On air** = `program_on_air::on_air_set(&on_air)`: SP-program's source when it is a playlist, ALONE (Blank and the screen share are none), so the set…
  - 647: **The task** `program_authority::run_program_authority` (spawned in `start_program`, after the restore) watches `ProgramBus::on_air()`.
  - 659: The engine drops a stale event
  - 675: **The wall after an OFF** (`scene_off::wall_after_scene_off`, review rounds 3-4): with a playlist still on program (in the diffed set) its…
  - 681: **One wall owner** (release 0.69.0 review 🟡 2, design record 5908252887 item 2).
  - 760: **A runtime pipeline** (`EnsurePipeline`) of a playlist already on air whose scene is not flagged runs `handle_scene_change(pid, true)`…
  - 766: A manual ▶ claims nothing
  - 778: The WS state follows a scene flip
  - 796: **`/api/v1/status`**: `active_scene` = the one resolver, `active_playlist_ids` = the on-air set (at most one playlist…
  - 805: No startup re-mirror any more.
  - 810: Tests: `program_on_air_tests.rs` (the set + changes tables, SP-program's playlist alone owns the wall), `program_authority_tests.rs` (the…
- 819: The per-boundary trace (#147, design record 6051091817)
  - 826: **The ring** (`playback/program_trace.rs`, pure, Linux-tested): `ProgramTrace` on `ProgramBus::trace()`, a preallocated ring of the last…
  - 833: **One writer.** `ProgramTrace::writer()` hands out the only `TraceWriter` (a flag; dropping it frees it).
  - 839: **A record:** the boundary (timeline), its wire stamp (under the K_F read at the write, just after the submit: only a date step registered…
  - 846: The source is decided when the bus COMMITS a boundary
  - 856: **The song mark.** The engine's `Started` arm calls `trace_song_start` before any await (`handle_pipeline_event.rs`): a playlist in the…
  - 868: **The API** `GET /api/v1/program/trace?from_utc_ms=&to_utc_ms=` (`api/program.rs` → `TraceAnswer::build`): the records whose `utc_ms` is in…
  - 878: **The clump detector** (`ClumpFlags`): `late` = the job taken more than one slot (33 333 µs) after its boundary; `close` = the submit…
  - 883: **The minute line** (`playback/program_trace_log.rs`, a task started by `start_program`): every 60 s it sums the records written since the…
  - 889: **Reading it on the box** (main session ops): pull the 2 min around a bursty strih 5 s audit line and find the song start (`song`).
- 898: SP-program's receiver (#221 B4 step 6, `ndi_health_expect.rs`)
- 930: Tests
- 957: The standby black is marked, so MAX draws it as Black (#279 P3a)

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
  submit_start_us` large is the video side (a fit, a fade, the NDI call).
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
  SP-program"` while a source (a playlist or -1) is on program and the
  polled count is `< 1`, else `null` — also before the first poll (review
  round 1: it used to name the initial 0 for about a second after a start);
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
black 2×2. Since #223 the sender puts every picture on the wire in its 2×2
canvas, so the wire size no longer names a boundary's owner: the rig's
`Program` records the size of the job each boundary handed the sender
(`shown_dims`: a source's own size, the standby's 2×2, a mix's incoming side
else its outgoing side), and `shown_dims` also asserts that every wire
picture IS the 2×2 canvas. Keep that pattern for any new case. Its rig
helpers (`b`, `job`, `frame`, `program`, `drain`, `shown_dims`, …) are
`pub(super)` and reused by the #215 siblings `program_bus_tests_transition.rs`
and `program_bus_tests_cue.rs`. A source whose own allocation must reach the
wire (`a_cut_to_an_idle_source_carries_its_standby_pair`) uses a canvas-sized
picture, as the paced idle black is FHD in production.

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
