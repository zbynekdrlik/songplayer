---
paths:
  - "crates/sp-server/src/api/control_ws*.rs"
  - "crates/sp-server/src/api/control_api_doc_tests.rs"
  - "docs/control-api.md"
  - "crates/sp-server/src/playback/program_switch*.rs"
  - "crates/sp-server/src/playback/scene_catalog*.rs"
  - "crates/sp-server/src/api/program_tests_switch.rs"
  - "e2e/program-cut*.ts"
  - "e2e/obs-driver*.ts"
  - "e2e/pp-scenes*.ts"
---

# The control API (#410): how anything switches SongPlayer's program

The owner, 18.12.2026: Companion drives SongPlayer through a Companion
module on SongPlayer's own HTTP API (`songplayer-simple`, companion-updater
issue 99), and the obs-websocket facade it used before (#213, :4456) is
DELETED, not kept as a fallback (owner 14.9.2026: superseded paths are
deleted). There is ONE way to switch the program: `POST /api/v1/program/cut
{"source"}`.

## The contract (`docs/control-api.md`, v1)

- `control_api_doc_tests.rs` pins every route of its table against
  `api/mod.rs` with its method: a renamed route or a new one changes the doc
  in the same commit.
- `GET /api/v1/control/ws` (`api/control_ws.rs`): one-way JSON frames
  `{type:"program", v:1, source, fading, cut_refused, on_air}`, the WHOLE
  state each time, sent on connect and whenever it differs from the last
  one sent (`Gate`). Woken by `ProgramBus::on_air()` (every cut) and a
  100 ms tick; `cut_refused` re-read every 2 s (`refused_due`), the on-air
  title once per video (`TitleCache`); a tick reads no database. At most 16
  sockets (`Seats`, 503 before the upgrade).
- **A contract field copied from the bus means what the bus keeps, not what
  the doc says** (19.12.2026): the frame's first `previous` copied
  `ProgramStatus.previous`, the bus's second-newest segment, which the
  sender prunes tens of ms after a cut; the unit tests run no sender, so only
  the box showed it always null. It left the contract. The live gate
  `e2e/post-deploy-control-ws.spec.ts` (verdict `control-ws-gate.ts`) fails
  on any field the doc does not name, and on a cut that does not reach the
  socket within 1 s.
- Never put a controller's need on the dashboard's `/api/v1/ws` (its
  messages are the UI's, not a contract) and never on `GET /api/v1/program`
  polled fast (~25 fields, two DB reads).

## The cut path (`playback/program_switch.rs`)

`POST /api/v1/program/cut {source}` keeps its 404 checks (an unknown
playlist; -1 while the NDI input is no source; -3 while nobody shares), then
calls `program_switch::switch_source(pool, bus, source)` under the bus's
`switch_order` (the catalog read, the persist and the cut as one, in arrival
order). It never reaches cg OBS:

- a playlist whose catalog names a scene: cut, published with that scene;
- a playlist whose catalog names no scene is REFUSED, HTTP 409 with
  `{reason, error}` (`api::program::CutRefusedBody`: the reason code + the
  reason in words; the dashboard shows the code's Slovak text,
  `sp_core::program_refusal::refusal_text`), nothing on SP-program changes
  (source, on-air scene, persisted source, `health.cuts`): `playlist_inactive`
  (not among the active playlists) or `no_scene` (active, but no / a shared
  NDI output name). ROZHODNUTÉ 6022247729: every consumer takes SP-program,
  so such a cut would black them all at once. The ONE rule is
  `program_switch::cut_scene(&catalog, pid)` (`Refusal::Inactive` /
  `Refusal::NoScene`; it reads `SceneCatalog::is_active`);
- -1 ("OBS manuál") and -3 ("Zdieľanie NB"): a cut with no scene (the
  resolver names them); -2 (Blank, #245): the scene `Blank`;
- an unreadable catalog or a failed persist: nothing cut, HTTP 500.

Both program answers carry `cut_refused: [{source, reason}]` in id order
(`program_switch::refused_sources`, decided by `cut_scene`; `null` when
unreadable); the dashboard disables those `program-cut` buttons. A startup
restore can still put such a playlist on program; the cut away from it works
as before (the restore is deliberately not refused: it would not prevent a
black program).

SongPlayer never tells cg OBS anything any more: #327's park of cg OBS on
its "Blank" and a manual scene's forward to cg OBS went with the facade.
Companion no longer drives cg OBS either (companion-updater issue 99: the
owner said on 18.12.2026 that OBS is no longer used for this, and cg OBS at
SNV did not answer on 4455), so a manual scene is only a cut to -1.

## Deleted by #410 — do not bring any of it back

- `crates/sp-server/src/remote/**` (the obs-websocket 5 subset: msgpack /
  JSON codec, studio mode, the per-session preview, the program feedback and
  transition events, the 16-session cap), `tests/remote_control.rs`;
- the OBS client's facade path: `obs/remote_call.rs`, `ObsCommand::Remote`,
  the raw event broadcast `ObsEvent::Raw` (and with it the engine's
  `obs_event_tx`) and the Scenes (4) event subscription — the client now
  subscribes Outputs (64) alone (`obs-ndi-health.md`);
- the scene presses `switch_scene` (a manual scene forwarded to cg OBS,
  #327's park of cg OBS on its "Blank"), `Via`, the cut record
  `remote.last_remote_cut` and the whole `remote` block of
  `GET /api/v1/program`;
- the scene-name resolver `SceneCatalog::kind` / `SceneKind` and #326's
  listing `scene_names` (a controller cuts by source id);
- the settings `remote_ws_enabled`, `remote_ws_port`, `remote_ws_password`:
  V54 deleted their rows and the settings PATCH refuses them with 400
  (`sp_core::config::checked_retired_remote`, the mock's
  `retiredRemoteRefusal`); Nastavenia's "Diaľkové ovládanie (Companion)"
  fieldset; the Dante guard's second listener (`dante_refusals.remote`);
  the `SongPlayer Remote` firewall rule (ci.yml removes it); the
  `rmp-serde` dependency.

## The post-deploy suites cut through the API (`e2e/program-cut.ts`)

- `ProgramDriver.switchScene(scene)`: the scene's source
  (`sourceForScene`: an active playlist's catalog scene, "OBS manuál" -1,
  "Blank" -2 in any ASCII case, "Zdieľanie NB" -3), `POST
  /api/v1/program/cut`, then poll `GET /api/v1/program` until the source is
  on program with no transition window (`cutSettled`, 8 s), then 400 ms.
  A cut to the source already on program is the re-kick (a new on-air
  `seq`). Callers still wait for the engine (`waitEngineActiveScene`).
- `currentProgramScene()` = `/api/v1/status.active_scene` (the one
  resolver, `null` while nothing is on program); `listScenes()` = the
  catalog's scenes (`/api/v1/playlists` never lists the hidden test
  playlist), so a baseline always carries a playlist.
- cg OBS (`obs-driver.ts`, `OBS_WS_URL` :4455) is driven only where a test
  itself needs it: the A/V gate's recording and probe scene, PP's manual
  scene. PP's restore (`pp-scenes.ts::programRestoreTarget`) compares the
  program's `source` + `cut_boundary_100ns` with the gate's newest landed
  cut's answer (only a cut to ANOTHER source moves the boundary; a fleet
  date step in between relabels it, and the program then stays: the safe
  side). A cut whose POST threw (a timeout, a reset) may still have been
  applied: the gate reads the program before the POST and again after the
  throw, and counts the cut as landed when the source is the cut's and the
  boundary moved (`pp-scenes.ts::lostCutLanded`), so the restore still puts
  it back.
