---
paths:
  - "crates/sp-server/src/playback/program_transition*.rs"
  - "crates/sp-server/src/playback/scene_off*.rs"
  - "crates/sp-server/src/playback/tests_hold.rs"
  - "crates/sp-server/src/playback/tests_scene_off_wall.rs"
  - "crates/sp-server/src/playback/tests_wall_owner.rs"
  - "crates/sp-server/src/playback/handle_pipeline_event.rs"
  - "crates/sp-server/src/playback/clear_lyrics.rs"
  - "crates/sp-server/src/playback/engine_play.rs"
  - "crates/sp-server/src/playback/program_bus*.rs"
  - "crates/sp-server/src/playback/program_output*.rs"
  - "crates/sp-server/src/playback/program_canvas*.rs"
  - "crates/sp-server/src/playback/pacer_tests_live.rs"
  - "crates/sp-server/src/playback/nv12_fit.rs"
  - "crates/sp-server/src/playback/nv12_mix*.rs"
  - "crates/sp-server/src/playback/band_pool*.rs"
  - "crates/sp-server/src/api/program*.rs"
  - "sp-ui/src/components/program_control.rs"
  - "sp-ui/src/components/settings_form.rs"
  - "e2e/program-control.spec.ts"
  - "e2e/settings-program-transition.spec.ts"
  - "e2e/transition-gate*.ts"
  - "e2e/post-deploy-transition.spec.ts"
---

# Scene transitions on `SP-program` (#215, B5 of EPIC #174)

The owner's rule: "žiadne trhané zvuky a obrazy sú neprípustné v produkcii".
A program cut is no longer a hard switch on one boundary. It is a crossfade of
audio AND picture with the Nastavenia transition (#221 L5: never cg OBS's
any more), and the outgoing playlist keeps playing until the fade is over.
Design record: #215 comment
5853036223 (Approach 1); the implementation notes are in comment 5853106216.
The addendum (design record 5855841198, after box run 1 in 5855833871): the
picture dissolves across different sizes, and a fade waits for the incoming
song's first real pair.

The full text of this rule is in `.claude/rules-reference/program-transition.md`, which is not loaded automatically: before you change this area, grep that file for the topic, or take the line number from the index, and read that section there.

## Index of the full text (line number: section)

