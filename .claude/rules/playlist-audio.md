---
paths:
  - "crates/sp-core/src/audio_fx*.rs"
  - "crates/sp-core/src/presentation_gain*.rs"
  - "sp-ui/src/components/presentation_gain_field.rs"
  - "e2e/settings-presentation-gain.spec.ts"
  - "crates/sp-server/src/playback/playlist_fx*.rs"
  - "crates/sp-server/src/playback/pipeline_paced.rs"
  - "crates/sp-server/src/api/playlist_audio*.rs"
  - "crates/sp-server/src/db/models_playlist_fx*.rs"
  - "crates/sp-server/src/db/mod_tests_v33.rs"
  - "crates/sp-server/src/db/mod_tests_v46.rs"
  - "crates/sp-server/src/db/migration_v50.rs"
  - "crates/sp-server/src/db/mod_tests_v50.rs"
  - "crates/sp-server/src/peer/playlist_fx*.rs"
  - "e2e/settings-audio-fx-profile.spec.ts"
  - "sp-ui/src/components/playlist_audio*.rs"
  - "sp-ui/src/components/playlist_card.rs"
  - "e2e/mock-api.mjs"
  - "e2e/playlist-audio.spec.ts"
  - "e2e/post-deploy-playlist-audio.spec.ts"
---

# A playlist's own volume + EQ (#242; the panel rebuilt live, #278)

The owner's ruling (#242): every playlist has its OWN volume (dB) and its
OWN parametric EQ, set per playlist and per node on the Dashboard. No
seeded values (a new playlist and every migrated one start untouched), no
fixed curve from cg OBS's old filters, no "one pinned song" (PP's 90s is a
separate one-song playlist in mode Single).

## The pieces

- **Model + maths, `sp_core::audio_fx`** (WASM-safe, unit-tested,
  mutation-gated — sp-ui has no unit-test job). `PlaylistFx { gain_db, eq:
  Vec<EqBand> }`, `EqBand { kind, freq_hz, gain_db, q, enabled }`,
  `deny_unknown_fields`. Limits: volume and band gain −30..=+12 dB, 20..=20 000
  Hz, Q 0.1..=10, at most 8 bands; `validate` → `FxError` (English
  `Display` for the API, `sk()` for the dashboard, bands counted from 1).
  RBJ biquads (`coefficients`, freq clamped to 0.49 × rate), `response_db`
  (volume + every ENABLED band), `curve` / `curve_path` (log axis, the box
  `CURVE_DB_MIN` −36 .. `CURVE_DB_MAX` +18 dB, clamped).
- **Rows, V33**: `playlists.audio_gain_db REAL NOT NULL DEFAULT 0` +
  `audio_eq TEXT NOT NULL DEFAULT '[]'`. `models_playlist_fx`: a row whose
  JSON does not read (or fails `validate`) plays untouched, with a WARN.
- **Live register, `playback::playlist_fx`**: one `FxSlot` per playlist id
  (settings + an `AtomicU64` generation). Startup `load_all`s every row
  BEFORE `create_startup_pipelines`. The API writes the row FIRST, then
  `global().set`s it.
- **Where it applies**: the decode thread wraps each song's audio stream
  right after the stem mix (`pipeline_paced::run_decode_producer`,
  `playlist_fx::wrap`), so the preview tap, the pacer, the program bus and
  every audio output (NDI, VBAN, ASIO) get the processed audio, and a cut or fade between playlists mixes processed
  audio. The wrapper polls its slot's generation on EVERY chunk: a change
  reaches the playing song at its next chunk.
