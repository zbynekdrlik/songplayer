# Full text of `.claude/rules/program-transition.md` (kept by `airuleset.py rules-split`)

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

## A cut is a transition WINDOW (`program_bus.rs`)

- `ProgramCore::cut` still records the `(first_stamp, pid)` segment of #209:
  `to` owns every boundary from the cut boundary on. It ALSO pushes a
  `program_transition::Window::cued` of the current spec: `from` (the source
  ON AIR — see the cue gate below; `None` for a fade up from nothing), `to`,
  `cut_100ns` = the cut boundary, `start_100ns` = the first MIXED boundary,
  `n_slots`, an exclusive `end`, and its `cue`. The window takes `from`'s
  pairs over `[cut, end)` (`Window::covers`); only `[start, end)` is mixed
  (`Window::slot`).
- The window half of the core is the child module `program_bus_window.rs`
  (`window_at`, `on_air`, `window_step`, `open_cue`, `commit_held`,
  `commit_mix`; 1000-line cap).
- On each window boundary the outgoing source's pair goes to `from_pending`,
  the incoming one to `pending`. The boundary is released as ONE
  `ProgramJob::Mix` once each side is here or MISSED. "Missed" uses the #209
  per-source rules (`source_missed`): the source passed the boundary, it is
  absent for 1 s, or its 3-slot grace ran out (on the sender's wall only).
  A missed side is left `None` and mixed against the standby (black +
  silence, `side_fills`). With NEITHER side
  here, the boundary is filled like any other (`ProgramJob::Standby`). Either
  reorder buffer over 16 forces the boundary.
- **A Cut is a zero-length window**: no boundary is mixed, the output is the
  #209 cut byte for byte. `ProgramCore::new()` starts with a Cut
  (`SpecSource::Fallback`), so every #209 test still runs a Cut.
- A second cut: a window that has not started at the new boundary is replaced
  (a cut back to the source that still owns it cancels it); a running one is
  TRUNCATED at the new cut boundary, and the new window starts there. The new
  cut is also placed after the newest stamp of every window's `from`, so the
  outgoing source never has a waiting pair for a boundary that left its window
  (a stale `from_pending` entry would count toward the reorder bound forever).
  A window whose cue still WAITS and whose span reaches the new cut boundary
  is truncated too and FROZEN (`Cue::Frozen`: it never opens, its boundaries
  stay held), and the new window fades out of the source really on air, the
  frozen window's `from` (`ProgramCore::on_air`). A cut back to that source
  needs no window: it just takes the boundaries over (segment only). A
  waiting window whose LATEST end lies before the new cut boundary is left
  alone: it opens by its deadline and its fade is over before the new cut
  (review round 5 — frozen, it hard-cut its two sources at its end). Both
  decisions use ONE predicate, `Window::holds_on_air` (the cue waits or was
  frozen, cut ≤ boundary ≤ end), so `on_air` and the freeze never disagree.
- `prune` drops a window once its last boundary is served
  (`transitions_done`, a Cut included; a frozen window too, a same-slot
  replaced one never). `Window::covered()` is the number of MIXED boundaries:
  the open window's (possibly truncated) span, `n_slots` while its cue waits,
  0 once frozen; `served` and the dashboard `progress` count against it, so a
  superseded fade still ends at 100 %.
- Grid math is exact: `sp_core::genlock::{grid_index_100ns,
  grid_boundary_100ns}` (tested in sp-core `genlock_tests_grid_index.rs`).
  Slots are 333 333 or 333 334 × 100 ns wide, so NEVER `start + k · interval`.

## The cue gate (#215 addendum B2, `program_bus_window.rs`)

The box run 1 finding: a playlist whose scene comes on program starts a NEW
song. Its first decoded pair arrives ~10 boundaries after the cut (the paused
song's teardown = ~4 paced-output fills, then the new song's pre-roll = ~6
standby pairs while the decoder opens, see "B1" below), so a fade laid on the
cut boundary mixed the outgoing song against silence.

- `SubmitJob::live` marks a pair of the source's OWN content: the pacer's
  `PacedSink::emit` (a decoded frame with its song audio, a stall repeat
  included) and an NDI input capture. Never live: `PacedSink::emit_standby`
  (the paused frozen picture, and via `default_submit_shared` the idle and
  pre-roll black, a starve fill, a held seek frame), the paced consumer's
  fill (`PacedConsumer::fill_job`) and the NDI input's standby pair. The
  default `emit_standby` is `emit`, so `FrameSubmitter` and emit-only sinks
  see what they always saw; `HandoffSink` overrides it (live = false).
- A Fade window starts `Cue::Waiting { deadline }` (`Window::cued`), with
  `deadline` = the cut + `CUE_WAIT_MAX_SLOTS` (15 = the design's
  `CUE_WAIT_MAX` 500 ms) and its `end` the latest it can reach (the cut +
  15 + `n_slots`). A Cut is `Cue::Open` at once and zero-length: it never
  waits.
- While it waits, a boundary is decided once the INCOMING pair is here or
  missed (its first live pair may be the one):
  - `to`'s pair is live → the cue OPENS there (`Window::open`: `start` = that
    boundary, `end` = start + `n_slots`), and the boundary is mixed as slot 0;
  - `to` decided and the boundary is the deadline → the cue opens anyway
    (`cue_timeouts` +1, WARN `the incoming source sent no live pair in time`);
  - otherwise the boundary is HELD (`commit_held`): `from`'s own pair at full
    level as a `ProgramJob::Source` (counted `forwarded`), or the program's
    standby pair when `from` missed (`filled`); `to`'s pair is dropped;
  - both missed and neither here: filled like any boundary (the core's fill +
    resync path).