- 15: A cut is a transition WINDOW (`program_bus.rs`)
  - 17: `ProgramCore::cut` still records the `(first_stamp, pid)` segment of #209: `to` owns every boundary from the cut boundary on.
  - 25: The window half of the core is the child module `program_bus_window.rs` (`window_at`, `on_air`, `window_step`, `open_cue`, `commit_held`…
  - 28: On each window boundary the outgoing source's pair goes to `from_pending`, the incoming one to `pending`.
  - 38: A Cut is a zero-length window
  - 41: A second cut: a window that has not started at the new boundary is replaced (a cut back to the source that still owns it cancels it); a…
  - 57: `prune` drops a window once its last boundary is served (`transitions_done`, a Cut included; a frozen window too, a same-slot replaced one…
  - 63: Grid math is exact: `sp_core::genlock::{grid_index_100ns, grid_boundary_100ns}` (tested in sp-core `genlock_tests_grid_index.rs`).
- 67: The cue gate (#215 addendum B2, `program_bus_window.rs`)
  - 75: `SubmitJob::live` marks a pair of the source's OWN content: the pacer's `PacedSink::emit` (a decoded frame with its song audio, a stall…
  - 83: A Fade window starts `Cue::Waiting { deadline }` (`Window::cued`), with `deadline` = the cut + `CUE_WAIT_MAX_SLOTS` (15 = the design's…
  - 88: While it waits, a boundary is decided once the INCOMING pair is here or missed (its first live pair may be the one): - `to`'s pair is live…
  - 99: `open_cue` drops `from`'s pairs past the window's new end (they belonged to the wait's worst case and would count toward the reorder bound…
  - 101: `transition.cue_wait_boundaries` = the LAST opened window's wait (0 = live on the cut boundary, 15 = timed out; more only if a > 8-slot…
  - 113: A WAITING cue opens only on its own window's live pair: once a later cut froze it, a live pair of its incoming source inside it is held…
  - 133: Logs: INFO `the incoming source is live — the fade starts` (from, to, waited) / WARN `… sent no live pair in time …` per opened cue, INFO…
  - 144: `hold_for` reports a waiting window's LATEST end, so `scene_off.rs` keeps the outgoing playlist playing through the wait with no new timer…
  - 148: B1: the silence before a new song is its PRE-ROLL, not a defect
- 162: The mix (`program_transition.rs` pure, `program_output.rs` on the sender thread)
  - 164: Audio: equal power, `a = a_from·cos θ + a_to·sin θ`, θ = π/2 · (j + ½)/N over the WHOLE window (N = n · 1600 samples, j runs across…
  - 173: Picture: Q8 weight `w = round(256 · (k + ½)/n)`, blended `(f·(256 − w) + t·w + 128) >> 8` on Y and UV alike into a `frame_pool` buffer…
  - 208: Both fits + the blend are ONE fused pass in K row bands on persistent workers (#215 addendum 3, design record 5858472395; #223 follow-up…
  - 302: `mix_audio_block` collects its samples instead of pre-sizing the `Vec`: a capacity formula is an equivalent mutant.
- 305: The outgoing playlist keeps playing (`scene_off.rs`)
  - 311: `Hold::Until(t)`: `pid` is the `from` of a window (or a Cut) not served yet.
  - 313: `None`: pause now, exactly as before.
  - 315: #221 L4b deleted `Hold::OnProgram` + `CUT_SETTLE` (a 500 ms wait for the program's own source, whose cut away could follow cg OBS's scene…
  - 323: The re-check is `PipelineEvent::SceneOffDue` on the engine's own channel (a spawned sleep).
  - 328: The wall after an OFF (`wall_after_scene_off`, #221 L4b review rounds 3-4)
    - 340: "Another playlist on program" = `scene_active` AND in the authority's diffed set (`on_air_contains`).
    - 344: None on program: `HideTitle` (a fade, through `title::push_hide`, which also clears cg OBS's `#sp-title` text: round 6, the OFF cancelled…
    - 347: One on program: the title from `decide_wall_title` — a due title is a `Resync`; none due (the incoming playlist just started its song, the…
    - 357: The title candidates and the re-sent lines are the wall owner's only (release 0.69.0 review 🟡 2, `program-bus.md` "One wall owner"); with…
    - 361: An OFF that leaves NO owner (a cut to "OBS manuál") also clears the stage display (`presenter::push_empty`, in `scene_off`, the OFF half…
    - 371: The stage display (#221 review round 3): with another playlist on program, the OFF ends with `resync_presenter(owner)` — the wall owner's…
    - 380: The other half, an ON: the wall owner's ON re-syncs the title, the line and the stage display to it (`scene_off::wall_after_owner_on`…
    - 384: Pinned in `tests_scene_off_wall.rs` (`going_off_program_*`, a child module of `tests_scene_change.rs` that reuses its rig) and, for the…
  - 391: A held playlist has no side effects (release 0.68.0 blockers)
    - 399: **The hold is a marker.** `PlaylistPipeline::scene_off_due` keeps the pending `SceneOffDue`'s id and the abort handle of its sleeping task…
    - 411: A re-check names its hold.
    - 423: Its end, a failure or a skip never start a song off program.
    - 443: `clear_lyrics_display` follows the dispatch gates.
    - 451: A `Started` a pause overtook shows nothing.
    - 459: The bus needs nothing new.
    - 464: Both title timers fire only on program
    - 476: The stage display at a scene change.
    - 482: The lyrics survive the hold.
    - 499: Pinned in `tests_hold.rs`. The hold there is real: the bus cuts a minute ahead on the live clock. "No Play was sent" is read from the title…
- 507: The transition settings (`program_transition_settings.rs`, #221 L5)
- 546: API + UI
- 565: Tests
  - 567: `program_transition_tests.rs` (pure, exact pins; the fit's from a scratch Python model of `FitPlan`), `program_bus_tests_transition.rs`…
  - 598: Pins were derived with scratch Python models of `ProgramCore` and the weight / blend math (rust-workspace.md).
  - 601: A blend pin at weight 128 cannot tell the sides apart (`f·128 + t·128` is symmetric): a call site that swapped `from` / `to` passes it.
  - 605: The settings task's effect is proven by the spec it puts on the bus (`spec_becomes`, bounded at 20 s), never by a sleep; its start is…
  - 609: The engine tests never assert a "not yet" against the wall clock: the bus runs on fixed stamps, the steps are driven at chosen instants…
- 613: Box acceptance (the supervisor's job, after the event)
- 642: What the operator sees at a cut, and the gate that listens to it (#347)
  - 649: A Companion button that presses `Blank` before its scene
  - 660: A Companion scene press freezes Arena's output 0.8–1.1 s from the press
  - 668: Never read a Spout sender from a diagnostic script on the box: on 20.11.2026 a SpoutGL reader's exit damaged Spout's sender list…
  - 673: **The gate** `e2e/post-deploy-transition.spec.ts` (SNV), verdict `e2e/transition-gate.ts` (unit spec `transition-gate.spec.ts`):

<!-- rules-split 19676520 f74ec367 3f274d44 9ce6bc9e 2e357962 86ad16ef 8e5fbb90 268b64c7 47c30810 2d2f2173 630ef553 8b1a2bca 424609d2 ecc0fd1e 8341a6dc d35bf586 9332a355 5bd162aa 551f0bcc 4d9fa23f 762bf0cc 8f7f724d 399857e4 bf224136 7f465107 335d591c 5fefedf6 67f8997c 7e1ead9d c428005d 37220787 0dfeec52 9769c763 1d8bdeaa -->

## Newest sections, in full

## The transition settings (`program_transition_settings.rs`, #221 L5)

[… the earlier parts of this section are in the reference file]

- The spec every cut uses (`program_transition::effective_spec(mode, ms)`):
  `cut` → a Cut (`setting`), `fade` → a Fade of `program_transition_ms`
  (`setting`), no choice → a Fade of `program_transition_ms` (`fallback`).
  `ProgramBus::set_transition` returns whether it changed, and only a
  change is logged (`log_spec`).
- The task: `start_transition_settings(pool, bus, &shutdown)`, spawned by
  `PlaybackEngine::start_program`, runs `run_transition_settings_task(pool,
  bus, shutdown_rx, TRANSITION_SETTINGS_POLL)`: an interval whose first tick
  is immediate (the stored spec is on the bus at start), a `biased` select
  that ends on shutdown first. Each tick is one `apply_transition_settings`
  (`load_transition_settings` → `TransitionSettings::spec` → the bus); an
  unreadable store WARNs and keeps the spec in force. With no OBS
  configured nothing changes: the task needs only the pool and the bus.

## API + UI

- `GET /api/v1/program` (and the cut answer) → `transition {kind, duration_ms,
  n_slots, source (setting|fallback), active {from, to,
  start_boundary_100ns, n_slots, served_slots, progress} | null,
  transitions_done, mixed_boundaries, side_fills, cue_wait_boundaries,
  cue_timeouts}`. No `follow` block (#221 L5).
- Dashboard `ProgramControl`: the `program-transition` line, e.g.
  `Prechod: prelínanie 300 ms (predvolené)` / `(nastavenie)`,
  `Prechod: strih (nastavenie)`, plus `— prebieha N %` while a fade runs.
- Nastavenia fieldset `settings-program-transition`: `…-kind` (select
  fade "Prelínanie (odporúčané)" / cut "Strih"; a stored value that is
  neither — the retired `obs` — shows and saves as fade, the server's
  reading: `transition_choice` in `settings_form.rs`), `…-ms` (number).
- The mock derives `transition` from the stored settings (`fade` / `cut`
  → `setting`, anything else → a `fallback` fade). It runs no cg OBS and no
  sender: `/__mock/program-transition-active` injects a running window,
  cleared by `/__mock/program-reset`.

## Tests

- `program_transition_tests.rs` (pure, exact pins; the fit's from a scratch
  Python model of `FitPlan`), `program_bus_tests_transition.rs`
  (the #209 rig: A 4×2, B 8×2, C 6×2, standby 2×2; `take_all` renders each job as
  `src W` / `fill` / `mix k/n F>T`; its helpers are `pub(super)`),
  `program_bus_tests_cue.rs` (the cue gate: `standby()` is a non-live pair;
  it reads `core.pending` / `core.from_pending` directly),
  `pacer_tests_live.rs` (which pacer pairs are `emit` vs `emit_standby`, and
  the B1 pin), `program_output_tests.rs` (the mixed
  boundary on the mock sender, the fitted blend, the plan reuse at every
  band count, on small canvases), `program_output_tests_fhd.rs` (#223: a
  fade between two sizes drawn in the 1920×1080 canvas; the follow-up's
  1440p↔1440p fade, one plan, both sides scaled),
  `nv12_mix_tests.rs` (addendum 3 + #223 follow-up: the fused kernel against
  the two-pass reference on fixed-seed SplitMix64 frames at every weight
  and K = 1..=6 — every pair of sides, black / canvas picture / fitted, in
  the one pass — odd and short row counts, a sweep of small and broken
  layouts with both sides fitted, as they are and black, arbitrary run
  cuts for every kind of side, exact scratch-model pins of a fade between
  two fitted sizes and of plain fits, the exact `band_bounds`, K threads
  for K bands; the `blend` / `fitted` helpers of
  `program_transition_tests.rs` also run the kernel, so every blend and fit
  pin pins it), `program_canvas_tests.rs` (`Canvas::fade`'s pins and its
  plan order), `band_pool_tests.rs` (#223 follow-up: where each band runs
  picture after picture — `ThreadId` + name — a run that waits for a held
  band, a worker's panic named in the caller's own with the worker alive, an
  unwinding caller that waits, no worker left after the drop),
  `scene_off_tests.rs`, `program_transition_settings_tests.rs` (#221 L5:
  the settings and their spec, one read onto a real bus, an unreadable
  store keeps the spec, the task at start and on its poll). Then
  `api/program_tests.rs`, and the mock E2Es `program-control.spec.ts` +
  `settings-program-transition.spec.ts`.
- Pins were derived with scratch Python models of `ProgramCore` and the
  weight / blend math (rust-workspace.md). Re-derive them with
  your own model when the Rust changes.
- A blend pin at weight 128 cannot tell the sides apart (`f·128 + t·128` is
  symmetric): a call site that swapped `from` / `to` passes it. Pin at an
  uneven weight and note the swapped value (#279 P2:
  `program_output_tests_max.rs`, weight 64 → 72 / 100, swapped 35 / 119).
- The settings task's effect is proven by the spec it puts on the bus
  (`spec_becomes`, bounded at 20 s), never by a sleep; its start is proven
  with a poll that never comes round again (`NO_POLL`), so only the
  immediate first tick can have applied it.
- The engine tests never assert a "not yet" against the wall clock: the bus
  runs on fixed stamps, the steps are driven at chosen instants, and the real
  re-check timer is only bounded from below.

## Box acceptance (the supervisor's job, after the event)

Two playing playlists, a press via Companion with a 300 ms Nastavenia
fade: `mixed_boundaries` +9, audio RMS never more than 3 dB below the quieter
source, a dev1 VBAN capture with no zero-run ≥ 5 ms across the change, and the
owner confirms on the PA and the wall. Addendum (run 2): no `differ in size`
WARN (since #223 the fit logs only the canvas's INFO line `a picture of a new
size — fitted into the SP-program canvas`, once per new layout), the
incoming song's FLAC block 0 inside the
window, no true-zero run between the outgoing fade and the incoming song, and
`cue_wait_boundaries` ≤ 15 with `cue_timeouts` +0 — about 10–11 for a paused
playlist that starts a new song (the fills + the pre-roll, B1 above), 0 for an
already playing one.

**Also check the common production path: a PAUSED incoming playlist.** Every
off-program playlist is paused when it leaves the program; when it is cut
back on, the engine starts a NEW song for it, at the same moment as the cut.
Until that song's first decoded pair, its paced output offers fills, then
pre-roll standby pairs (black + silence) — none of them live, so the cue gate
HOLDS those boundaries (the outgoing song on program at full level) and the
fade starts on the first live pair. The wait shows up as
`cue_wait_boundaries` (~10–11, see B1) and must stay under the 15-boundary
bound (`cue_timeouts` +0). During a 2560×1440 ↔ 1920×1080 fade also read the
sender's `max_picture_us` line (≤ 15 000 since addendum 3, one pass into a
1440p output; run 2 read ~56 000 before it; since #223 a fade is drawn in the
1920×1080 canvas, and since the #223 follow-up in one pass on the band pool:
under ~12 000 for a 1440p↔1440p 9-boundary fade, see `program-bus.md`) and
`health.coalesced` +0, for a 300 ms AND a 1 s fade, with 0 late drops.

## What the operator sees at a cut, and the gate that listens to it (#347)

The owner, 20.11.2026: every switch at the events stutters, and the outgoing
song is "pulled down hard". Measured on SNV (wall-bridge's engine on Arena's
"Arena - Screen 2" + SongPlayer's log): SongPlayer's own fades were clean in
every case. Two causes were OUTSIDE SongPlayer:

- **A Companion button that presses `Blank` before its scene** fades the
  program to SongPlayer's black + silence (#245: `Blank` through the facade
  was source -2; #410 deleted the facade) for its wait, then into the
  scene. That is the "song pulled down
  hard". SNV's 13/0/3 "uvitanie" had `Blank → wait 2000 → INTRO`; its four
  pre-step actions are DISABLED since 20.11.2026, with the owner's approval.
  The pre-step was made obsolete by #327 (SongPlayer parked cg OBS on
  Blank itself after leaving "OBS manuál"); that park was facade-only and
  was deleted with the facade in #410: SongPlayer tells cg OBS nothing.
  Read a press's two cuts in the log (`cut scene=Blank source=-2` then the
  scene ~2 s later).
- **A Companion scene press freezes Arena's output 0.8–1.1 s from the
  press** (9 presses measured); a dashboard cut is clean. The cause is NOT
  found yet. Disproved by wall-bridge's REST replay (20.11.2026 21:11Z): a
  composition column connect and a "Yt music" clip connect give no gap (one
  79 ms gap). Still untested: the press's own Arena action
  `connect_column_by_name {group: 2}` (a LAYER-GROUP column), and the
  Presenter / strih-obs / NDI actions that come with it (#347).

Never read a Spout sender from a diagnostic script on the box: on
20.11.2026 a SpoutGL reader's exit damaged Spout's sender list
(`SP-program\0een 2 | …`), "Arena - Screen 2" vanished, the wall froze,
and Arena had to be relaunched.

**The gate** `e2e/post-deploy-transition.spec.ts` (SNV), verdict
`e2e/transition-gate.ts` (unit spec `transition-gate.spec.ts`):
- it records the program through a temporary VBAN output `e2e-xfade`
  (48 kHz INT16, loopback), the fan-out after the crossfade and the limiter;
- it makes one dashboard cut between two playlists (`PREFERRED`), A playing
  for 5 s first;
- it cuts only once the outgoing song has been audible (median > −50 dBFS)
  for 2.5 s, at most 45 s of waiting (a song may open silent); the press's
  arrival time is mapped onto the stream `CUT_MAP_OFFSET_MS` (100 ms) later
  (the cut lands a boundary after the press, VBAN sends L = 2 slots late);
- it fails on: a lost VBAN packet; a digital-zero run ≥ 5 ms between the cut
  and 80 % of the fade (not judged when the song had one of its own in the
  2.5 s before); a 100 ms RMS more than 20 dB under the outgoing song's
  EXPECTED level there, its pre-cut median scaled by cos² θ at the window's
  place in the fade (a natural quiet passage late in the fade passes);
  `side_fills` / `cue_timeouts` / `filled_owned` grown (read right before
  the cut and after the fade); the outgoing playlist not `Playing` half way
  through the fade (`TRANSPORT_FRACTION`: its hold ends one slot after the
  window, so a later read could find an on-time end);
- it fails at once, changing nothing, when nothing is on program (the cut
  API cannot put "nothing" back) and when Nastavenia's `program_transition`
  is a cut (no fade to judge); a failed restore of the program, or a probe
  still sending once removed, fails the test.
- A paused outgoing side shows as the DIP, not as a zero run: the incoming
  side fades in from its first sample.
- It puts the program and the output list back; the probe output stops
  before its socket closes.
- It does NOT see the press freeze (no Companion press in CI: a press drives
  Arena, the Presenter, strih, the hall lights and the FOH mixer).