- **DSP, `playback::playlist_fx_dsp::FxProcessor`**: transposed direct form
  II per channel, f64 state. A volume change ramps over `FX_RAMP_FRAMES`
  (2400 = 50 ms at 48 kHz) by a counter and lands exactly; a change of the
  filters CROSSFADES the old cascade into the new one over the same 2400
  frames (no click, no state reset); a change that lands while a fade
  still runs WAITS for its end (`pending`, the latest wins: cutting a fade
  short jumps); a volume-only change keeps the filter state. The default sound (0 dB, no enabled band) is BIT-IDENTICAL
  passthrough — never multiply by 1.0 "to be safe" outside a ramp.
  - **#278: a new cascade fades in WARMED, never from zero state.** The
    processor keeps the last `WARM_MS` (300 ms, `warm_frames(rate)`) of
    its input, interleaved, in `history`. It keeps it in passthrough too,
    so the first band added to an untouched playlist is warmed. `fade_to`
    runs the new cascade over that history before the fade.
  - The live panel sends an edit every 50 ms during a drag. From zero
    state, a narrow boost dragged across a tone rang up inside every fade:
    a wobble at the drag's rate, at -28 dB rms of error.
  - Measured with a line-by-line Python model (#278 comment 6224608759):
    the warm-up takes that case to -131 dB, and the limits' worst
    (20 Hz, Q 10) from -35 to -51 dB.
  - A state-carrying coefficient switch was modelled and rejected: -33 dB
    on a plain Q 1 drag.
  - The exact-window test feeds a reference processor ONLY the last 14 400
    frames and compares bit for bit after the fade. A slow 20 Hz Q 10
    filter makes one frame more or less, or a window that never forgets,
    visible.
- **API**: `GET /api/v1/playlists/{id}/audio` → `{gain_db, eq, generation}`;
  `PUT` (raw `Bytes` → `serde_json::from_slice::<PlaylistFx>`, so a bad body
  is 400 `audio body: …`, a limit 400 with `FxError`'s text) → 204 with no
  body (`put_json_empty` on the dashboard); 404 for an unknown playlist,
  nothing written on any refusal.
  - **#278: the row and the live register are written under ONE lock**
    (`api::playlist_audio::WRITES`, a tokio Mutex for every playlist), so
    the register always holds what the row was last written with.
  - Without it, an earlier PUT (the panel gives a send up after 10 s, and
    its successor may overlap it) could set the register after the later
    one wrote the row.
  - The test holds the lock and checks that a PUT writes neither until
    the lock is released.
- **Dashboard (#278 rebuilt it; design comment 6221171333, the owner's
  ROZHODNUTÉ 6220698978: "the EQ processes correctly, the UI is the
  problem")**: the collapsed "Zvuk playlistu" panel on the playlist card,
  under the Player, modelled on iemmixer's `iem-ui/src/components/eq_modal.rs`.
  It loads on first open and shows its fields ONLY once the load landed
  ("Načítavam…" before: an edit made earlier was overwritten by the load,
  CI run 37975959175; `/__mock/playlist-audio-delay` reproduces it). A
  load that lands after the panel was torn down (navigation) writes
  nothing (`loaded.try_get_untracked()`, sp-ui-frontend.md).
  - `playlist_audio.rs`: the state (`EqEdit`, all `Copy` handles: `fx`, a
    band id per `fx.eq` entry in `ids`, the cards' `order`, the send gate,
    the status), the volume row, "Pridať pásmo" (one button per type,
    `playlist-audio-add-<kind>`), the status line. `playlist_audio_curve.rs`:
    the SVG. `playlist_audio_band.rs`: one card.
  - **Per-type defaults, ONE table** `sp_core::audio_fx::default_band`:
    high-pass 80 Hz, low shelf 120 Hz, peak 1 kHz Q 1, high shelf 8 kHz,
    low-pass 16 kHz, the rest Q 0,707, 0 dB, on. A type change is
    `with_kind`: the new type's frequency and Q, the gain and on / off kept.
    (Before #278 every new band was a 1 kHz peak: a high-pass made from it
    cut at 1 kHz, the owner's measurement.)
  - **The curve**: `viewBox` 800×300 (`audio_fx_view::BOX_W/BOX_H`), the
    card's width, `aspect-ratio` kept, `preserveAspectRatio="none"`; the
    box stays −36…+18 dB (`CURVE_DB_MIN/MAX`). Grid `FREQ_GRID` (20 Hz …
    20 kHz) + `DB_GRID` (every 6 dB, the 0 dB line brighter); the summed
    curve `curve_path` + its fill `fill_path` (that drawn curve closed to
    0 dB, so a drag computes the curve once); each
    ENABLED band's own curve `band_path` (its filter alone, no volume; off
    = `d=""`) in its type's colour (`--eq-kind` on `.kind-<name>`); one
    handle per band at `handle_xy` (a high-/low-pass on the 0 dB line).
  - **A handle** = its dot (`circle.eq-handle-dot`, `HANDLE_R` 9, no
    pointer events), its number, and on top an invisible GRIP
    (`circle.eq-handle-grip`, `GRIP_R` 22 box units: a phone draws the
    800-unit box ~340 px wide, where the dot alone is ~4 px) that takes
    the pointer and the wheel. Specs aim at the grip, read the dot's
    `cx` / `cy`.
  - **A handle's drag**: `pointerdown` captures the pointer on the grip
    (`set_pointer_capture`), `pointermove` maps the pointer into the box
    (`to_box` over the SVG's own `getBoundingClientRect`: the SVG has NO
    border or padding, its frame is an `outline` drawn inside, else the
    mapping is off by the border and a level drag reads −0,1 dB) and sets
    the band to `dragged_from(band, grab, ..)` = `dragged(..)` at the point
    the handle's centre is carried to (frequency always, gain only for a
    shelf / peak, both snapped): `grab` = `grab_offset` at `pointerdown`
    (the pointer less the handle's centre), so a handle taken anywhere on
    its grip moves BY the pointer's travel, never jumps to the pointer
    (live audio: a tap off the centre would change the sound; review
    round 4); `pointerup` / `pointercancel` / `lostpointercapture` end it
    once (`finish`). The wheel over a handle: `wheel_q` (×1,1 per notch of
    100, up narrows) through the handle's own `WheelTurn`, which adds up
    small events until they reach the next 0,01 (a touchpad's few pixels
    never stick, nor move Q faster than a mouse wheel; a turn the other
    way starts afresh, so a turn past a limit is never owed); a direct,
    non-passive listener, so `preventDefault` keeps the page still.
  - **The cards** go by frequency, a tie by iemmixer's type rank
    (`display_order`), numbered like their handles. The order is taken at
    the load, an add, a remove and every gesture's end (`EqEdit::finish`),
    NEVER during a drag; cards and handles are `<For>`s keyed by the band
    id, so a new order MOVES a card (the same element, the spec pins it)
    and an edit re-creates nothing. A moved card's focused control loses
    the focus (the browser re-inserts it), so `finish` gives it back in
    the next animation frame, with `preventScroll` (web-sys
    `FocusOptions`): the page never jumps. A card reads its band through a
    `Memo`.
    Every `<option>` carries a reactive `selected` (the #233 trap).
  - **Sliders**: frequency and Q are log sliders over 0…1000
    (`freq_slider`/`slider_freq`, `q_slider`/`slider_q`); gain and volume
    are native ranges over −30…+12 dB, step 0,1. Values shown in Slovak
    (`freq_label` "1,25 kHz", `gain_label` "+2,5 dB" / "0,0 dB" / "−3,5 dB",
    `q_label` "Q 0,71"); what is shown is what is sent (`snap_freq`: three
    significant digits, `snap_gain` 0,1 dB, `snap_q` 0,01). A double-click
    on a row (`band-<field>-value`, `playlist-audio-gain-value`) resets
    that value to the type's default (the volume to 0 dB); the greyed gain
    row of a high-/low-pass resets nothing (it keeps the gain it does not
    use for a later shelf or peak) and its tooltip says so (a reactive
    `title`: "Orezanie basov a výšok zisk nepoužíva"). Each slider has
    the #200 drag gate: while the pointer holds its thumb it shows the
    pointer's own position (`audio_fx_view::slider_shown`), never the
    snapped value mapped back (a log slider's snap would make the thumb
    jump under the pointer); `change` / `pointerup` end it,
    `pointercancel` too.
  - **Live, no "Použiť"**: every change is `PUT …/audio` of the settings
    AS THEY ARE at the send. The rule is the pure
    `sp_core::audio_fx_send::SendGate` (`changed` / `flush` / `landed` /
    `tick` → `Idle` / `Send` / `WaitMs`): at most one send per 50 ms
    (`THROTTLE_MS`, from the last send's start), never a second request in
    flight, a gesture's end (`finish`: a release, a switch, a type, a reset,
    an add, a remove) sends at once. A slider commits on `pointerup` AND
    `change` (#200: never on `change` alone); a lost release costs nothing,
    the armed timer still sends the last value. An answer is awaited
    `ANSWER_TIMEOUT_MS` (10 s), then given up through `SendGate::landed`
    ("Uloženie zlyhalo: server neodpovedá", nothing re-sent: a server
    that does not answer is not hammered), so it never holds the gate in
    flight and the next change goes out. The given-up request is still
    watched (`EqEdit::watch_late_answer`, the pure
    `audio_fx_send::late_answer`): when newer settings went out meanwhile
    it may have landed OVER them — an error too, the server may have
    written the row before it failed — so they are sent once more;
    landing ok over unchanged settings with nothing going out, it was the
    save ("Uložené"). The status texts and `answer_sk` live in
    `audio_fx_send` too. Residual: the server writes the row, then the
    register, per request, so two PUTs that overlap there (only a
    given-up one and its successor) can leave the register a step behind
    the row until the re-send. `validate` runs before every send
    (`FxError::sk` on the status line). Status line: "Ukladám…" while
    busy, then "Uložené", or "Uloženie zlyhalo: …".
  - The playing song follows each PUT through the DSP's 50 ms crossfade;
    back-to-back PUTs queue in its `pending` (the latest wins).

## #355: a joint SNV + PP event plays PP's set (the owner's ROZHODNUTÉ 28.11.2026)

At a joint outdoor event the rigs are connected and SNV's SongPlayer plays
into PP's LV1 through the DSG. Then EVERY playlist sounds as PP's SongPlayer
has it set, on ALL of SNV's outputs (wall / NDI, Dante in-ears, the LV1
feed: one register, no per-output chain — the owner chose "all outputs").
In the SNV mode nothing changes. Design: the main session's comment on #355
(rejected: SNV listing PP as a peer — its workers would ask PP before every
job; a per-output fx chain).

- **The switch** `audio_fx_profile` (`sp_core::audio_fx_profile`): `snv`
  (unset, blank or any other stored value) | `pp`, read live; the settings
  PATCH takes `""` / `snv` / `pp` only (`checked`, 400 + nothing written,
  the mock refuses it too); Nastavenia "Zvuk playlistov" (a select in the
  main form, `sp-ui` `playlist_audio_profile.rs`) sends it only when it
  differs from the loaded value (`profile_to_send`).
- **PP's set reaches SNV by a PUSH** (SNV lists no peer, so it fetches
  nothing): `peer::playlist_fx_push` on every node; only one whose `peers`
  lists `snv` sends (`NodeConfig::peer("snv")`). It PUTs
  `{node, presentation_gain_db, playlists: [{youtube_playlist_id, name,
  audio_gain_db, audio_eq}]}` (#389: its global presentation gain, left out
  at 0 dB so an older SNV takes the push; every playlist but the kind-`test`
  one, each its own sound; the id is the
  `list=` value of the row's `youtube_url`, `youtube_playlist_id`; a sound
  that does not read goes as the default) to `PUT /api/v1/peer/playlist-fx`
  (`PeerClient::put_json`: the key + Cloudflare headers, 30 s, the answer
  bounded at 64 KiB) 30 s after the start (`run`'s `first_after`), once the
  edits here went quiet for 2 s after an accepted `PUT …/audio`
  (`playlist_fx_push::changed` rings `wake()`, a `Notify`, both handed to
  `run` by `lib.rs`; a drag that never stops pushes every 10 s,
  `MAX_DEBOUNCE`), every 10 min, a failure again after 60 s, a 503 (SNV
  paused or held, `FxPushStatus::paused`) after its `Retry-After` 600 s.
  `log_kind`: one INFO per push that says something new (`news`), one WARN
  per new failure, else DEBUG. The last push is
  `/api/v1/status.audio_fx_profile.push` (`last`, written only by `run`).
- **SNV receives it** (`peer::playlist_fx_receive`, behind the peer API's
  guard: 404 not serving, 401 key, 503 while the operator paused transfers,
  `no-store`; #230's background hold lets THIS route through, `api::passes_the_hold`).
  The body is parsed strictly (`peer::playlist_fx_wire::parse`: `{node,
  presentation_gain_db?, playlists: [RawValue]}` (the gain −30…+12, absent
  = 0 dB) then each entry typed, `deny_unknown_fields`,
  ≤ 256 KiB, ≤ 256 playlists, names 1..=200 characters with no control
  character, a playlist id 2..=64 of `A-Za-z0-9_-`, `validate` per entry;
  a refusal names `playlists[i]` and line / column, never the input). Each
  entry matches ONE local playlist (`match_playlist`: the YouTube playlist
  id, several with it decided by the exact name, else the exact name — over
  ALL local playlists, also for a pushed id no local playlist has: the
  design's "id, else name"; the `test` kind is never matched). Two passes
  (`playlist_fx_receive::matched`): every entry whose id names a local
  playlist first, then the rest by name, so an id match is never beaten by
  an earlier name-only one; a local playlist is taken once (a later entry
  for it is unmatched). Under the one write lock (`WRITES`) the
  profile is REPLACED whole (`replace_profile`, one transaction: a playlist
  PP no longer sends loses its copy) with its receipt, then the register
  syncs. The answer `{matched, unmatched}`.
- **Stored as profile `pp`, V46**: `playlist_fx_profiles (playlist_id →
  playlists ON DELETE CASCADE, profile, audio_gain_db, audio_eq,
  received_at_ms, from_node, PK (playlist_id, profile))` +
  `playlist_fx_receipts (profile PK, from_node, received_at_ms, matched,
  unmatched JSON)`. A copy that does not read or validate plays untouched
  (`row_fx`, WARN). The copy persists: joint mode works with PP's PC off.
- **The register plays the ACTIVE set** (`playback::playlist_fx_profile`):
  `active_fx` = PP's copy under `pp` when the playlist has one, else its
  own row. `load_all` at startup takes it; `run(pool, register, every)`
  re-reads the setting and the sets every 2 s (`SYNC_EVERY`) under the one
  write lock, which lives with the register since #355
  (`playback::playlist_fx::WRITES`, re-exported where the PUT took it) and
  `apply`s them through
  `FxRegister::set_if_changed`, so a switch (or a push under `pp`)
  crossfades only the playlists whose sound differs, through the DSP's
  2400-frame ramp, and leaves every other slot's generation as it was.
  One INFO per profile change (`playlist sound: the active set`).
- **#358 (the owner reversed the read-only copy, 5.12.2026): under `pp`
  the set is EDITABLE here, and the switch LOADS.** Design: #358 comment.
  - A local working set, profile **`pp_edit`** in the same V46 table (no
    migration). Under `pp` a playlist plays its `pp_edit` row, else PP's
    copy, else its own row (`active_set`).
  - The settings PATCH that moves `audio_fx_profile` INTO `pp` from
    another value drops every `pp_edit` row (`enters_pp` +
    `switch_loads`, under `WRITES`, before the setting is stored): PP's
    last STORED copy plays again, so PP may be switched off. A PATCH that
    keeps `pp` loads nothing.
  - A push from PP replaces only profile `pp`: it never overwrites an
    edit; an unedited playlist follows PP's newest copy.
- **The dashboard API**: `GET …/audio` → `gain_db` / `eq` = the values
  that PLAY (under `pp`: edit, else copy, else row), `active_profile`,
  `source` (`pp` under `pp` with an edit or a copy), `edited`, and `pp
  {gain_db, eq, received_at_ms, from_node}` | null (PP's copy as sent). A
  `PUT …/audio` under `snv` writes the row; under `pp` the playlist's
  `pp_edit` row (`from_node` `local`; 404 for an unknown playlist), never
  the row; the register always (`write_set`). The panel's PUT names the
  profile it LOADED under (`?profile=snv|pp`): a profile switched since is
  409 (`PROFILE_SWITCHED`, nothing written; the panel says
  `audio_fx_send::PROFILE_SWITCHED_SK`), so a panel opened before a switch
  never writes SNV's values into the PP set or the other way. A PUT
  without the query (a script) writes the active set.
  - The settings PATCH drops the edits BEFORE it stores the setting: a
    failed drop leaves the profile as it was, so the next PATCH loads again.
- **The panel**: always the editable panel. Under `pp` the note follows
  whether PP SENT the playlist (GET's `pp` present), never `source` (an
  edit of a playlist PP never sent plays the PP set too): `PANEL_PP_SK`
  (`playlist-audio-pp-note`) or `PANEL_NO_COPY_SK`
  (`playlist-audio-pp-missing`, it started from SNV's values). Loaded once per open (a switch while the
  panel is open shows at its next open).
- **Visible**: `/api/v1/status.audio_fx_profile` = `sp_core::audio_fx_profile::FxProfileStatus`
  `{active, pp_received_at_ms, pp_from_node, pp_presentation_gain_db (#389,
  the gain PP's last push carried), pp_copies, pp_unmatched,
  without_pp_copy, now_ms, push}` (`without_pp_copy` only once PP's set
  came: before, no playlist lacks one); Nastavenia's lines `received_sk`,
  `missing_sk`, `push_sk`. The panel reads `…/audio` again at every open.
- **The peer key now grants a write**: whoever holds SNV's `peer_api_key`
  (behind Cloudflare Access on the public path) can set every playlist's
  PP copy, which plays on every output under `pp`; `node` in the body is
  the sender's own word (recorded as `from_node`, never checked: SNV lists
  no peer to check it against).
- **The hold**: SNV's background hold (#230, a service, up to 4 h) does NOT
  stop the push (main session at integration, 28.11.2026: a few hundred
  bytes, and a joint event's operator changes PP's EQ exactly during the
  service); every other peer route stays held. Only the operator's pause
  (`peer_transfers_paused`) answers it 503: PP retries after the 600 s
  `Retry-After` and SNV keeps the copy it stored last.
- **The gates**: SNV's `post-deploy-playlist-audio.spec.ts` runs only
  under `active_profile` `snv` (#358: under `pp` its PUTs would write
  `pp_edit` rows that pin a playlist against PP's next push — a named
  failure: switch Nastavenia back); PP's subset
  `post-deploy-pp.spec.ts` "PP pushes its playlist sound to SNV through
  Cloudflare" reads `status.audio_fx_profile.push` ≤ 150 s (the first push and one retry) until one is taken or SNV answers paused, and fails on
  any refusal (`peer-probe-gate.ts::fxPushFailures`, unit spec
  `peer-probe-gate.spec.ts`).
- **Tests**: `audio_fx_profile_tests.rs` (the switch, the id, the matcher,
  the texts), `models_playlist_fx_profiles_tests.rs`, `mod_tests_v46.rs`,
  `playlist_fx_profile_tests.rs` (the active set, a switch moves only the
  changed slots, `only_a_switch_into_pp_loads_the_copy`),
  `playlist_audio_tests_pp_edit.rs` (#358 through the real router: a PUT
  under `pp` plays at once and keeps SNV's row, a push never overwrites an
  edit, the next switch loads again, no copy = start from SNV's values),
  `routes_tests.rs::status_names_the_playlist_sound_profile`,
  `settings_tests_audio.rs`, `peer/playlist_fx_{wire,receive,push}_tests.rs`
  (the push over real HTTP between two `TestNode`s, each with its own
  register: `Exchange::with_fx`); mock E2E `e2e/settings-audio-fx-profile.spec.ts`
  (mock knob `/__mock/playlist-fx-pp {copies, received_at_ms, unmatched}`,
  cleared by `/__mock/playlist-audio-reset`; #358: the mock keeps the
  `pp_edit` map, shown as `pp_edit` on `/__mock/playlist-audio`, and its
  settings PATCH drops it on a switch into `pp`). Locally the mock E2E
  needs `node e2e/mock-api.mjs &` on 8920 and a `trunk build` first.

## #389: one gain for every presentation

The owner at the 12.12.2026 event: "potrebujeme mat aj globalny gain pre tie
sceny" (each presentation was set to −6 dB by hand; a new one started too
loud). Scope: presentations (`kind = presentation`) only.

- **The setting** `presentation_gain_db` (`sp_core::presentation_gain`): a
  node setting, `""` = 0 dB, else dB within −30…+12 (`checked` in the
  settings PATCH, 400 with the reason; `gain_db` reads a stored value,
  unreadable = 0). Per node, never per profile.
- **Where it applies:** the register, so every output. `playlist_fx_profile::
  active_set` (startup `load_all`, the 2 s pass, a push from PP) gives a
  presentation `plays(id, active sound, presentations, gain)` =
  `with_global`: own volume + the gain, clamped, the EQ untouched; Nastavenia's
  PP line names PP's gain when it is set (`received_sk`,
  `FxProfileStatus::pp_presentation_gain_db`); the audio
  PUT sets the register through `plays_now(pool, id, profile, fx)` (own +
  gain at once, no jump until the next pass). 0 dB leaves the sound as it is
  (bit-identical).
- **PP's set plays with PP's gain** (#389 review): PP's push matches
  presentations too (by name). Every pushed playlist carries its OWN
  volume; the push's body carries PP's global gain once
  (`presentation_gain_db`, within −30…+12, absent = 0 dB: a PP from before
  it; `playlist_fx_wire`), kept on the receipt (V50,
  `models_playlist_fx_profiles::pushed_presentation_gain`). Under `pp` a
  presentation that takes PP's copy, or an edit of it made here, plays with
  PP's gain; one PP sent no copy of plays its own row or an edit of its own
  with SNV's gain (`playlist_fx_profile::global_gain`, `active_set`,
  `plays_now`). Under `snv` every presentation is its own + SNV's gain. So
  both panels show the own volume and no gain is ever stored in a sound. A
  gain PATCH asks the push to send again (`settings.rs`,
  `playlist_fx_push::changed`). Known edge: PP starts or stops sending a
  copy of a presentation that has an edit here: the edit then plays with
  the other node's gain (a step of the difference between the two gains).
- **The panel** (`GET …/audio`) shows and edits each presentation's OWN
  volume; the global gain is never written into a row.
- **UI:** Nastavenia "Zvuk playlistov" → "Hlasitosť všetkých prezentácií (dB)"
  (`presentation_gain_field.rs`, `settings-presentation-gain-input`), saved on
  change, sent only when it differs as a gain (`to_send`). #403 review: a
  blank or unreadable value is NEVER sent (a number input reports "-" or
  "1e" as `""`, which stored is 0 dB): `presentation_gain::refusal` shows
  "Hlasitosť všetkých prezentácií musí byť číslo od −30 do +12 dB"
  (`settings-presentation-gain-error`) and blocks the form's save; 0 dB is
  typed as 0. Mock:
  `presentationGainRefusal`, stored trimmed. Spec
  `e2e/settings-presentation-gain.spec.ts`.
- **Tests:** `presentation_gain_tests.rs`, `playlist_fx_profile_tests.rs`
  `a_presentation_plays_its_own_volume_with_the_global_gain`,
  `playlist_audio_tests.rs` `a_presentations_own_sound_plays_with_the_global_gain`,
  `settings_tests_audio.rs` `the_presentation_gain_is_checked`,
  `a_presentation_gain_change_asks_for_a_push` (counted through
  `playlist_fx_push::changes`, never by waiting on the shared wake-up);
  the review's PP cases `under_pp_a_copied_presentation_plays_with_pps_gain`,
  `playlist_audio_tests_pp_edit.rs`
  `a_presentation_edited_under_pp_plays_with_the_gain_of_its_set`,
  `playlist_fx_push_tests.rs`
  `a_presentation_plays_under_pp_with_the_gain_pp_pushed`,
  `playlist_fx_wire_tests.rs`
  `the_pushing_nodes_presentation_gain_travels_and_is_checked`,
  `models_playlist_fx_profiles_tests.rs`
  `a_push_keeps_the_pushing_nodes_presentation_gain`, `mod_tests_v50.rs`,
  sp-core `the_pp_line_names_pps_presentation_gain`,
  `the_status_names_pps_presentation_gain`.

## Tests

- `audio_fx_tests.rs` (+ #278: the wire names, labels, `default_band`,
  `with_kind`), `audio_fx_view_tests.rs` and `audio_fx_send_tests.rs`
  (#278: every pin from a scratch model of the same formulas / the gate,
  each listed mutant mapped to a killing test), `models_playlist_fx_tests.rs`, `mod_tests_v33.rs`,
  `playlist_fx_dsp_tests.rs` (measured gain of each band type against
  `response_db`, ±0.05 dB; ramp; crossfade formula; bit identity),
  `playlist_fx_tests.rs` (a change while a song plays reaches its next
  chunk), `playlist_audio_tests.rs` (through the real router).
- Mock E2E `e2e/playlist-audio.spec.ts` (#278, viewport 1600×1000, REAL
  mouse drags of the handles and sliders, the wheel, double-clicks; it
  asserts the visible labels, the cards' `data-*` numbers and the PUT
  bodies the mock received; a keyboard edit that moves a card keeps its
  focus; a refusal, a 500 and an answer that never comes each say so).
  Mock knobs `/__mock/playlist-audio{,-reset,-set,-delay,-put-delay,-put-status}`
  (a reset also makes a delayed PUT that arrived before it store nothing):
  `/__mock/playlist-audio` returns `{puts: [{id, body, at, done}], last,
  stored}` (arrival / answer on the mock's clock; with `-put-delay` every
  PUT starts after the one before was answered). The drag test holds the
  button down after 20 quick moves and needs the latest position on the
  server BEFORE the release, in fewer than 20 PUTs; it times the
  throttle where it runs, in the page (an `addInitScript` wrapper of
  `window.fetch` records `performance.now()` per PUT …/audio — gloo-net
  calls the global `fetch` with a `Request`), ≥ 40 ms apart (a fetch is
  stamped a little after the gate's decision), never by the mock's
  arrivals (a loaded runner delays them). A handle taken off its centre
  and moved 4 px moves by those 4 px of the log axis, its gain not at
  all (the jump to the pointer was ~12 % and ~1,6 dB). The give-up test
  delays answers 13 / 16 s: given up at 10 s, the late answer counts,
  and a stale one landing over a newer save is followed by a re-send.
  The mock answers PUT 204 and 400 with the server's texts.
- Post-deploy `e2e/post-deploy-playlist-audio.spec.ts` (SNV; not in PP's
  subset), the owner's own path (#278 review round 1): picks a playlist
  that is not decoding (health `transport`) with room for a band, checks
  the panel shows its stored sound (the volume label, one card per band by
  its `data-index` with its numbers, one handle per band) and that opening
  it saved nothing; then "+ Pásmo (zvon)" through the panel (a 1 kHz 0 dB
  peak: a UNITY filter, the RBJ peak at 0 dB has b = a, so its TDF-II
  stage passes every sample; on a playlist with enabled bands it is, as
  for any EQ edit, the 50 ms crossfade into a fresh cascade of the same
  filters) must reach the row at once (generation +1),
  and its "Odstrániť" must bring the row back exactly as stored
  (generation +2); `finally` PUTs the stored sound back if the row
  differs. That unity peak is the only other value a gate may ever write
  on a box: never any audible one.