- `open_cue` drops `from`'s pairs past the window's new end (they belonged to
  the wait's worst case and would count toward the reorder bound forever).
- `transition.cue_wait_boundaries` = the LAST opened window's wait (0 = live
  on the cut boundary, 15 = timed out; more only if a > 8-slot resync jumped
  past the deadline); `cue_timeouts` counts the timeouts. A frozen window
  never opens and never touches them. NOT every timeout is a fault: a
  dashboard cut to the NDI input with no source offers only standby pairs,
  so it waits the full 15 boundaries, WARNs and counts one. A dashboard cut
  to a playlist that was off program is NOT that case any more (release
  0.69.0 review 🔵 11): since #221 L4b the cut puts it on air, the playback
  authority's ON (`SceneOn` → `SelectAndPlay`) starts a new song, and the
  fade opens on that song's first live pair — a timeout there means the song
  took longer than 15 boundaries to start. Read the box's `cue_timeouts` +0
  check on playlist cuts only (a Companion press or a dashboard cut).
- A WAITING cue opens only on its own window's live pair: once a later cut
  froze it, a live pair of its incoming source inside it is held like any
  other (review round 1). `cut` reads `on_air(boundary)` BEFORE
  `windows.retain`, so a same-slot re-cut that drops the waiting window still
  fades out of that window's outgoing source. `on_air` takes the first
  window that `holds_on_air` the new boundary — WAITING or FROZEN, cut on or
  before it, end on or after it — else the selected source (windows stay
  disjoint and in push order, so at most two match, where one ends exactly
  where the next starts, and the older one holds the slot before):
  - a frozen window's end may lie on (a cut back, then a same-slot re-cut
    that drops the cut back's segment, review round 3) or AFTER the new
    boundary: cut boundaries are NOT monotone. A cut is placed after the
    newest stamp of every source still involved, and a source that drops out
    (its window served) no longer pushes it later, so a later cut can land a
    slot or more BEFORE an earlier one (review round 4, X running two slots
    ahead: cut back on b(18), the next cut on b(17));
  - a window cut AFTER the new boundary is one this cut replaces: its
    outgoing source held nothing on program yet, so it never decides (X four
    slots ahead: a Cut to B on b(17), a waiting fade B → C on b(18), then a
    cut to D on b(17) fades out of A, not B — review round 4).
- Logs: INFO `the incoming source is live — the fade starts` (from, to,
  waited) / WARN `… sent no live pair in time …` per opened cue, INFO `a later
  cut froze the fade still waiting for its cue`, and from the sender one INFO
  `the fade's mixed boundaries went out` per run of mixed boundaries
  (`boundaries`, `limited_frames`). What a fade's picture costs is the
  compositor's `max.upload_us_p99` and `max.draw_us_p99`.
  The dashboard "Prechod" line shows no counters, so it is unchanged; a
  waiting window shows as `active` with 0 %.
- `hold_for` reports a waiting window's LATEST end, so `scene_off.rs` keeps
  the outgoing playlist playing through the wait with no new timer; its
  re-check finds the window over, or asks again.

