---
paths:
  - "sp-ui/**"
  - "e2e/mock-api.mjs"
  - "e2e/settings-*.spec.ts"
  - "e2e/lyrics-follow.spec.ts"
  - "crates/sp-core/src/lyrics_follow.rs"
  - "e2e/player-known-state.spec.ts"
  - "crates/sp-core/src/player_view.rs"
  - "crates/sp-core/src/player_view_tests_status.rs"
  - "e2e/playlist-status.spec.ts"
  - "e2e/player-paused.spec.ts"
  - "e2e/dashboard-selector.spec.ts"
  - "e2e/shell.spec.ts"
  - "e2e/program-bar.spec.ts"
  - "e2e/overview.spec.ts"
  - "crates/sp-core/src/shell*.rs"
  - "crates/sp-core/src/scrub*.rs"
  - "e2e/player-scrub.spec.ts"
---

# sp-ui / e2e mock gotchas

## `sp_core::models::Video` has required (non-`Option`) bool fields — mock
fixtures MUST include them

`cached`, `normalized`, and `gemini_failed` are plain `bool` with **no**
`#[serde(default)]` (unlike `suppress_resolume_en` / `spotify_track_id`,
which do have it). `Option<T>` fields (`song`, `artist`, `duration_ms`) are
fine to omit from JSON — serde special-cases `Option` to default to `None`
when the key is absent — but a missing `bool` key is a hard deserialization
error.