### B1: the silence before a new song is its PRE-ROLL, not a defect

Traced on #215 (comment 5856377673): after `paced output: a pacer feeds
again`, `Pacer::preroll` (`pacer_preroll.rs`) services every boundary with the
standby pair (the 1920×1080 black + silence) until `PrerollGate::poll` sees the
decoder opened (MF reader, the stems — `karaoke: mixing stems` ~93 ms after
`starting playback` — and `open_paced_decoder`) AND its first frame buffered.
The song's first decoded pair then carries FLAC block 0 (`split_sync` pairs
the first frame with every chunk up to pts + 250 ms; the A/V anchor starts the
block at the frame's media time). `pacer_tests_live.rs` pins both halves. What
would shorten the wait (main-session decisions, not built): overlap the paused
song's producer teardown (`stop` + `join`, ~4 fills) with the new song's open,
or resume the paused song on scene-on instead of `SelectAndPlay`.

## The mix (`program_transition.rs` pure, the picture on the GPU)

- Audio: equal power, `a = a_from·cos θ + a_to·sin θ`, θ = π/2 · (j + ½)/N over
  the WHOLE window (N = n · 1600 samples, j runs across boundaries), so the gain
  never steps at a boundary edge. A mono side feeds both channels; a missing
  side is silence. The audio stamp is `to`'s, else `from`'s. Two correlated
  sources sum to (cos θ + sin θ)·x, up to √2·x at mid-fade, so the sender
  runs every program block through ONE peak limiter after the crossfade
  (#210, `vban-out.md` "Data path"): a mixed block over 0.98 is scaled
  down, never clamped flat at FOH; once a fade's release tail has decayed
  (≤ ~24 boundaries) SongPlayer's own playlists pass bit for bit.
- Picture: Q8 weight `w = round(256 · (k + ½)/n)`
  (`program_transition::weight_q8`). The sender offers both sides and the
  weight to the compositor (`offer_max` → `Composition::Fade { from, to,
  weight_q8 }`), which draws them in ONE pass per target, each placed by the
  target's rule, a missing side black (`gpu-max.md`, "What one boundary
  draws"); NDI sends the read-back FHD target one slot later. There is no
  midpoint cut and no hard switch between sizes.
- #279 P5 deleted the CPU mix (`nv12_mix.rs`, `band_pool.rs`,
  `program_canvas.rs`): no picture is blended in RAM.
- `mix_audio_block` collects its samples instead of pre-sizing the `Vec`: a
  capacity formula is an equivalent mutant.

## The outgoing playlist keeps playing (`scene_off.rs`)

`handle_scene_change(pid, false)` (#221 L4b: the playback authority's OFF,
`program-bus.md`) no longer pauses at once. It asks
`ProgramBus::hold_for(pid)` (only for a Playing pipeline):

- `Hold::Until(t)`: `pid` is the `from` of a window (or a Cut) not served yet.
  `t` = one slot after the window's end. It is re-checked at `t`.
- `None`: pause now, exactly as before.

#221 L4b deleted `Hold::OnProgram` + `CUT_SETTLE` (a 500 ms wait for the
program's own source, whose cut away could follow cg OBS's scene event):
the authority drops a stale OFF, and the program's selected source is always
on air, so it is not taken off program; a hold's re-check leaves a playlist
in the authority's diffed set alone (its ON is queued). (`hold_for` of a
selected source is `None` unless an earlier window still has it as `from`,
e.g. after A→B→A in a later slot.)

The re-check is `PipelineEvent::SceneOffDue` on the engine's own channel (a
spawned sleep). If the scene is back on program by then, it does nothing.
`scene_off_step` / `scene_off_recheck` take `now_100ns`, so the tests drive
them at chosen stamps; only the wrappers read `utc_now_100ns()`.

### The wall after an OFF (`wall_after_scene_off`, #221 L4b review rounds 3-4)

The authority turns one change of the on-air set into its OFFs first, then
its ONs (`on_air_changes`). Since B4 step 6 (no mirror, the set is
SP-program's playlist alone) a press's OFF and ON come from ONE change, so
the outgoing playlist's OFF is handled before the incoming ON and usually NO
playlist is on program at the OFF. (Under L4b the ON came at the press and
the OFF only at cg OBS's answer to the mirror, so another playlist was
almost always on program by then.) Another playlist can still be on program
at an OFF after a quick cut away and back, whose stale events the engine
drops. The wall step runs before the pause/hold:

- "Another playlist on program" = `scene_active` AND in the authority's
  diffed set (`on_air_contains`). A flagged playlist out of the set has its
  OFF queued too (two members leaving in one coalesced value): counting it
  flashed its title.
- None on program: `HideTitle` (a fade, through `title::push_hide`, which
  also clears cg OBS's `#sp-title` text: round 6, the OFF cancelled the
  song's hide timer) + `HideSubtitles`, as before L4b.
- One on program: the title from `decide_wall_title` — a due title is a
  `Resync`; none due (the incoming playlist just started its song, the
  usual press) is a `HideTitle` through `title::push_hide`, so the outgoing
  title FADES (a `Resync(None)` hides at once, round 4's 🟡) and cg OBS's
  `#sp-title` text is cleared (round 5: B's ON came first, so B's Play
  re-sync still named A's title there); a failed read of the due title
  sends nothing. Its line is re-sent at once (`on_program_lines`,
  shared with the Resolume recovery, filtered to the diffed set), and ONE
  `HideSubtitles` goes only when none has a line: one playlist never clears
  another's line (the recovery's rule, `resolume-driver.md`).
- The title candidates and the re-sent lines are the wall owner's only
  (release 0.69.0 review 🟡 2, `program-bus.md` "One wall owner"); with no
  owner there are none (#221 lane 2, ROZHODNUTÉ 6002459249: no owner =
  nobody writes), so a playlist whose OFF is queued too re-syncs nothing.
- An OFF that leaves NO owner (a cut to "OBS manuál") also clears the
  stage display (`presenter::push_empty`, in `scene_off`, the OFF half
  every authority OFF goes through — so also for a playlist whose ON was
  dropped as stale) — nobody writes it any more, so the old owner's last
  line would stay for the whole manual scene. With an owner published
  whose ON is still queued (a press's OFF) it is left to that ON's
  `resync_presenter`: no blank flash
  (`tests_wall_owner.rs::the_last_owner_s_off_blanks_the_stage_display`,
  `an_off_with_the_next_owner_on_its_way_leaves_the_stage_display`,
  `an_off_that_leaves_no_owner_blanks_the_stage_display_even_unflagged`).
- The stage display (#221 review round 3): with another playlist on
  program, the OFF ends with `resync_presenter(owner)` — the wall owner's
  line at its last position, or a cleared display. It repeats the owner's
  line, or clears the display's lines while the owner is in a blank stretch
  (review round 4: blank like the wall until the owner's next line; #281:
  the owner's song title stays there, `lyrics-display.md`). (The
  round-3 case, an owner change by an OFF alone — a cut to "OBS manuál"
  while cg OBS still showed another playlist — needed the deleted union of
  `legacy_cg.shown`.)
- The other half, an ON: the wall owner's ON re-syncs the title, the line
  and the stage display to it (`scene_off::wall_after_owner_on`, review
  rounds 1-2), since the old owner writes nothing any more; details in
  `program-bus.md` "One wall owner".
- Pinned in `tests_scene_off_wall.rs` (`going_off_program_*`, a child
  module of `tests_scene_change.rs` that reuses its rig) and, for the
  wall owner, `tests_wall_owner.rs`
  (`an_owner_change_by_an_off_re_syncs_the_stage_display`,
  `the_new_owner_s_on_re_syncs_the_wall_s_line`,
  `a_new_owner_that_plays_nothing_takes_the_old_owner_s_title_down`).

### A held playlist has no side effects (release 0.68.0 blockers)

Design record 5863318980 (the cross-lane review of PR #220), plus its two
review rounds. The hold keeps the outgoing playlist DECODING, nothing more:
for every engine side effect it is off program. Before, its song's end
inside the hold started the next song off program, whose hide timer later
faded out the on-program title.

- **The hold is a marker.** `PlaylistPipeline::scene_off_due` keeps the
  pending `SceneOffDue`'s id and the abort handle of its sleeping task;
  `Some` = held. `end_hold` cancels it, and these call it:
  - every `PlayAction::Pause`;
  - a scene back on program (`handle_scene_change(pid, true)`);
  - an operator's pick (`handle_play_video`, which a ▶ resume also runs,
    and `handle_previous`): the song then plays like any song played off
    program by hand, and its end starts the next. The fade still mixes out
    of that playlist, so for the rest of the window its side is the picked
    song's pre-roll standby, then its start, at a falling weight;
  - a newer hold: a re-check that finds the window not over replaces its
    predecessor.
- **A re-check names its hold.** `SceneOffDue` carries the hold's re-check
  id, a process-wide `u64` (`NEXT_RE_CHECK`). Not a tokio task id: tokio may
  reuse one once its task has ended, which is a stale re-check's state. A
  hold registers its re-check before the engine can see the event, so
  `scene_off_due` acts only on the PENDING one and ignores any other as
  stale:
  - a newer hold replaced it: queued during an A→B→A→B, it was taken as the
    newer hold's re-check and re-checked that hold early;
  - the hold ended (a pause, a scene-on, an operator's pick): queued when
    the pick came (the engine's `select!` is unbiased), it held the picked
    song again or paused it. A pick ends the hold BEFORE its PlayVideo clear,
    so the clear goes out as for any song played off program by hand.
- **Its end, a failure or a skip never start a song off program.**
  `pause_if_held` runs first in the `Ended` and `Error` arms and for a
  `Skip`. A held playlist gets `SceneOff`, the hold's own end, instead of
  `SelectAndPlay` / `ReplayCurrent` / Single's `SendBlack`. So none of
  these happen:
  - an off-program `Started` (its title timers took down the on-program
    title);
  - a `record_play` of an unaired song;
  - the song-end `clear_lyrics_display` (see the next bullet).

  The accepted trade-offs:
  - A song that ends inside the hold is not followed by the next one, and
    the rest of the window mixes the paused side's standby. The hold is the
    fade plus up to 15 slots of cue wait: about 0.8 s for a 300 ms fade, up
    to about 10.5 s for the longest one (300 slots).
  - The pause keeps its resume point while the playlist stays paused. For
    a song that ENDED that is its end (a later ▶ plays its last moment,
    then the next song); for a skipped one the skipped song where it was
    (the skip is not carried over). Every Play drops the resume point
    (`begin_play`), so it never outlives the pause.
- **`clear_lyrics_display` follows the dispatch gates.** A held playlist
  clears nothing. One merely off program leaves the shared subtitle clips
  alone, as its lines do; its own karaoke WS clear still goes out, and its
  Presenter clear only while it owns the wall (#221: never for a playlist
  played off program by hand, `program-bus.md` "One wall owner").
  Before, a held song's `Started` with no lyrics, and any off-program song
  end or PlayVideo, blanked the on-program playlist's `#sp-subs` line (its
  dedup key kept it blank until its next line).
- **A `Started` a pause overtook shows nothing.** The Play went out, then a
  pause came (the hold's end, the dashboard's Pause) before the song's
  `Started`. After the NowPlaying broadcast the arm returns, with no lyrics,
  clock, timers or clear; the resume's `Started` does them. The test is
  "paused since the last Play": `paused_at` is set (every Pause sets it,
  every Play clears it in `begin_play`). Not the `WaitingForScene` state: a
  Skip whose selection starts nothing leaves that state with no Pause sent,
  and the pipeline keeps playing the song (review round 5).
- **The bus needs nothing new.** A paused paced pipeline emits its frozen
  last frame + a silent block per boundary (`Standby::FrozenLast`), an ended
  one its idle standby. They are `from`'s pairs like any other (only `to`'s
  liveness gates a window). A side that sends nothing is MISSED and mixed
  against the program standby, so the window never stalls.
- **Both title timers fire only on program** (`title_timers.rs`): the hide
  timer reads `scene_active` when it fires, like the show timer — and, while
  another playlist owns the wall, neither fires (`WallGate`, release 0.69.0
  review 🟡 2: one on-air member's hide timer took the other's title down). A pause
  cancels them, and on program it clears the line
  (`clear_lyrics_display`) and re-syncs the title (`resync_after_play`): a
  paused song's title and line are not due, so they go down at the pause,
  as any later re-sync would take them down. Off program (the hold's end)
  nothing of the song is up, so nothing is sent. With several SongPlayer
  playlists on one program scene the clear also blanks the other's line,
  like the song-end and PlayVideo clears: the shared-clip corner, where the
  lines already overwrite each other at every line change (older, as is).
- **The stage display at a scene change.** The wall owner's ON re-syncs
  it (`resync_presenter`), an OFF with another playlist on program too,
  and (#221 lane 2) the last owner's OFF with no owner left clears it.
  Residual (older than the hold): the karaoke view of a song without
  lyrics whose `Started` came inside the hold (its clear skipped) stays on
  its last line for that song.
- **The lyrics survive the hold.** The scene-off used to drop
  `lyrics_state`, so a scene back on inside the hold played on with no
  subtitles. Now:
  - While held, `dispatch_lyrics_if_changed` sends nothing to the wall, the
    Presenter or the karaoke WS, which is what `None` did. The gate is the
    MARKER, not `scene_active`: a song played off program by hand still
    feeds its karaoke WS
    (`tests_wall_owner.rs::with_no_wall_owner_a_playlist_played_off_program_feeds_no_presenter`);
    the Presenter only ever takes the wall owner's line (#221), and the
    owner's scene gate on the wall lines is
    `dispatch_lyrics_resolume_gated_on_scene_active`.
  - The scene-off resets the wall and Presenter dedup keys (the wall was
    cleared), so a scene back on re-sends the line at the next Position.
  - The PAUSE drops the lyrics, where the scene-off used to: a Position
    queued before the pause took effect sends nothing. Every Play drops
    them too (`begin_play`, with the position set to the Play's start): a
    recovery before the new `Started` must not re-push the old song's line.
- Pinned in `tests_hold.rs`. The hold there is real: the bus cuts a minute
  ahead on the live clock. "No Play was sent" is read from the title clock,
  which every Play clears (`begin_play`). That works on every platform:
  the Windows test pipeline never answers a Play, so counting its replies
  is not portable. A "nothing went out while held" check must use a NEW
  line: the same line is held back by the dedup keys anyway, so it proves
  nothing.

## The transition settings (`program_transition_settings.rs`, #221 L5)

The transition every cut uses comes from Nastavenia alone. #221 L5 (owner
directive 5999795799: SongPlayer is the master switcher, cg OBS is only the
NDI input "OBS manuál") DELETED the OBS follow: `program_follow.rs` and its
three test files, the follow test of `tests/obs_snapshot_follow.rs` (L6
then deleted the client's snapshot, its transition reader and
`tests/obs_snapshot.rs` too), `FollowShared`, the
`program_follow_obs` setting, `TransitionMode::Obs`, `SpecSource::Obs`,
`spec_from_obs`, the `ObsTransition` re-export, the `follow` block of `GET
/api/v1/program` and the "podľa OBS" UI. Do not bring any of it back; the
event-night watcher `%TEMP%\sp_follow.ps1` it replaced stays retired. A
stale `program_follow_obs` row in a box's settings table is never read.

- Settings (`sp_core::config`, re-read every 5 s):
  - `program_transition`: `fade` (the default) / `cut`, trimmed
    (`TransitionMode::parse`); any other stored value (the retired `obs`
    included) is no choice, i.e. the default fade;
  - `program_transition_ms`: a positive integer, default 300 (= 9 slots),
    rounded to whole slots, at least 1 slot, at most 300 slots (10 s). ONE
    parse for the server and the Nastavenia form:
    `sp_core::config::program_transition_ms` (+ `MAX_PROGRAM_TRANSITION_MS` =
    10 000, pinned equal to 300 slots by a test). The form shows the value the
    server uses, so its `min` / `max` never refuse a save of a stored
    out-of-range value.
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

- `program_transition_tests.rs` (pure, exact pins), `program_bus_tests_transition.rs`
  (the #209 rig: A 4×2, B 8×2, C 6×2, standby 2×2; `take_all` renders each job as
  `src W` / `fill` / `mix k/n F>T`; its helpers are `pub(super)`),
  `program_bus_tests_cue.rs` (the cue gate: `standby()` is a non-live pair;
  it reads `core.pending` / `core.from_pending` directly),
  `pacer_tests_live.rs` (which pacer pairs are `emit` vs `emit_standby`, and
  the B1 pin), `program_output_tests.rs` (the mixed boundary's audio and
  stamps on the mock sender), `program_output_tests_max.rs` (both sides and
  the weight offered to the compositor); the picture itself is pinned in
  sp-gpu (`composition_tests.rs`, `reference.rs`, the WARP tests),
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
WARN, the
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
bound (`cue_timeouts` +0). During the fade `max.upload_us_p99` +
`max.draw_us_p99` stays inside the slot and `health.coalesced`, `ndi.repeats` and `max.coalesced` do not
rise, for a 300 ms AND a 1 s fade, with 0 late drops.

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