`e2e/mock-api.mjs`'s `videos` fixture array shipped without `normalized` /
`gemini_failed` for a long time — nobody caught it because `VideoList`
(`sp-ui/src/components/video_list.rs`) was written but never actually
rendered by any page (#134 wired it in). The moment ANY component calls
`api::get::<Vec<Video>>("/api/v1/playlists/{id}/videos")`, every fixture in
that array needs every non-`Option<T>` field present or the whole fetch
silently fails to deserialize (no console error surfaces unless the caller
also logs `Err`).

**Before adding a new required (non-`Option`) field to any `sp_core::models`
struct — or before wiring a previously-unused component into a page for the
first time — grep `e2e/mock-api.mjs` for that struct's fixtures and update
them.**

## Vertical faders: 0 at the BOTTOM — drag them with the real mouse at ≥ 1600×1000

`.mixer-fader` is `writing-mode: vertical-rl; direction: rtl`, so value 0 is at
the bottom and 100 at the top; the default Playwright viewport hides the fader
strip, so a real-mouse fader spec runs at ≥ 1600×1000 and drags by fractions of
the slider HEIGHT (e.g. 10 % → 99 % = to 0), never `fill()` (#184 round G2,
`e2e/post-deploy-owner-path.spec.ts`).

## A `spawn_local` poll loop must read page-owned signals with `try_*`

`spawn_local` tasks are NOT tied to the reactive owner: a poll loop keeps
running after navigation, and its next `get()`/`get_untracked()`/`with()` on
the disposed signal panics (`Tried to access a reactive value that has already
been disposed` + `RuntimeError: unreachable` — `resolume_health.rs`, fixed
2026-09-12). `set()` is safe (`try_update` underneath); reads are not. In a
loop that outlives a mount: `if sig.try_get_untracked() != Some(false) { break }`
and `if sig.try_set(v).is_some() { break }`. The frontend spec's nav round-trip
test (7 s wait — the timer fires at 5 s) guards this.

## `<For>` keyed on `id` alone goes STALE after an in-place refresh

`<For each key=|v| v.id children=|v| {...}>` never re-runs `children` for a key
it has already seen — it only adds/removes/moves rows by key. So if the row's
cells capture the item's fields BY VALUE (e.g. `let title = v.song.clone()...`)
and the list is later REPLACED with the same ids but changed data (an in-place
`load()` re-fetch after an edit/PATCH), the row keeps showing the OLD values —
the data persisted, the DOM did not update (`video_list.rs`, #136 T1: the
save→`load()` round-trip left the corrected song/artist invisible until a full
page reload). Fixes, cheapest first: fold the mutable rendered fields into the
key (`key=|v| (v.id, v.song.clone(), v.artist.clone())`) so only the changed
row is recreated; or make the cells reactive (look the item up in the signal by
id inside a `move ||`). `download_queue.rs` dodged this only by accident — its
`<For>` lives inside a `{move || { store.get(); view!{...} }}` block that
rebuilds the whole subtree on every change. **Caveat for the key-on-content
fix:** it is safe only while the list is never mutated DURING an active edit — a
key change mid-typing recreates the `<tr>` and drops input focus. If you add
live/WebSocket refresh to a list with an inline editor, key on identity and make
cells reactive instead. A POLLED read-only list whose rows carry tooltips
keys each row on its whole shown content (#257's audio panel: a pure
`RowView`, `key=|r| format!("{r:?}")`), so a poll that changes nothing in
a row keeps its element and a hovered `<title>` stays up; keep floats out
of such a key (round them to the units drawn: `mark_x`).

## A wide `<table>` inside a fixed-width card paints over the NEXT card and steals its clicks

`.video-list table { width: 100% }` is only a MAX preference — a table cannot
shrink below its columns' min-content width. The songs table (6 columns) is
~445px min, wider than the ~340px `.playlist-card`, and the container had no
scroll boundary, so the table overflowed the card's right edge. Because the
dashboard `.playlist-grid` packs cards side-by-side (3×376px at 1280px), the
overflowing rightmost column landed physically OVER the neighbouring
`.playlist-card` — a later DOM sibling that paints on top — and captured the
pointer, so Playwright reported `<div class="playlist-card">…</div> intercepts
pointer events` and the edit (✎) button was unclickable on any card with a
right-hand neighbour (#136 T1, dev CI run 34812659893). Fix: give the container
a scroll boundary — `.video-list { overflow-x: auto }` — so the wide table is
clipped/scrolled INSIDE its own card instead of overflowing onto siblings.
General rule: any content that can exceed a grid card's width needs its own
`overflow` boundary, or it will steal clicks from the card next to it.

## Root `cargo fmt` / `cargo clippy` do NOT check `sp-ui` or `src-tauri`

Both are excluded from the root `Cargo.toml` workspace (different toolchain
needs — WASM / Tauri bundler). CI's `lint` job runs `cargo fmt --all --
--check` and `cargo clippy --workspace -- -D warnings` from the repo root,
so neither ever touches `sp-ui/` or `src-tauri/`. `build-wasm` only runs
`trunk build --release` — no fmt/clippy step at all for sp-ui.

Consequence: `sp-ui` has accumulated real rustfmt drift across many
pre-existing files (verified 2026-08-06: `cd sp-ui && cargo fmt --all --
--check` fails on 17 files unrelated to any single change — re-check the
count if you're relying on this, it will keep drifting until someone
deliberately reformats the whole crate in its own PR).

**Never run a blanket `cd sp-ui && cargo fmt --all`** — it silently rewrites
every drifted file into your diff. Instead, format-check ONLY the files you
touched: `rustfmt --edition 2024 --check src/components/foo.rs
src/components/bar.rs`. Same idea for clippy — scope to what you changed
(`cargo clippy --target wasm32-unknown-unknown` and grep the output for your
files) rather than treating pre-existing warnings elsewhere as yours to fix.
Never pass `src/components/mod.rs` (or `lib.rs`) to `rustfmt` either, not
even with `--check`: rustfmt follows every `mod` to its file, so the check
reports (and a write rewrites) the whole crate's drift (#257 lane 2). Name
the leaf files you touched; a one-line `mod` addition needs no format run.

## Layout-stable cards: reserve space, never conditionally render a container above other content

A dashboard card is a vertical stack; conditionally rendering (or early-returning
an empty view for) any block that sits ABOVE other content makes everything below
it jump when the block appears/disappears. `karaoke_panel.rs` did exactly this —
it returned `view! {}` when there was no lyric line, so the subtitles block
vanished on every pause and the card jerked up and down (#163). Fix: keep the
container ALWAYS in the DOM with a reserved `min-height` (CSS) sized for its
slots, always render each inner line slot (empty = `\u{00A0}`), and swap only the
text. The #15 preview is the good pattern to copy: `.preview-img` and
`.preview-placeholder` share one `aspect-ratio: 16/9` box so a load/unload never
shifts layout.

## Status badges only where actionable

A per-card status badge that renders the same non-actionable value on every card
(e.g. the genlock `LockBadge` showing '● UNLOCKED — pacing disabled' on all 9
cards while pacing was off — the `genlock_pacing` switch, deleted by #221 lane
3) reads as N errors, not one disabled feature.
Gate it: render nothing when the state is a global no-op (`pacing.enabled ==
false`), show a per-card badge only where it is actionable (Playing/Paused
outputs), and fold the whole-box status into ONE header summary (#164,
`ndi_health.rs::should_show_lock_badge` / `global_summary`).

## Dashboard = one playlist SELECTOR + ONE work area (#165), not a grid of cards

`dashboard.rs` no longer renders `<For each=store.playlists>` of `PlaylistCard`s.
It renders a `PlaylistSelector` (left `.playlist-selector-list` rows on desktop,
a `.playlist-select-mobile` `<select>` on ≤700px — both always in the DOM, CSS
toggles) + a `PlaylistWorkspace` that reuses ONE `PlaylistCard`
(`show_badge=false`) for the selected playlist. Selection state lives in
`store.selected_playlist: RwSignal<Option<i64>>` (+ `selection_pinned`), mirrored
to the URL `?playlist=<id>` and `localStorage` via `components/selection.rs`.
Seeded once in `App()` from the persisted pick, UNPINNED (#266, superseding
#165's "a reload keeps the operator's pick"); the dashboard's auto-follow
`Effect` shows the playlist ON PROGRAM (first by name), else what it shows
(the persisted pick, or the playlist followed last), else the first by name
(`selection::choose_default`), so a page load — a reload too — opens on the
program; only a click (`selection::select`) pins, for the session. See "#266:
the dashboard says in words what plays" below.
The #164 genlock badge belongs ONLY in the selector rows + the header
`GlobalLockBadge` summary — never the work area (`show_badge=false`). The
"Práve hrá" strip (`.now-playing-strip`) is always rendered with a reserved
`min-height` (layout-stable, same discipline as the karaoke panel). Any e2e that
asserts on a specific playlist's card must SELECT it first (click its
`playlist-selector-row`, or a mobile `playlist-select` option), then read the one
`playlist-workspace` card — the old per-card grid locators no longer resolve.

## A helper returning `impl IntoView` from a `&T` borrow fails E0515 inside `<For>`

Edition 2024's `impl Trait` captures ALL in-scope lifetimes, so
`fn row_view(row: &DubRow) -> impl IntoView` returns a view that BORROWS `row`
for the `&DubRow` lifetime. Call it as `{row_view(&row)}` inside a `<For>`
`children=move |row| view!{ … }` closure and rustc rejects it with
`error[E0515]: cannot return value referencing function parameter 'row'` — the
returned `view!` structure holds a reference to the closure's local `row`. It
failed #180's Build WASM job.

Fix: pass the OWNED fields the helper needs instead of a borrow —
`fn row_view(chain_state: String, dub_error: Option<String>) -> impl IntoView`,
called `{row_view(row.chain_state.clone(), row.dub_error.clone())}`. The returned
view is then `'static`. (Alternatively `-> impl IntoView + use<>` to opt out of
lifetime capture, but owned args are clearer.) Same trap for any sp-ui helper
that takes `&SomeRow`/`&str` and returns a view used in a `<For>`/list child.

## #184 round G2 — the strip edits the memory of ITS item's kind (SUPERSEDES G1's active kind)

Round G2 removes the server's global "active kind": `GET /api/v1/mix` returns BOTH
memories `{song, dub}`, and the `LiveMixer` strip reads the object for ITS OWN kind
(its `is_dub` Memo, `dub_row.dub_status == "ready"`) and PATCHes with that `kind`.
Several outputs render different memories at the same time; the UI never derives an
"active" kind. `load` reads `v["dub"|"song"]` by `is_dub.get_untracked()`; the reload
Effect still keys on BOTH `selected_song` AND `is_dub` (a kind flip whose video id is
CONSTANT — the Dashboard's pinned video 1 — must still reload); both deps are Memos so
a position tick never reloads (Rule 1). `send_patch` injects `kind` from `is_dub`.

**Mock — TWO independent memories, no derived kind.** `GET /api/v1/mix` returns
`{song:{vokaly,podklad}, dub:{vokaly,podklad,dabing}, …}`; `PATCH` REQUIRES `kind`
(400 without; `dabing` on `song` → 400) and writes only the named memory (`mixKind()`
/`activeMix()` are DELETED). The UI's `is_dub` / dab-fader visibility still read
`store.now_playing` (the WS channel, `/__mock/now-playing`) + `store.dabing`, so an
E2E that "plays a dub" sets the WS now-playing AND adds the ready dub row — but it no
longer needs `karaoke-now-playing` to match for the mix `kind` (the UI picks the
memory, the server no longer derives one). `/__mock/mix-reset` resets BOTH memories
(song `(1,1,1)`, dub `(0,1,1)`). The Dashboard's item is PINNED to video 1 by the 2 s
WS interval, so a Dashboard kind-flip test flips video 1's readiness (dabing-add /
dabing-reset). The multi-output scenario in `dabing-mixer.spec.ts` opens a Dashboard
(song) page and a Dabing (dub) page at once and proves a song PATCH leaves the dub
strip untouched.

## #184 round G — ONE `LiveMixer` (SUPERSEDES the two-adapter split below)

`components/karaoke_mixer.rs` + `components/dub_mixer.rs` are **DELETED**. There is
ONE adapter `components/live_mixer.rs::LiveMixer(playlist_id)` over the shared
presentational `Mixer` — three independent faders (`mix-vokaly` / `mix-podklad` /
`mix-dabing`) driven by `GET/PATCH /api/v1/mix`. The pure math is
`sp_core::mixer_model` (`MixFaders`, `stream_gains_*`, `presets`,
`apply_preset`, `preset_for_faders`, `fader_availability`) — NOT the old
`song_gains_for_preset`/`ratio_to_faders`/`gains_for_preset`/`mixer_controls`
(all deleted). Which faders are LIVE follows the playing item's stems + dub
readiness (`fader_availability(stems_ready, dub_ready)`): `vokaly` with stems OR a
no-stems dub; `podklad` only with stems (else locked "po separácii"); `dabing`
shown+live only for a READY dub. A song preset PATCHes `{vokaly, podklad}` (dabing
untouched); a dub preset PATCHes all three. `player.rs` renders ONE `<LiveMixer>`
(the old `mixer_controls` + DubMixer/KaraokeMixer selection is gone). The #177
`karaoke-now-playing` state-line id + the round-B in-flight drag guard are kept.
The channel SHAPE (2 vs 3 faders) is Memo-gated inside `LiveMixer` so a position
tick never rebuilds the strip. Read the historical section below only for the
shared `Mixer`/`MixerChannel` presentational contract (still current).

## The modern Mixer component (#181 D2) — ONE presentational widget + thin adapters

The stems (karaoke) AND dub-video controls are ONE component, not two. Do NOT add
a second mixer or restyle a per-domain panel in place (the owner: today's stems
mixer was "hrozne škaredý"; he wants ONE modern mixer everywhere).

- **`components/mixer.rs::Mixer`** is PRESENTATIONAL only: title, a state line
  (`data-testid` via `state_testid`), a `disabled_reason`, a `Vec<ChannelSpec>`
  channel strip, a `Vec<PresetSpec>` preset row (one accent on the active preset),
  and an optional `children` footer slot. When `disabled_reason` is Some+non-empty
  the root gets `mixer-locked`, which dims + `pointer-events:none` the channels and
  presets but **NEVER the footer** (the "Zaradiť do fronty" button must stay
  clickable for an unavailable song). The root class is ONE reactive closure
  (`format!("mixer {extra_class}")` + `mixer-locked`) — do not mix a dynamic
  `class=` with `class:` toggles.
- **`components/mixer_channel.rs::MixerChannel`** is one vertical fader: a ≥44px
  touch target (`writing-mode: vertical-rl; direction: rtl` — Chromium renders it
  vertical; Playwright `.fill("20")` still sets the value regardless of
  orientation), a live value readout, `on:input` updates the gain signal, `on:change`
  commits via `on_change`. **`ChannelSpec.enabled` is a `Signal<bool>`, NOT a plain
  bool** — a plain bool is captured once and would not re-disable the fader when the
  active preset changes (the karaoke `vokál` fader is off only in Plný mix, #186).
  A read-only display channel passes `enabled: Signal::derive(|| false)` + a
  `fixed_note` ("pevné" / "podklad") so the UI is honest about what it does not
  control.
- **The pure preset/fader math lives in `sp_core::mixer_model`, NOT in sp-ui.**
  sp-ui has **no unit-test job** (CI `Test` = `cargo test --workspace`, and sp-ui
  is OUTSIDE the workspace; `test-wasm` is only `cargo check -p sp-core`). So the
  mappings (`MixFaders`, `stream_gains_*`, `presets`, `apply_preset`,
  `preset_for_faders`, `fader_availability`, `fader_display_pct`)
  live in `crates/sp-core/src/mixer_model.rs` (WASM-safe, covered by the workspace
  Test job + the diff-scoped mutation gate) and sp-ui imports them. Preset matching
  allows `PRESET_TOL` (0.01) so it tolerates the UI's integer-percent fader
  rounding.
- **The adapter** (thin, owns the API wiring) is ONE:
  `components/live_mixer.rs::LiveMixer`, rendered by `player.rs` on every page
  (the #184 round G section above). This round's two adapters,
  `karaoke_mixer.rs` (songs) and `dub_mixer.rs` (dub videos), are deleted, and
  so is the dub mixer's Dabing-page-only placement: `LiveMixer` reads the
  playing item's `dub_status` itself.

## One capability = one component on every page (#194)

The app is ONE application and must behave the same on every page. A capability
that appears on more than one page is ONE shared component, rendered identically
everywhere — never a page-local re-implementation. Three playback UIs, three
transport vocabularies, seek-only-on-Live and preview-only-on-Dashboard were the
exact divergence #194 fixed. The owner's rule: "je to jednotna aplikacia a mala
by sa aj spravat jednotne".

**The playback surface is `components/player.rs::Player(playlist_id)`** — the ONE
composition of now-playing (title/artist/state), the on/off-program badge, the
seek bar (`player-seek` + `player-back10`/`player-fwd10`, backed by the pure
`sp_core::seek_model` helpers), transport (`player-prev`/`player-playpause`
toggle/`player-skip`), the mode select (`player-mode`), the click-to-start live
A/V preview slot (`PreviewVideo`, behaviour unchanged), and the mixer slot
(the shared `Mixer` via the karaoke adapter for a song, the dub adapter for a
dub video — chosen from the PLAYING item: the now-playing `video_id` looked up in
`store.dabing`, dub row → `DubMixer`, else `KaraokeMixer`). It is rendered by the
Dashboard card, the Live page and the Dabing page. There is no page-local
now-playing / transport / seek / preview widget — deleting them (not keeping them
beside the shared one) is part of adding the shared one.

**Testid convention: `<component>-<part>`, set INSIDE the shared component,
NEVER injected by the caller.** So every page that shows a capability exposes the
SAME ids. The Player sets all `player-*` ids itself; the preview keeps its own
`preview-*` ids; the mixer adapters keep `karaoke-*` / `dub-*` ids. A test that
asserts on a capability locates it by the shared id and it resolves on every page
that shows it.

**Slovak is the ONE operator-UI language** — labels, buttons, tooltips,
empty/error/loading text. The only exceptions are the fleet genlock vocabulary
(`LOCKED`/`DEGRADED`/`UNLOCKED`/`GENLOCK OFF`) and proper names (OBS, NDI,
Resolume, SongPlayer). Mixed English/Slovak in one surface is a review reject.

**On/off-program is the playlist's WS state** (#225: `state == Playing` =
on program, the scene-aware wire state, #170), the SAME signal as the state
label. It is no longer `store.ndi_health`: that is the 1 Hz poll of the
server's 5 s health sample, and it lagged a cut by up to ~5 s. A dub prepared
on the Dabing playlist plays OFF-program and reads "○ Mimo programu". See "The
Player never claims a state it was not told (#225)" below.

### The shared row / chips / import contracts (#194 round 2)

One song looks and behaves the same on every page because ONE component renders
it. Never re-implement a row, a status marker, or an import field per page.

- **`components/song_row.rs::SongRow`** is the ONE row: a `<div class="song-row"
  data-testid="song-row" data-video-id=…>` with an optional primary play action
  (`data-testid="song-row-play"`, glyph `▶`, disabled via `play_ready=false`,
  same Slovak tooltip everywhere), a `song-row-title` (title — artist), the shared
  `StatusChips`, and a page-supplied actions slot (`children`). Every page passes
  ONLY the chips it has data for and ONLY the actions it needs; the play action is
  omitted where the page has none (the catalog uses "+ Pridať" instead). It is a
  `<div>` flex row, not a `<table>` row — the Dashboard/Live/catalog lists that
  used `<table>` are now `<div class="song-list">` of `SongRow`s.
- **`components/status_chips.rs::StatusChips`** renders a `Vec<ChipView>` as
  `<span class="status-chips" data-testid="status-chips">` with per-chip
  `data-testid` = the kind (`chip-stems`/`chip-text`/`chip-dub`/`chip-file`) and
  class `status-chip chip-<tone>`. A `ChipView` is a `StatusChip` + an optional
  longer `title` tooltip (e.g. the dabing chain folds into the dub chip's tooltip;
  the lyrics source+quality fold into the text chip's tooltip).
- **The label/tone vocabulary is PURE, in `sp_core::status_chip`** (WASM-safe,
  unit-tested, mutation-gated — sp-ui has no unit-test job). sp-ui builds chips
  via `stems_chip` / `text_chip` / `dub_chip` / `file_chip` and renders whatever
  they return. NEVER write a second glyph/word table in sp-ui (the old
  `video_list_stems::stems_glyph` + `karaoke_mixer::state_label` did, and diverged
  — both are deleted).

  | Chip | Wire field(s) | States → Slovak label |
  |---|---|---|
  | `chip-file` | `cached`, `normalized` | normalized→`stiahnuté` · cached→`sťahuje sa` · else→`chýba` |
  | `chip-stems` | `stems_state` (+ opt. queue pos) | ready→`hotové` · processing→`spracúva sa` · queued→`vo fronte (N.)` · unavailable/absent→`nedostupné` · failed→`chyba` |
  | `chip-text` | lyrics `has_lyrics`/`lyrics_reference`/`is_stale` | reference→`★ overený` · stale→`zastaraný` · has-lyrics→`základný` · none→`chýba` |
  | `chip-dub` | dub `chain_state`/`dub_status` | ready→`hotový` · failed→`chyba` · queued→`vo fronte` · none/absent→`—` · mid-chain→`beží` |

  The Dashboard videos payload does NOT carry the lyrics text-state, so
  `video_list` JOINS `GET /api/v1/lyrics/songs?playlist_id=<id>` by `video_id` to
  build its `chip-text` (the same join `live_setlist` already does) — a frontend
  join, no server change. Fold the join into the ONE `videos.set(...)` so the
  `<For>` key can include the text fields (avoids the stale-`<For>` trap).
- **`components/import_box.rs::ImportBox`** is the ONE paste-URL box
  (`data-testid="import-box"` / `import-input` / `import-btn` / `import-status`),
  Slovak ("Pridať" / "Pridávam…" / "Vlož URL videa …"), parameterised only by
  `ImportTarget::{Playlist(id), Dabing}`. Live + Dabing use it identically.

### Two round-2 CI traps (learned #194 r2)

- **Gating the Player mixer slot on `has_content()` removes the
  `karaoke-now-playing` state line when idle.** That line (the #177 contract read
  by `post-deploy.spec.ts`) lives INSIDE the `KaraokeMixer`, which only mounts
  when a song plays. When nothing plays the slot collapses to
  `player-mixer-idle` ("Mixér — nič nehrá") and `karaoke-now-playing` is absent.
  Any spec asserting that line must accept EITHER surface (`.or()` +
  branch on `count()`), because the box is often idle during CI.
- **A Playwright test that DELIBERATELY forces a non-2xx (e.g. `/__mock/fail-mode`
  to 500 to exercise `player-error`) makes the browser log a
  `"Failed to load resource: … 500"` console error.** The shared zero-console
  `afterEach` then fails. Strip that intentional entry from the collected
  messages in the test's `finally` (or add it to that test's allow-list) — it is
  the point of the test, not a bug.
- **`Option::<T>::new()` does not exist** — `Option` has no `new`; seed an
  `RwSignal<Option<T>>` with `None::<T>`. It fails Build WASM (`E0599`).

### Cross-page review checklist (run for every lane that touches `sp-ui`)

Before a `sp-ui` lane is done, the integration review does a CROSS-PAGE pass, not
only a code pass:

1. Screenshots of ALL pages (Dashboard, Live, Lyrics, Dabing, Settings) from the
   mock build (`trunk build` → `node e2e/mock-api.mjs` → Playwright at 1400×1000).
2. Same capability = same component, same place, same testids, same labels, same
   language on every page it appears.
3. No page-local widget for a capability another page already renders (a new
   page-local widget for an existing capability is a design REJECT).
4. Zero console errors on every page.
5. The verdict line: `🏛 Architektúra: <code area> — OK · UI-konzistencia — OK | REWORK`.

## A live data tick must update TEXT ONLY — never re-create a child component (#194)

The owner hit this on the box: a Dabing dub video "len pada a nespusta sa to"
and the mixer faders "sa nedali normalne hybat". Both were the SAME class of
bug — a now-playing POSITION tick (arriving ~2×/s over the WS) re-created a live
child under the operator, tearing down its preview WebSocket and resetting a
mid-drag fader. Two rules prevent it:

### Rule 1 — a slot closure re-runs on every dependency it READS; read only Memos

A `{move || …}` view closure re-runs whenever ANY signal it reads fires — and a
signal fires on EVERY `.set()`, even to an unchanged value. So:

- A **plain closure** derivation (`let has_content = move || store.now_playing.
  get()…`) inlined into a slot closure makes that slot RE-SUBSCRIBE to
  `store.now_playing` and RE-RUN on every position tick → its child is
  re-created twice a second. `player.rs`'s mixer slot did exactly this and the
  faders reset mid-drag.
- Convert every bool/enum derivation a slot closure reads to a **`Memo`**
  (`let has_content = Memo::new(move |_| …)`). A `Memo` only PROPAGATES when its
  value actually changes, so a position tick (which flips nothing) never re-runs
  the slot. The child re-creates ONLY when the identity it keys on changes (the
  mixer keys on `mixer_choice: Memo<Option<DubRow>>` — a by-value `DubMixer`
  MUST re-create when the playing video changes; `KaraokeMixer` takes only
  `playlist_id` and reads now-playing reactively, so it stays mounted and just
  updates its text).
- The **preview** slot is keyed on the constant `playlist_id`, NOT the video id:
  the preview WS/encoder child is per-PLAYLIST and continuous (preview.md), so it
  must survive both position ticks AND song changes; it re-creates only when
  its `preview_view` Memo changes (#266: `Video` / `Start` / `Placeholder`,
  over the `preview_slot` Memo and the intentional `preview_on` signal; a
  pause keeps `Video`, so the running preview is never re-created there).
- A parent that MOUNTS a shared child from a signal (`pages/dabing.rs` mounts
  `<Player playlist_id=id>` from `dabing_pid`) must (a) only `.set()` that signal
  when the value CHANGES (`if sig.get_untracked() != new { sig.set(new) }` — a
  poll that re-sets an unchanged id every tick re-creates the whole child), AND
  (b) mount through a `Memo<Option<i64>>` so an accidental same-value fire from
  anywhere still can't re-create it.

### Rule 2 — every draggable control needs a pointer DRAG GATE

A live value binding (`prop:value=move || live()`) FIGHTS a drag: a tick
re-applies the live value and snaps the thumb / fader back under the finger. Gate
it with a `dragging` signal:

- `dragging: RwSignal<bool>` set on `on:pointerdown`/`on:touchstart`, cleared on
  `on:pointerup`/`on:touchend`/`on:pointercancel` AND `on:change`.
- `prop:value` (and the readout) read a PURE gate helper —
  `seek_model::seek_display_ms(dragging, dragged, live)` /
  `mixer_model::fader_display_pct(dragging, dragged, live)` (`if dragging {
  dragged } else { live }`) — so while dragging the DRAGGED value wins and no
  live update (a store `Effect`, a re-load) can overwrite it.
- `on:input` while dragging updates ONLY the local dragged signal (never the
  shared `gain`/position — that's what an external sync would fight); commit
  EXACTLY ONCE on release via `on:change` (which sets the shared signal + fires
  the single POST/PATCH). The pure helpers live in `sp_core` (unit-tested +
  mutation-gated — sp-ui has no unit-test job).
- **`on:change` MUST commit the DRAG SIGNAL, never `event_target_value` (the
  DOM).** A real browser fires `pointerup` (which clears `dragging`) BEFORE
  `change` on a slider release, so by the time `change` runs, `prop:value` has
  already re-applied the live value and SNAPPED the DOM back — reading the DOM
  there commits the live position / pre-drag gain, silently losing the drag.
  Read the pending drag signal (`seek_drag_ms.get_untracked()` /
  `drag_pct.get_untracked()`) instead; make `on:input` record it on EVERY input
  (drag and keyboard) so the same commit path serves both. **An e2e that
  dispatches `change` while still "dragging" will pass on broken code** — the
  drag specs MUST dispatch `pointerup` → `change` in that (real) order.
- Clear `dragging` on `pointerup`/`touchend`/`pointercancel` (a no-move click
  fires no `change`, so the release handlers are the only reliable un-stick), and
  read a page-owned signal in any `spawn_local` follow-up with `try_get_untracked`
  (a plain read after navigation panics).
- The pointer/touch pair can't share ONE closure — `on:pointerdown` gets a
  `PointerEvent`, `on:touchstart` a `TouchEvent`, so a single `move |_|` closure
  would fix its param type on first use and fail the second. Inline a separate
  closure per event (they capture only `Copy` signals, so this is cheap).

### Rule 3 — a real-user interaction spec MUST run with the mock TICKING

The suite stayed green while the app felt broken because the mock never advanced
now-playing DURING a drag/preview. Any spec that asserts an interaction
(drag/seek/preview persistence) must turn on the mock's 500 ms position tick
(`POST /__mock/tick {enabled, items:[{playlist_id, video_id, duration_ms,
state:"Playing"}]}`) and turn it OFF in `afterEach` (it is global in-memory
state; a single worker runs files serially, so a leaked ON breaks later specs).
The preview WS only opens under branded `chrome` (bundled Chromium lacks
H.264/AAC → the MSE shim's `addSourceBuffer` throws and `_openWs` is skipped), so
the WS-opened-once/never-closed proof lives in `preview.spec.ts` (the `chrome`
project); `player-liveness.spec.ts` (chromium) proves element-IDENTITY stability
(`elementHandle().isConnected`) + the drag gates, which are codec-independent.

## The final #194 shared component set (round 3c) — this IS the reality

The whole-app unification (#194) is complete. Every capability that appears on
more than one page is ONE shared component; there are no page-local
re-implementations left. The removed components (`now_playing_card.rs`,
`playback_controls.rs`, `import_url_box.rs`, `video_list_stems`'s glyph table,
`karaoke_control.rs`, `obs_status.rs`, `resolume_health.rs`, `lan_address.rs`,
`playlist_selector.rs`, `karaoke_panel.rs`, `lyrics_scroller.rs`) are GONE — do
not re-create any of them beside the shared one.

| Capability | Shared component | Testid(s) |
|---|---|---|
| playback surface | `player.rs::Player(playlist_id)` | `player`, `player-*`, nests preview `preview-*` + mixer `karaoke-*`/`dub-*` + lyrics `lyrics-view` |
| one song row | `song_row.rs::SongRow` | `song-row`, `song-row-title`, `song-row-play` |
| status vocabulary | `status_chips.rs::StatusChips` (pure `sp_core::status_chip`) | `status-chips`, `chip-file`/`chip-stems`/`chip-text`/`chip-dub` |
| paste-URL import | `import_box.rs::ImportBox(ImportTarget)` | `import-box`, `import-input`, `import-btn`, `import-status` |
| status strip (every page) | `health_bar.rs::HealthBar` (pure `sp_core::health`) | `health-ws`/`health-obs`/`health-genlock`/`health-resolume`/`health-tools`/`health-lan`/`health-node`/`health-paid-ai`/`health-environment`/`health-version` (nests `version`; #229 item C: the node and the paid-AI chip read `/api/v1/status` once per load; #233: the red `health-environment` polls `/api/v1/environment` every 10 s, `prod-environment.md`; #257: `health-audio` right after WS, the whole audio chain, a button whose click opens `audio-faults-panel` under the bar, `audio-faults.md`; #259: `health-wall` after the Resolume segment, `data-wall` on the bar, polls `/api/v1/wall` every 5 s, `wall.md`) |
| loading / empty / error | `state_block.rs::StateBlock{Loading,Empty,Error}` | `state-loading`/`state-empty`/`state-error` |
| playlist chooser (every page) | `playlist_picker.rs::PlaylistPicker(kinds?)` | `playlist-picker`, `playlist-picker-item`, `playlist-picker-select`, `playlist-picker-list` |
| lyrics surface | `lyrics_view.rs::LyricsView(playlist_id?, video_id?)` | `lyrics-view` |
| one poll helper | `store::poll_into` / `store::poll_value` | — |

### `PlaylistPicker` — one chooser + one selection state (#194 r3c)

`playlist_picker.rs::PlaylistPicker` is the ONE playlist chooser, on Dashboard,
Live and Lyrics. Selection lives in `store.selected_playlist` (+ the
`components/selection.rs` helpers). An optional `kinds: Vec<String>` prop
restricts the list by playlist `kind` — Live passes `["custom"]` so only the
live-kind playlist shows and is pre-selected THROUGH the picker (via
`selection::selection_or_first_of_kind` — never a hardcoded `name == "ytlive"`
lookup). The CSS class names stay `playlist-selector-*` (so the historical
`.playlist-selector-row .lock-badge` style + a couple of class-based post-deploy
locators keep resolving) while the testids are `playlist-picker*`. Both `<For>`
(desktop list + mobile `<select>`) read ONLY `store.playlists` (#170: a
position tick never re-orders the rows). #266: each row (and `<option>`)
says its playlist's state in WORDS through a per-row `Memo`
(`selection::playlist_status`, testid `playlist-picker-status` +
`data-status`) — never a ▶ / ⏸ glyph; see the #266 section below.

### `LyricsView` — ONE tappable lyrics surface everywhere (#194 r3c)

`lyrics_view.rs::LyricsView` replaces BOTH `karaoke_panel.rs` (the Dashboard's
4-line preview) AND `lyrics_scroller.rs` (the Live tappable list) with a SINGLE
scrollable, tappable line list — one surface on every page (the "jednotná
aplikácia" rule; a compact-vs-scroll `mode` split would itself be the per-page
inconsistency the ticket fixes, and the Live tap-to-seek must not be lost —
`tests/live-mobile.spec.ts` pins it).

- It renders the song's `LyricsTrack` (from `api::get_video_lyrics`) as `<li>`
  `.lyr-line` buttons; the CURRENT line is highlighted by a `Memo` of the live
  position (the pure `sp_core::lyrics::LyricsTrack::current_line_index` = last
  line whose `start_ms <= pos`, held through gaps — RED→GREEN + mutation-gated);
  tapping a line seeks. Empty / no-track → the shared `StateBlock` (`Žiadny
  text`). Root class `.lyrics-view-scroll`, `data-testid="lyrics-view"`.
- Inputs: `playlist_id` (the Player passes it — the current video + seek target
  come from `store.now_playing[playlist_id]`) OR `video_id` (the Lyrics details
  view passes it explicitly; the seek target is whichever playlist plays it).
- Reactivity: `effective_vid` is a `Memo` so the fetch Effect re-runs only when
  the video changes (never per tick); the `<ol>` is built inside a closure that
  reads only `track` (rebuilt on a song change, never on a tick); a position tick
  flips only the highlighted `<li>` class. The `lyrics-view` root is stable.
- Rendered in the `Player`'s lyrics slot (`.player-lyrics`) on Dashboard, Live and
  Dabing (a dub's subtitles are just its `LyricsTrack`), and in the Lyrics details
  view.

#### LyricsView auto-follows the active line — panel-only scroll (#184 round F)

The owner had to scroll by hand to find the spoken line, because the 260 px
scroller was never scrolled. `LyricsView` now keeps the active line in the middle
of ITS OWN scroller:

- An `Effect` on the `current_idx` Memo (plus a `follow_resume` bump, plus
  `list_ref.track()` on a `NodeRef<Ol>` of the `<ol>`) finds the line by position (`.lyrics-list > li:nth-child(idx+1)`, never by the
  `lyr-current` class, which may not have re-rendered yet). It computes the line's
  content-coordinate top from the two `getBoundingClientRect`s plus
  `scrollTop − clientTop`, and calls `scroll_to_with_scroll_to_options`
  (`ScrollBehavior::Instant`) with the pure `sp_core::lyrics_follow::
  centered_scroll_top` (clamped). A sub-pixel move is skipped (`needs_scroll`).
  **Instant, never Smooth:** a smooth animation still in flight kept running after
  the operator's own wheel and overrode it (CI run 35857770291: 543 → 578 px after
  a −300 wheel). **Measured in `request_animation_frame`:** the Effect can run
  before the `<li>`s are laid out even with the tracked `NodeRef<Ol>` (same run: a
  paused track never showed its line); the index + pause are re-read in the frame
  (`try_get_untracked` / `try_get_value`) so a newer state wins.
  **Why the `NodeRef<Ol>` is tracked:** in reactive_graph a re-subscribed
  subscriber goes to the BACK of the list. So on a (re)fetch the Memo can wake the
  follow Effect BEFORE the render effect has built the `<ol>`, and the
  `nth-child` lookup misses. A paused track produces no later line change, so
  without the tracked list ref it would never follow.
- **NEVER `scroll_into_view`.** It scrolls every scrollable ancestor including the
  window, so the phone Naživo page would jump.
- `wheel` / `touchstart` / `pointerdown` on the scroller pause follow for
  `FOLLOW_PAUSE_MS` (5 s, `follow_paused`; the timestamp is a `StoredValue`, read
  only at follow time). Each gesture arms a `set_timeout`; only the newest
  gesture's timer (a `pause_gen` match) ends the pause. It clears `paused_at`
  itself, because a coarsened `performance.now()` can read a hair under 5000 ms,
  and then bumps `follow_resume`, so the panel catches up even when the line did
  not change meanwhile. The timer reads with `try_*`
  because it can outlive the view.
- The pure rules live in `sp_core::lyrics_follow` (workspace-tested and
  mutation-gated; sp-ui has no unit-test job). The clock is `player::now_ms`
  (`pub(crate)`, the `web-sys` `Performance` clock). The web-sys features are
  `Element`, `HtmlElement`, `ScrollToOptions`, `ScrollBehavior`, `DomRect`,
  `DomRectReadOnly`.
- Proof: `e2e/lyrics-follow.spec.ts` (chromium). The mock `/__mock/lyrics-mode`
  `"long"` serves a 100-line track (one line every 2 s). The Dabing Player's tick
  (`step_ms: 2000`) advances one line per 500 ms tick. The spec asserts that the
  `.lyr-current` rect is inside the scroller rect and that `window.scrollY` does not
  change. A real `page.mouse.wheel` holds `scrollTop` for about 3.5 s, and follow
  resumes after 5 s. Reset `lyrics-mode` to `track` in `afterEach`.

#### LyricsView is a 4-way fetch state, and 204 = empty NOT error (#198 items 3 + 9)

`lyrics_view.rs` holds `RwSignal<LyricsState>` = `Empty | Loading | Loaded(track)
| Error(String)`, NOT `Option<LyricsTrack>`. Loading + error render the shared
`StateBlock{Loading,Error}` (`state-loading` / `state-error`); only a genuinely-
empty case (no effective video, no lines, or a 204) keeps the lyrics-surface
`lyrics-empty` testid. The old `Option<LyricsTrack>` folded loading, a failed
fetch and no-lyrics all into `lyrics-empty`, hiding real failures. `current_idx`
reads the track via `state.with(|s| …)` by reference so a position tick still
flips only the highlighted `<li>`, never rebuilds the `<ol>`.

**`api::get_video_lyrics` returns `Result<Option<LyricsTrack>, String>`, and 204
is special-cased to `Ok(None)`.** The server replies **204 No Content** for a
video with no lyrics. The generic `api::get::<T>()` calls `resp.json::<T>()` on
that EMPTY body → a serde error → `Err`, which now renders the ERROR block. So a
status that needs distinct handling (204) must NOT go through `api::get()` — do
the `Request` manually and branch on `resp.status()`. Mock: `/__mock/lyrics-mode`
(`track`/`empty`(204)/`error`(500)/`slow`) drives `/api/v1/videos/:id/lyrics`;
reset it to `track` in each spec's `afterEach` (global state), and strip the
deliberate 500's `Failed to load resource` console entry in the error test.

#### The slovak-only gate is a DENYLIST, positive gate deferred (#198 item 4)

`slovak-only.spec.ts` is an exact-match denylist (`BANNED`/`BANNED_NAV`/
`BANNED_PLACEHOLDERS`). A stronger POSITIVE gate ("fail any pure-ASCII chrome
word not in a product-name allowlist") was deferred: the Slovak-without-diacritics
allowlist (skladby, skladba, Interpret, adresa, osoba, Dabing, dabingu, Mix,
Stemy, stemov, …) cannot be bounded ≤30 or verified complete by static source
extraction, which can't separate rendered chrome from
comments / CSS / testids / format fragments, so a positive gate would false-
positive and red CI. New denylist entries must be verified ABSENT from the view
code first (grep the string literal, exclude comment/class/testid lines).

### One operator language: Slovak (the `slovak-only.spec.ts` gate, #194 r3c)

`e2e/slovak-only.spec.ts` asserts that NONE of the audit's English UI-chrome
strings appears as EXACT visible text inside `main.content` on all five pages
(the navbar tabs + the HealthBar sit outside `main.content` and carry only the
allowed product/technical names — OBS/NDI/Resolume/SongPlayer/WS/LAN + the
genlock LOCKED/DEGRADED/UNLOCKED/GENLOCK OFF vocabulary). Exact-text matching
keeps song titles / playlist names (data that merely CONTAINS an English word)
from tripping it. When you add a new UI string, it is Slovak, or the gate fails.

## Navigation tabs are part of the Slovak-only surface (#194 round-3c review)
The `nav.navbar` buttons read `Prehľad · Naživo · Texty · Dabing · Nastavenia` and
carry `data-testid="nav-dashboard|nav-live|nav-lyrics|nav-dabing|nav-settings"`.
Specs click tabs by testid, never by text; `e2e/slovak-only.spec.ts` scans the
tabs too (`BANNED_NAV`). Only product/technical names (OBS, NDI, Resolume,
SongPlayer, WS, LAN, the genlock words) stay English anywhere in the chrome.

## #200 — the drag gate commits on RELEASE; every drag control needs a REAL-pointer spec

The #194 hotfix committed a drag only in `on:change`. In a real browser
`pointerup` fires BEFORE `change`; the gate then re-applied the live
`prop:value`, and Chrome SUPPRESSED `change` (value "unchanged" at commit time)
— so a real mouse drag on the seek bar / dub fader never posted anything and the
thumb snapped back (owner: "posúvať pozíciu sa nedá", reported repeatedly).
The specs used `fill()` + synthetic `dispatchEvent('pointerup')`/`('change')`,
which ALWAYS deliver `change`, so they were green on broken code.

Rules now:
- Commit on `pointerup`/`touchend` from the PENDING drag signal
  (`drag_pct`; the seek bar's is `Seek::held`, #380 below), with a value-dedup (`committed: Option<T>`)
  so `change` (the keyboard path) never double-commits. `pointercancel` only
  clears the flag.
- Every draggable control ships a `page.mouse.down/move/up` spec
  (`e2e/player-mouse.spec.ts` pattern: exactly ONE POST/PATCH per release, the
  control stays where released). A synthetic-event spec is a supplement, never
  the proof. The post-deploy suite drives the Dabing Player with the real mouse
  on the box (`e2e/post-deploy-dabing.spec.ts`).
- The preview inside the shared Player must not inherit the playlist-card
  `max-width: 320px` (`.player-preview … { max-width: none }`).

## Off-program pipelines: the Player label is NOT proof of playback (post-deploy specs)

A box spec must prove playback by the BACKEND effect (`/api/v1/ndi/health`
`frames_submitted_last_5s > 0` for the playlist), never by the toggle text —
`e2e/post-deploy-dabing.spec.ts` is the pattern. (Historically the toggle text
was ALSO unreliable off program — the #201 fix below made the label honest, but
frames-on-the-output stays the ground truth for "is it decoding".)

## Transport vs program: the toggle follows the pipeline, the badge follows the program (#201, #225)

Two orthogonal facts, two sources — never conflate them:

- **The play/pause toggle (`player-playpause`) reads `NowPlayingInfo.transport`**
  (`transport == Playing` → `⏸ Pauza`, else `▶ Prehrať`). `transport` is the
  pipeline's OWN decoding state, INDEPENDENT of program. So a dub prepared OFF
  program on the Dabing page (scene-aware `state` = `WaitingForScene`) reads
  `⏸ Pauza` while it decodes, and a click posts `/pause`. #266: the preview
  follows the transport too (`player_view::preview_slot`: offered only while
  `transport == Playing` with a song; it read `state` until a paused playlist
  off program offered a preview that stayed black).
- **The on/off-program badge (`player-program-badge`) reads the WS `state`**
  (#225; `Playing` = the wall shows this output) → `● Na programe` /
  `○ Mimo programu`, and `◌ —` until the state is known. NEVER derive the
  on/off-program fact from `transport`. (#201 read `store.ndi_health` here,
  which lagged a cut by up to ~5 s.) #229: while the health row names a
  pending retry of failed opens and the pipeline is not told it decodes
  (the label's own predicate, `player_view::waits_for_retry`), the badge is
  `● Na programe — čaká na ďalší pokus` (`player_program_badge`, `on` style),
  read from the 1 Hz health poll, so it lags a wait's start and end by up
  to ~1 s, and only for a retry that belongs to SP-program's source
  (`OpenFailures::retry_on_program`, ROZHODNUTÉ 6029773698): a ▶ off
  program that waits keeps `○ Mimo programu`. `open-failures.md` has the
  details.

Server: `ServerMsg::PlaybackStateChanged` carries `transport: TransportState`
(`#[serde(default)]` = `Idle`), filled by the engine from the RAW `PlayState` via
the pure `playback/transport_state.rs::transport_from_play_state`
(`Playing`→Playing, `WaitingForScene`→Paused, `Idle`→Idle);
`play_state_to_ws`/`WsPlaybackState` are UNCHANGED (the #170 scene-aware
contract + its E2E keep working).

**Round 2 (#201) closed the on-connect-replay limit — the replay now carries the
RAW transport, so a reload / late-socket / second-tab dashboard reads the honest
label immediately (round 1 replayed the scene-reconciled `Paused` label until the
next live message).** `PipelineHealthSnapshot` gained an additive `transport:
TransportState` field (`#[serde(default)]` = `Idle`, also on `GET
/api/v1/ndi/health`), set in `handle_health_snapshot` from the pipeline's RAW
`reported_state` via the pure sibling `playback/ndi_health_transport.rs::
transport_from_reported` (`Playing`→Playing, `Paused`→Paused,
`WaitingForScene`→Paused, `Idle`→Idle — `ndi_health.rs` is at the 1000-line cap,
so ONE assignment there + everything else in the sibling). The fresh-connect
replay read `s.transport` directly (#225 replaced that builder: the replay now
re-sends what the engine last broadcast, `.claude/rules/dashboard-ws.md`, which
carries the same raw transport); the old `transport_from_label` second mapping
was DELETED (one source of truth). Note
`state` stays scene-reconciled (`WaitingForScene` off program) while `transport`
carries `Playing` — the two diverge for an off-program decoding pipeline, which
is the whole point.

Mock: a tick item carries `transport` (defaults to `Playing` when `state ==
"Playing"`, else `Paused`); an off-program decoding item is
`{state:"WaitingForScene", transport:"Playing"}`. The playlist-1 WS-open
broadcast carries `transport:"Playing"` so the Dashboard toggle reads `⏸ Pauza`.
The ndiHealth fixture rows and the on-connect replay (#225: `sendReplay`, every
playlist's state on every (re)connect, the tick items' `state`+`transport`+song
among them) both carry `transport`, so a page reload while an off-program dub
decodes reads
`⏸ Pauza` with NO live message. `e2e/player-transport.spec.ts` pins the live
cases AND the reload case; `e2e/post-deploy-dabing.spec.ts` proves the reload on
the box. A NEW required field on the WS message must be reflected in every mock
`PlaybackStateChanged` a spec relies on.


## The Player never claims a state it was not told (#225)

Right after a page load the Player showed "Nič nehrá" / "Mixér — nič nehrá"
(and "Nehrá") for a playlist that plays, until its first NowPlaying arrived:
`None` (not told yet) rendered exactly like "nothing plays". Now:

- **The store knows what it was told.** `NowPlayingInfo.state_known` is set by
  a `PlaybackStateChanged` (an entry a `NowPlaying` created keeps it `false`).
  The server's on-connect replay sends EVERY playlist's state (a playing one's
  NowPlaying first, an idle one an explicit `Idle`, `dashboard-ws.md`), so a
  playlist is known as soon as the replay lands.
- **The rules are pure, in `sp_core::player_view`** (workspace-tested +
  mutation-gated; sp-ui has no unit tests):
  - `now_playing_view(state_known, has_song, transport)` → `Song` |
    `Idle` (told, and not decoding) | `Pending` (not told yet, OR the transport
    plays and the song has not arrived: a live ▶ before `Started`);
  - `player_title(view, song, artist)` → "Song — Artist" / "Načítavam…" /
    "Nič nehrá"; a song without a name is "Bez názvu", never "Nič nehrá";
  - `state_label(state_known, state, transport)` → "—" until known, else the
    #201/#221 labels;
  - `program_badge(state_known, state)` → `◌ —` until known, else
    `state == Playing` → `● Na programe` / `○ Mimo programu`. The badge and the
    label read the SAME WS state, so a cut flips both in one render. The
    Player calls it through `player_program_badge` (#229: the retry badge,
    beside `player_state_label`'s retry label).
- **The mixer slot** matches the view `Memo` (Rule 1): `Song` → the
  `LiveMixer`, `Idle` → `player-mixer-idle` "Mixér — nič nehrá", `Pending` →
  `player-mixer-pending` "Mixér — načítavam…" (the idle line's CSS box, so the
  slot keeps its height).
- **Specs:** `e2e/player-known-state.spec.ts`. A MutationObserver installed by
  `page.addInitScript` records every distinct Player read-out from the FIRST DOM
  change, so a false "nič nehrá" that lasted one render is caught, not only
  what an `expect` happens to poll. Mock knob `POST /__mock/ws-replay
  {delay_ms, now_playing_delay_ms}` (reset with `{}` in `beforeEach`/
  `afterEach`): hold the whole replay back, or send a playing playlist's song
  AFTER its state. The badge test times the label's and the badge's flips
  in-page (`performance.now()`, |Δ| < 100 ms) and each flip within 1 s.
- **Box specs: "a song arrived" = the title is neither "Nič nehrá" nor
  "Načítavam…"** (`post-deploy.spec.ts` `NOT_A_SONG`). `not.toHaveText("Nič
  nehrá")` alone passes on the placeholder right after `page.goto`.
- **What a socket told dies with it** (review round 2, `dashboard-ws.md`):
  `ws.rs` calls `store.forget_now_playing()` when a socket opens and when it
  closes; a live `PlaybackStateChanged` `Idle` replaces the entry (no song).
  The replay lands message by message (a song before its state), so nothing
  may decide on a half-told store (review round 3): the Dashboard's
  auto-select (`pages/dashboard.rs`) keeps a valid selection until every
  listed playlist's state is known (`selection::states_known`), and the
  Player's preview Effect turns the preview off only once the playlist is
  told to play nothing (#266: `PreviewSlot::ends_preview`, `Idle` only; it
  was `state_known && !is_decoding`), so a running preview is re-created by
  itself after a reconnect. Review round 4: the toggle and the mode select
  claim nothing until known either — a disabled "⏯" and a disabled "—"
  (`sp_core::player_view::{play_pause, mode_value}`; Playwright's click and
  `selectOption` wait for enabled). Mock:
  `/__mock/ws-replay {no_song: […]}` + `/__mock/ws-drop`; live messages queue
  behind a socket's replay (`sendLive`), as on the server.
- **Mock E2E against the old dist proves the RED** (the "Running the mock E2E
  locally" section below): the new spec failed for the right reasons, and the
  rest of the chromium suite passed with the new mock replay (201 passed, 1
  failed: `frontend.spec.ts`'s version label, the downloaded dist's older
  version).
- **Assert a transient read-out from the recorded log, not by polling it.**
  Playwright's `expect` polls at 100 / 250 / 500 / 1000 ms, so a window of
  ~1-2 s can close between two polls. The specs read the MutationObserver
  log for the in-between state (`seen.some(r => r.state === "Hrá" &&
  r.title === "Načítavam…" && r.mixerPending)`) and widen the window with the
  knob (3 s); `/__mock/ws-replay` also holds the mock's 2 s playlist-1 song
  interval, so the knob alone sets the window.

- **`selection::states_known(&[], np)` is TRUE** (`all()` over no
  playlist). `store.playlists` starts empty until the App's load lands (and
  stays empty when it fails), so a page that decides "nothing plays" from
  it claims that before it was told anything (#265 review round 2). Gate
  on a list that is `Option` until read (`/blok` reads `/api/v1/playlists`
  itself, `None` until it lands), and prove it in a spec that holds BOTH
  the list (`page.route` delay) and the WS replay, with the
  MutationObserver recorder set to `attributeOldValue: true` (two writes in
  one task coalesce into one callback).

## The Player mixer slot renders from `mixer_controls`, and `store.dabing` is app-wide (#184)

The mixer slot in `player.rs` no longer does an either/or `match` on the dub row.
It computes `sp_core::mixer_model::mixer_controls(dub_status, stem_status)` from
the playing item's `DubRow` (looked up in `store.dabing`) and renders
`<DubMixer>` and/or `<KaraokeMixer>`:

- `show_dub = controls.dub` (any dub row that isn't `none`/absent).
- `show_karaoke = controls.karaoke || !controls.dub` — a NON-dub song always
  keeps the karaoke default (KaraokeMixer self-locks with no stems); a dub video
  shows karaoke only when stems-capable.

Two gotchas that bit #184:
- **`store.dabing` is now filled by an App-level poll** (`app.rs`, next to the
  playlists load), NOT the Dabing page. That is what makes the dub mixer appear
  on the Dashboard/Live for a playing dub video without a `/dabing` visit. The
  Dabing page reads `store.dabing` + `store.dabing_playlist_id`; do not re-add a
  page-local poll.
- **`mixer_controls`' stems-capable set includes `"done"`**, because `player.rs`
  feeds the raw `DubRow.stem_status` column (`done`/`failed`/`unsupported`/null),
  NOT the `stems_state` wire vocabulary — see `.claude/rules/dabing.md`. A mock
  that feeds a wire string (`"ready"`) hides this; the box carries `"done"`.

## The seek bar holds the committed target until the live position catches up (#184)

After a seek COMMIT the WS now-playing position is still the PRE-seek position
for ~2-3 s until the pipeline's post-seek fast-forward delivers a frame near the
target, so a display that reads the raw live position snaps the seek bar BACK to
the stale position and then forward (the owner's "skocil spat a potom na
miesto"). The fix is a pending-target DISPLAY HOLD:

- The pure rule is `sp_core::seek_model::seek_display_ms(dragging, dragged, live,
  pending: Option<PendingSeek{target_ms, committed_at_ms}>, now_ms)` (workspace-
  tested + mutation-gated — sp-ui has no unit-test job). While a pending seek
  exists AND `live < target − SEEK_CATCH_UP_MS` (1500) AND `now − committed_at <
  SEEK_HOLD_MS` (5000) it returns the TARGET; otherwise `live`. Dragging still
  wins over everything. Both boundaries are exclusive (`live == target − 1500` →
  live; `now − committed_at == 5000` → live).
- `seek_bar.rs` (#380): `Seek::pending` set in `Seek::send` with `now_ms()`,
  read by `Seek::shown` (the bar, the readout, the bubble), and cleared by an
  Effect on the live position that applies the SAME pure rule; a song change
  abandons it outright (its target belongs to the previous song). The
  Effect reads `pending` UNTRACKED so neither the commit nor its own clear
  re-triggers it.
- **Clock without a new dependency:** `now_ms()` reads the already-present
  `web-sys` `Performance` monotonic clock (`window().performance().now()` — the
  `Performance` feature is enabled on web-sys). sp-ui has NO `js-sys` dep — never
  reach for `js_sys::Date`; use the existing `web-sys` clock.
- The mock proof is `e2e/player-seek-display.spec.ts` (chromium): the
  `/__mock/tick` `seek_hold_ms` knob keeps the tick position STALE for N ms after
  a seek POST, then jumps to the target; a real `page.mouse` drag asserts the
  displayed value never drops below the target during the hold, then follows
  live. The box proof is in `post-deploy-preview.spec.ts` (see `preview.md`).

## #380 scrubbing: the seek row, its pictures, the Player's keys

The seek row left `player.rs`: `components/seek_bar.rs` (`Seek` = the state and
every way to seek, `SeekRow` = the view, `Seek::listen` = the keys) and
`components/scrub_picture.rs`. The rules are pure, in `sp_core::scrub`.

- **One seek per gesture.** A drag sends its last place at the release. ±10 s
  and the arrow keys add up from the place SHOWN (from the live one a second
  quick press was lost) and go out together 250 ms after the last press. So a
  held arrow never sends a row of seeks. A new way to move goes through
  `Seek::nudge` / `Seek::send`.
- **The pointer is read by us** (`knob_hold`, `pointer_ms`, pointer capture);
  the range's own drag is off (`preventDefault` on `mousedown` / `touchstart`),
  because not every browser's range jumps to a tap. `input` / `change` are left
  for the range's own keys, assistive technology and `fill()`, and settle like
  a step. A press on the knob moves nothing and
  sends nothing. `KNOB_PX` = `--knob` in `style.css`: change both.
- **A song change ends the drag** (`drop_hold`): its place was the last song's.
- **The pictures:** `<img>`s of `GET /api/v1/videos/{id}/scrub/{strip}`
  (`presentations.md`), asked for only while the bar is held, one at a time, the
  one under the finger first (`next_strip`). One that does not come (204, 5xx)
  ends the asking until the bar is held again; the time alone stays.
- **The paused picture** (`Seek::picture`): after a seek made on THIS page while
  paused, over the preview's box; gone at play, at a song change and when the
  position is no longer that place (another page sought on). An `<img>` only:
  nothing reaches the pipeline or the program.
- **Left while something is on its way** (the review): an `<img>` with a
  `load` handler drops its `src` in `on_cleanup`, or the late event calls a
  dropped closure; a task's end writes a signal with `try_set`, never
  `Callback::run`, which panics once its page is gone. Only a `pageerror`
  listener sees either.
- **Keys:** one `keydown` listener on the window, there as long as the Player.
  It wins over a focused button (a tile just tapped would start over by its own
  Space; Enter still presses), and gives way with no song in the Player, to a
  modifier, a field (`input` except `.player-seek`, `textarea`, `select`,
  `contenteditable`), a `.pres-menu` item and an open dialog. A new overlay that takes keys is a `<dialog>` or carries
  `role="dialog"`. Firefox clicks a button at Space's KEYUP, so that is
  cancelled too.
- **Space never cuts:** `CutButton` cancels its keyup on every page. Enter cuts.
- `e2e/player-scrub.spec.ts`: mouse, touch (CDP `Input.dispatchTouchEvent`) and
  keys with the mock ticking. Mock: numbered strips, `/__mock/scrub {delay_ms,
  none}`, `GET /__mock/scrub` = the asks. A tick that moves a paused item BACK
  right after a seek back reads as a stale report for 5 s (the #184 hold): move
  it below the old place.

## Running the mock E2E locally for a JS-only sp-ui change (no trunk build)

`sp-ui/*.js` shims (e.g. `preview_player.js`) are bundled by trunk into
`dist/snippets/sp-ui-<hash>/<name>.js`, referenced from `dist/index.html` by a
`modulepreload` link WITH an `integrity="sha384-…"`. To exercise a changed shim
without compiling: `gh run download <latest green dev CI run> -n dist -D dist`,
copy the new shim over the snippet, and recompute that link's sha384 (a stale
SRI blocks the module). The wasm is unchanged, so only JS-side behaviour is
proven; `frontend.spec.ts`'s version-label test fails when the dist's version
differs from `VERSION` (expected — CI rebuilds dist). A pure helper exported
from a shim can be imported node-side in a spec (`import { f } from
"../sp-ui/preview_player.js"`); the class touches browser globals only inside
methods. The mock hardcodes port 8920 — if another session's stale mock holds
it, run a port-substituted scratch copy with a config override of `baseURL`.
The copy must sit IN `e2e/` (e.g. `e2e/mock-api-8933.mjs`, deleted before the
commit): the mock reads `../VERSION` and `fixtures/` relative to its own
`__dirname`. A spec that only reads the mock's API (`request` fixture, no
`page`, e.g. `max-gate.spec.ts`) needs no `dist/` at all (#251 step 2).
In a fresh worktree run `cd e2e && npm ci && npx playwright install chromium`
first (the cached browser build may not match the lockfile's Playwright). Stop
the scratch mock by PID (`ss -ltnp | grep :<port>`), never `pkill -f <name>` —
the pattern also matches the invoking shell's own command line and kills it.
To prove a JS test really guards a line, patch a MUTANT of the shim into the
scratch `dist/` snippet (+ recomputed SRI), watch the test go red, restore.
Several spec files with one project: `--project=chromium a.spec.ts b.spec.ts`
(with a space, `--project chromium a.spec.ts …` reads the files as project
names).
The WHOLE chromium suite runs past one Bash call's 10 min (#377: killed at
595 s with no output, a `| grep` buffers it all): run the lane's specs plus
the shell / presentations / slovak-only / frontend neighbours in chunks of
~50 tests (~1.5 min each), and leave the whole suite to CI.
In a worktree lane the Bash guard refuses `node mock & … playwright …; kill`
in one command (#221): put it in a scratchpad runner script (start the mock
with `&`, keep `$!`, `trap` a kill-by-PID on EXIT, wait until `curl` answers
on the port with a `date +%s` deadline, then `npx playwright test --config
<scratch config> --project=chromium <specs>`), and write the port-substituted
mock copy + config with an anchor-asserted Python edit. Delete both copies
and the downloaded `dist/` before you commit.

**An old-dist run proves only the RED when the lane changes Rust UI
semantics (#225 review round 3).** The downloaded dist is the OLD wasm: a
full green run there says nothing about how existing specs meet the NEW
store / Player logic. #225's store rule "a live `Idle` drops the song" was
invisible on the old dist, while the mock's replay (+100 ms) arrived AFTER
the dub specs' `/__mock/now-playing` (posted ~60-150 ms after connect) and
wiped it on the new UI — a review round caught it by tracing. So when the
Rust UI changes how the store reacts to a message, trace every existing
spec that posts a mock message right after `page.goto` against the new
logic, message by message, before calling the suite green.

## Every Settings field carries an autofill hint (#244)

Chrome's password manager read the Nastavenia form (three password fields,
no hint) as a sign-in form and filled the operator's saved login into it:
the password into the secret fields, which hold the `********` mask (#229),
and the user name into OBS "URL". A save would then store those values.
Every `type="password"` input is `autocomplete="new-password"` (Chrome
ignores `off` on a password field, and never fills a stored credential into
a new-password one); every other text / number input and every `<form>` on
the page is `autocomplete="off"`. A new Settings field takes its hint, or
`e2e/settings-no-autofill.spec.ts` fails.

## A `>` inside an unbraced attribute value ENDS the tag (#242 review)

The view! parser (rstml 0.12) ends an opening tag at the first top-level
`>` token, and the first half of `>=` counts. `prop:disabled=move ||
bands.get() >= MAX_BANDS` became `prop:disabled=move || bands.get()` (a
`usize`, accepted) plus the text `= MAX_BANDS on:click=… >` inside the
button: the click handler was gone and `trunk build` only warned about an
unused variable. Brace every attribute value that holds a comparison or a
generic: `prop:disabled=move || { bands.get() >= MAX_BANDS }`, or build the
closure before `view!`. Any token holding `>` (`>`, `>=`, `->`,
the close of `Vec<T>`) in an unbraced value ends the tag; braced values
are parsed as one block.

## A `<select prop:value>` is set before its options mount: every option carries `selected` (#233)

tachys (Leptos 0.7) builds an element's attributes BEFORE it mounts its
children, and a reactive `prop:value` runs at once, so the select's value is
set while it has no `<option>`: the browser then shows the FIRST option. A
select whose value is set again after mount (an `Effect` on a later load)
recovers; a `<For>` row built from data already loaded never does — after a
reload every "Zvukové výstupy" row read "podľa siete" / "16 bitov" (#233
review round 1). Give every option a reactive `selected=move || current ==
this` (the `playlist_picker.rs` pattern) and keep `prop:value` for the live
changes. A spec that checks a select's value after a load must use a value
that is NOT its first option, or it passes on the bug.

## One `.save-status` per page: a second section's message takes its own class (#233)

Five Nastavenia specs read `page.locator(".save-status")` unscoped, and
Playwright's strict mode throws on a single-value assertion that matches
two elements. A new section's status line takes its own class
(`audio-outputs-status`), never the form's `save-status`.

## Save nothing the page did not load (#233)

A section that saves a WHOLE value (the outputs list, the form's fields)
must not save before the page's `GET /api/v1/settings` landed: what it
shows before (or after a failed load) is no stored value, and a save would
replace the stored one. The Settings page keeps `loaded:
RwSignal<Option<bool>>` (`None` running, `Some(false)` failed) and passes it
to both sections: save disabled until `Some(true)`, and a Slovak line on a
failed load (mock: `/__mock/fail-mode {kind: "settings"}`).

## Reaching a save handler past its disabled button in a spec (#233)

A click on a disabled button reaches no handler, `click({force: true})`
included, so a "no PATCH after a forced click" check proves only what
`toBeDisabled()` already proved. To exercise a handler's OWN guard: re-enable
the button by hand and click it (`button.disabled = false; button.click()`
in `page.evaluate`; Leptos re-applies `prop:disabled` only when its
signal changes), or call the form's `requestSubmit()`. `requestSubmit()`
runs constraint validation first and fires `invalid` instead of `submit`
when a field is out of range, so return whether `submit` fired (a `once`
listener) and assert it. Check "no PATCH" only after a later round trip
through the page (the PATCH would start from a `spawn_local`).

A server state the mock refuses to store (an entry of a later version's
type, a stored value the dashboard cannot read) is served through the
page's own GET instead: `page.route(url, async (route) => { const response
= await route.fetch(); const body = await response.json(); …;
await route.fulfill({ response, json: body }); })`, PATCHes passed on with
`route.continue()`, and `page.unroute` in `finally`
(`settings-audio-outputs.spec.ts`, "a stored list the dashboard cannot read
is never saved over").

## A section of a shared settings map re-reads only its own keys (#233)

Two Nastavenia sections (`settings_form.rs`, `audio_outputs.rs`) both read
`store.settings` and each MERGES its save into it. An `Effect` reading the
whole map re-runs on the other section's save and resets this section's
unsaved edits. Each section reads its keys through a `Memo` (a `Memo` only
propagates a changed value): the outputs section the two output keys, the
form every other key.

## Telling a refused POST from a failure: `api::post_json_status` (#221)

`api::post_json` folds every failure into one string. A caller that must
act on the STATUS or read the error BODY (the program cut's 409 refusal
`{reason, error}`) calls `api::post_json_status` (`Err((status, body))`;
`(0, error)` with no answer or an undecodable 2xx) and formats every other
failure with `api::post_error(path, e)`, the one message `post_json` itself
gives ("POST {path} → {status}"). Never parse `post_json`'s string, and never
show a raw server body on the operator's line: map a reason code to Slovak
through `sp_core` (`program_refusal::refusal_text`).

## A 204 answer has no body: call the `*_json_empty` helper (#229)

`api::get` / `post_json` parse the response body as JSON, so a handler that
answers 204 No Content (the settings PATCH) reads as an error there: the
Nastavenia form showed "Chyba pri ukladaní" after every successful save on
the box. Call `patch_json_empty` / `post_json_empty` / `put_json_empty` for
a 204 route. And a mock route answers the server's REAL status and body: the
mock's 200 + JSON for that PATCH hid the bug from five specs.

## A Nastavenia spec must wait for the LOADED settings before it clicks (#210)

`SettingsPage` fetches `GET /api/v1/settings` in a `spawn_local`, and the form's
sync `Effect` then re-sets EVERY field from `store.settings`. A click or type that
lands before that overwrites nothing — the load overwrites IT (a checked box
snaps back). `waitForResponse` is not enough (it resolves on the headers, before
the WASM parses the body and the Effect runs). Wait on a DOM value only a
finished load can produce: a field whose FIXTURE value differs from the form's
built-in default — `settings-gemini-model` = `gemini-2.5-flash` (default
`DEFAULT_GEMINI_MODEL`). Fields whose default equals the fixture prove nothing.
A spec that saves settings resets them with `POST /__mock/settings-reset` in
`beforeEach`/`afterEach` (the mock's settings are global in-memory state).

## The Resolume segment: only a host that does not answer is a problem (#262)

`health-resolume` reads `GET /api/v1/resolume/health` every 5 s through the
pure `sp_core::health` (`resolume_host_view` → `{problem, note, has_clips}`,
`resolume_label(hosts, unreachable, clipless)`, `resolume_title`). A host
is a PROBLEM ("Resolume: neodpovedá", amber) only with its breaker open or
failed refreshes in a row. A SongPlayer token the composition has no clip
for is a NOTE in the tooltip ("v kompozícii nie sú klipy #sp-subs, …
(nastavenie Resolume, nie chyba)"): PP shows no English line, and the bar
read that as "neodpovedá" until #262. Every host answering with no
SongPlayer clip at all is grey "Resolume: bez klipov SongPlayera"; an empty
token map (not read yet) is neither. Mock: `POST /__mock/resolume-health
{hosts}` (`{}` clears); spec `e2e/health-resolume.spec.ts` drives PP's row.

## #266: the dashboard says in words what plays

The owner at PP (13.10.2026): "to ktory playlist hraje je uplne
nezrozumitelne a to ze sa nespusti lebo nie je v programe je uplne bez
vysvetlenia!!!" — the work area showed ytfast (the persisted pick) paused
while ytslow was on the wall, its line read "Čaká na scénu", its slot
offered a "▶ Živý náhľad" that stayed black, and the list said ▶ / ⏸ / –.
Then (ROZHODNUTÉ, same day): those glyphs read as BUTTONS (▶ = click to
play), the opposite of what they meant. Targeted wording / state fixes on
the existing components (#256: no redesign); design record on #266.

- **No play / pause glyph as a STATE marker, anywhere.** A state is said
  in words; ▶ / ⏸ appear only on a button that does that action
  ("▶ Prehrať", "⏸ Pauza", "▶ Živý náhľad", a song row's play).
- **The list's word** is ONE pure rule, `sp_core::player_view::
  playlist_status(state_known, state, transport, retry_on_program)` →
  `PlaylistStatus` (`label()`, `code()`): "NA PROGRAME" (on program: the
  Player badge's OWN rule, `player_program_badge(..).is_on_program()`, so
  #229's retry of SP-program's source counts and a row never disagrees
  with the badge), off program "hrá mimo programu" (transport `Playing`) /
  "pozastavené", `Idle` → "nehrá", nothing until the state is known
  (#225). The `<option>` text is `picker_option_text` ("ytslow (SP-slow) —
  NA PROGRAME"; the name alone until known). sp-ui reads the facts in
  `selection::playlist_status(store, id)` (the WS entry + the health row's
  `OpenFailures::retry_on_program`) inside a per-row `Memo`, so a position
  tick touches no row. Row: `.sel-main` (the name, the word under it) +
  `.sel-ndi` + the genlock badge; `playlist-picker-status` with
  `data-status` (`on_program` / `off_program` / `paused` / `idle` /
  `unknown`); `status-on_program` is the PROGRAM row's red (`--error`, as
  `.cut-on`), its box always there (`visibility: hidden` until
  known) so a row keeps its height.
- **A page load opens on the program.** The persisted pick seeds the
  selection unpinned (it shows only until the replay told every state —
  `states_known`, unchanged); `choose_default(playlists, np, shown)`: the
  playlist on program, else `shown` (with nothing on program the work area
  stays put: the persisted pick, or the playlist followed last — it no
  longer jumps to the first by name), else the first by name. A click pins
  for the session; the URL / localStorage still record it, for nothing on
  program.
- **The paused label** (`state_label`): `(WaitingForScene, not Playing)` =
  "Pozastavené (mimo programu)" (it read "Čaká na scénu"; nothing waits for
  a scene since #221 L4b). A pending retry keeps "Čaká na ďalší pokus".
- **The preview slot** (`preview.md` "#266: the preview is offered only
  while the pipeline decodes"): `player_view::preview_slot` (transport, not
  `state`) + `preview_view` (a new preview mounts only where offered; a
  running one stays through a pause), the slot's line `PreviewSlot::text`
  ("Náhľad sa zobrazí, keď playlist hrá — tento je pozastavený." /
  "… — tento nehrá." / "Načítavam…").
- **Mock:** a paused playlist off program = a `/__mock/tick` item
  `{state: "WaitingForScene", transport: "Paused", step_ms: 0}` (replayed
  to a new socket, so enable it BEFORE `page.goto`); decoding off program =
  transport `Playing`; nothing on program = `/__mock/ws-replay {no_song:
  [{playlist_id: 1, state: "WaitingForScene", transport: "Paused"}]}`.
  `?playlist=<id>` no longer pins a spec's work area: it opens there only
  until the replay lands (or while nothing is on program); a spec that must
  stay on a playlist that is not on program CLICKS its row.
- **Specs:** `e2e/playlist-status.spec.ts` (the words on the desktop rows
  and the mobile options, the red tally, no glyph, a live re-word in place;
  the load / reload / session-click / nothing-on-program selection) and
  `e2e/player-paused.spec.ts` (the label, the preview offered only while
  decoding, the idle line, a running preview kept through a pause and the
  resume, same element); sp-core pins in `player_view_tests_status.rs`.

## Pointer, wheel and focus on a live SVG control (#278, the playlist EQ)

Learned on the EQ panel (`playlist-audio.md` has its own details); they
hold for any draggable control the dashboard grows:

- **A direct `on:wheel` is NOT passive.** Leptos CSR here attaches each
  `on:` listener to its element (no delegation), so `preventDefault()`
  in it keeps the page still. A spec proves it by reading `scrollY`
  BEFORE the wheel and comparing after (comparing to 0 is a tautology).
- **Never give a pointer-mapped SVG a CSS border or padding.**
  `getBoundingClientRect` includes them, so `clientX − rect.left` mapped
  over `rect.width` is off by the border (a level drag read −0,1 dB).
  Draw the frame with `outline` + a negative `outline-offset`.
- **A small hit target gets an invisible grip, and the drag keeps its
  grab offset.** A 9-unit dot in an 800-unit box is ~4 px on a phone:
  put a transparent circle on top that takes the pointer (`fill:
  transparent`, `touch-action: none`, the dot `pointer-events: none`),
  and move the value BY the pointer's travel from where it took hold —
  an absolute mapping jumps the value to the pointer on the first move.
- **A keyed `<For>` that MOVES a row takes the focus from a control in
  it** (the browser re-inserts the node). Read `document.activeElement`
  before the reorder and give it back in `request_animation_frame` with
  `FocusOptions { preventScroll: true }` (web-sys feature `FocusOptions`),
  so the page never jumps.
- **Time a client-side throttle in the PAGE, not at the mock.** An
  `addInitScript` that wraps `window.fetch` and records
  `performance.now()` per request sees every send (gloo-net 0.6 calls the
  GLOBAL `fetch` with a `Request` object: read `input.url` /
  `input.method`); the mock's arrival times include the runner's load.
- **A mock route that delays its answer needs a reset epoch.** A delayed
  handler still waiting when the next test's `reset` runs must answer but
  store nothing (`playlistAudioEpoch` in `e2e/mock-api.mjs`), or one test
  writes into the next.

## The dashboard also runs in SongPlayer's own hidden app window (#256)

`src-tauri/tauri.conf.json` opens a window on `http://127.0.0.1:8920` at
every start, hidden (`visible: false`) and unfocused (`focus: false`) until
the tray shows it. Anything the dashboard does on load therefore starts at
every SongPlayer start (each deploy) and runs with nobody looking for as
long as SongPlayer runs: a poll, a preview (the #178 click-to-start rule
exists for it), a usage record. WebView2 may
still report that page `visible` (wry keeps its controller visible), so
gate "somebody is looking" on `document.hasFocus()` too, and catch the
moment it is shown with `window`'s `focus` event (`usage.rs`,
`sp_core::ui_usage::PageViews`). A Playwright page reads visible AND
focused (focus emulation): fake the app window by overriding
`document.hasFocus` in an init script (`e2e/ui-usage.spec.ts`).

## The mock's preview stream never ends (#311)

The server's `preview.ws` streams forever; a mock that sends its 4 s fixture
once lets a slow runner look after the clip played out and read readyState
1 for the whole poll (#311: `currentTime 3.92` of `0.000-4.021`). The mock
repeats the fixture with each fragment's `tfdt` moved on by its track's
span (trun / tfhd / trex durations) and `mfhd` sequence moved on, the first
pass every 120 ms, the repeats at real time; the lag beacon is the media
time sent. A new canned feed (a fixture, a fault knob) keeps that: a mock
stream that stops is no model of a live one.

## #248 the shared shell (mockup v2, `docs/mockups/songplayer-v2.html`)

- ONE `<nav class="navbar">` for every width: a 72 px icon rail ≥ 901 px, a
  fixed bottom tab bar ≤ 900 px (Program, Naživo, Prezent., Blok, Viac;
  `nav-more-item` pages show only in the "Viac" sheet, `nav-phone-only` only
  on the phone). Same buttons and testids at every width, so a spec's
  `nav-*` click works at both — except a `nav-more-item` on a phone, which
  needs `nav-more` first.
- The top bar's title is a `<span>` (`page-title`), never a heading: pages
  keep their own `<h1>`/`<h2>` and specs locate them by role + name
  (`ui-usage.spec.ts` broke on two "Nastavenia" headings).
- The HealthBar is mounted ONCE: `compact` in the top bar, whole on `/stav`
  (the top bar's is not mounted there) — two mounts would duplicate every
  `health-*` testid. Entering or leaving `/stav` therefore remounts it: its
  polls start again and an open audio panel closes (accepted). A fine segment's compact form hides its text with CSS
  only (`font-size: 0` + `::after { content: attr(data-short) }`), so
  `textContent` and every `toContainText` stay as they were; what a spec
  must SEE (the LAN link) is read on `/stav`.
- A `fieldset`'s default `min-width` is its content's: one wide form row
  pushed the 390 px page sideways (`fieldset { min-width: 0 }` globally).
  `e2e/shell.spec.ts` checks `scrollWidth <= clientWidth` on each page it
  walks.

### #379 the program bar (every page) and the ONE cut button

- `App` mounts `ProgramControl` ONCE, as the FIRST child of `.app-main`,
  `position: sticky; top: 0`. Never put anything above it and never mount it
  in a page: the top bar under it changes its height (the health texts,
  `/stav`), and a cut button that moves gets clicked by mistake. A link to
  another page goes through `app::open_page`, never a page load.
- Amber border (`--warning`) + "⚠ Klik hneď prepína program" = a click there
  cuts at once, no question. Only cuts are inside it.
- `components/program.rs` = the app's one program: `Program` (context: the
  one poll of `GET /api/v1/program`, `source`, `outputs`, `cut`, `error`) and
  `CutButton`. A page never polls the program and never posts a cut itself.
  RED (`.cut-on`) = the button's source IS `Program::source`, nothing else:
  not the player's state, not a base colour. A page's own main cut takes the
  class `cut-main` (large, neutral). `.cut-on` changes no size.
- `Program::read` drops a poll's answer asked for before a cut (`turn`), or
  the old source flashes back after a click. Three failed reads in a row (an
  answer over 4 s is one) make the state `None`: "…", nothing red, every
  button still cuts.
- The page always keeps the scrollbar's place (`scrollbar-gutter: stable`),
  or a long page would narrow the bar and move its buttons; headless
  Chromium hides scrollbars, so a spec sees it only with
  `ignoreDefaultArgs: ["--hide-scrollbars"]`.
- `CutButton` gives the focus back after a pointer click, takes no key
  repeat and never cuts by Space (#380: the Player's pause): the bar is on
  every page.
- `store.load_playlists()` is the ONE read of the playlists (app start, a
  page opened, an unlisted source on program, a presentation made or
  deleted); only the newest ask's answer lands.
- Its height is bounded: 2 rows of sources reserved, 3 at most, then they
  scroll (81 px at 1400 and 1280 with 17 sources, 140 px at ≤ 1150); ≤ 900
  px on a touch screen (`pointer: coarse`, a spec needs `hasTouch` +
  `isMobile`) ONE 44 px row swiped sideways beside Blank (82 px). What else is sticky
  takes `top: calc(var(--program-bar-max) + …)`.
- The row scrolls to the source on program only on load and when a page is
  opened, never on a cut and never while a finger is on it
  (`show_on_program`, `touched`).
- A spec's touch swipe = CDP `Input.dispatchTouchEvent` (start, ten moves,
  end); `Input.synthesizeScrollGesture` scrolls nothing in the headless shell.
- A post-deploy spec with raw `page.mouse` must centre its target first
  (`box-api.ts` `centreForDrag`): the sticky bar is at the top of EVERY page,
  and a blind click there cuts the live program.

### #248 Prehľad (three columns)

- The grid is `.dashboard-body[data-testid="ov-grid"]`: picker | `ov-now`
  (the `PlaylistCard` with `show_songs=false`) | `ov-songs` (`VideoList`).
  `.playlist-workspace` is `display: contents`, so the workspace's two
  children ARE grid items — never give it its own box. ≤ 1250 px the songs
  go under the player (col 2), ≤ 900 px one column + the picker's `<select>`.
- The song search is `sp_core::shell::song_matches` (every query word in
  title or artist, case + Slovak diacritics folded by `shell::fold`); keep
  matching logic there, tested, never inline in the component.
- The picker groups rows Hudba / Prezentácie by `cut_groups` only with no
  `kinds` filter; the row is the `PickerRow` component (one renderer for
  every group). In the grid the `SP-…` scene label is hidden.
- `program-source` is the on-program NAME only (no "Na programe:" — the
  `● Na programe` title stands beside it); the page has no `<h1>`, specs
  wait on `page-title` "Program".

### #248 Naživo (set list | add panel)

- `/live` wraps the set list (`live-setlist-col`) and the "add songs" panel
  (`live-add-col`: `LiveCatalog` with its search `live-catalog-search`, then the
  `ImportBox`) in `.live-grid` (`live-grid`); the shared `Player` sits under it.
- Above 900 px the grid is `minmax(0,1fr) 380px`, the panel always open and its
  toggle `display:none`; at ≤ 900 px they stack and the panel folds behind
  `live-add-toggle`. A spec at the default 1280 viewport must NOT click the
  toggle (it is hidden) — assert it hidden; the phone case lives in
  `e2e/live-layout.spec.ts`.
- The catalog search is the Prehľad rule, `sp_core::shell::song_matches`.

### #248 Texty (one filtered table)

- `/lyrics` = `LyricsQueueCard`, three counts (`lyrics-stat-text` / `-star` /
  `-missing`), then ONE table `lyrics-table` of every playlist's songs (one
  `GET /api/v1/lyrics/songs?playlist_id=N` per playlist the store lists, asked
  once each), rows keyed `(playlist_id, video_id)` — the mock answers every
  playlist with the same 2 songs, so it shows 6 rows for its 3 playlists.
- Filters: `lyrics-search` (the Prehľad rule, `song_matches`), the state
  buttons `lyrics-filter-{all,star,base,missing}` and the select
  `lyrics-playlist-filter` ("Všetky playlisty" = 0). The counts follow the
  playlist filter only; `lyrics-reprocess-playlist` shows only with one
  playlist chosen. State, filter and counts are `sp_core::lyrics_view`.
- `LyricsPlaylistSection` and `.lyrics-playlist-section` are gone; Texty has
  no `PlaylistPicker` (its select is the playlist chooser).

### #248 Dabing (the Naživo frame)

- `/dabing` = `.live-grid.dabing-grid` (`dabing-grid`): `dabing-player-col`
  (the shared `Player`) | `dabing-add-col` (the shared `ImportBox`, then
  `DabingList`), 380 px above 900 px, stacked below. No `<h2>` — a spec waits
  on the top bar's `page-title` "Dabing". Layout: `e2e/dabing-layout.spec.ts`.

### #248 Nastavenia (categories, save on change)

- Categories `sp_core::shell::SETTINGS_CATEGORIES` in the left column
  (`settings-cats`, buttons `settings-cat-<key>`); ONE shown at a time — every
  block is wrapped in `SettingsCat key=…` and the others get `.settings-hidden`
  (still in the DOM: the form keeps and sends every field). `/settings#<key>`
  (and a `hashchange`) opens one; an unknown key opens `program`.
- A hidden field cannot be clicked/filled and role/label locators skip it:
  a spec opens the field's category first (`e2e/settings-save.ts`
  `openCategory`); `toHaveValue` on a hidden field still works.
  The same holds OUTSIDE `e2e/`: `ci.yml`'s inline "Verify dashboard via
  Playwright" spec clicks `settings-cat-connections` / `settings-cat-ai`
  before it looks for "OBS WebSocket" / "Google Gemini" (it failed E2E on
  ccc54bdd) — grep `.github/workflows` for any text a UI change hides.
- The main form has NO save button: its `change` (blur / Enter / checkbox /
  select) saves the whole form (`save`, same payload + "only when changed
  here" rules). Each committed change = one PATCH, so a spec that clicks a
  checkbox and types a port sees TWO PATCHes (the last carries both). Wait
  with `commitSettings` (blurs, waits `settings-save-status` `data-pending`
  0 + "Uložené"); a save with nothing changed = `submitSettings`
  (`requestSubmit`). "Zvukové výstupy" and the Resolume hosts keep their own
  explicit save (a half-typed output saved live would rebuild a running one).
- No `<h1>`/`data-testid` on the page root: the usage log's `<tag>` fallback
  spec (`ui-usage.spec.ts`) relies on the Resolume hosts' form having no
  testid ancestor.
