# SongPlayer as a rig service (#405)

SongPlayer follows dcontroller's rig-service contract, version 2
(dcontroller `docs/rig-service-contract.md`): dcontroller's Map watches it and
sets the settings below. SongPlayer's own API (`/api/v1/…`) and Nastavenia
keep everything else.

- Base: `http://<host>:8920` (one address per PC in dcontroller's config:
  resolume-snv, resolume-pp), and `https://<name>` where the node has its own
  name. JSON, no token: the same LAN writes every setting through
  `/api/v1/settings` already. A connection arriving on a Dante-network address
  is dropped unread.
- The code is `crates/sp-server/src/rig/`. The three tables are pinned against
  it by `rig/doc_tests.rs`: a route, a status key, or a config field with its
  type and range changes here in the same commit.

## Routes

| Route | What it does |
|---|---|
| `GET /api/status` | The service, its PC, its health and its connections (below). |
| `GET /api/config` | The settings below, with an `ETag`. |
| `PUT /api/config` | The WHOLE config with `If-Match: <the ETag it was read with>`. 200 + the config as it is after the write and its new `ETag`; 412 `{"error"}` when `If-Match` is missing or stale (`*` is no version); 400 `{"error": "<field> …"}` for anything the schema refuses and for a repeated key, and then nothing is written; 413 over 64 KiB. |
| `GET /api/schema` | The config's JSON Schema: Slovak titles, `unit`, `minimum` / `maximum`, `enum`, `readOnly`. |
| `GET /api/sources` | The picker lists: none (no field needs one), and `errors`, empty. |
| `PUT /api/state` | Always 400 `{"error"}`: the status says `switchable: false`. |

## Status

| Key | Value |
|---|---|
| `app` | `songplayer` |
| `version` | SongPlayer's version |
| `run_id` | A new one at every start of the process |
| `contract` | `2` |
| `health` | `bad`: `SP-program` is not going out (no boundary served with an NDI sender attached for 5 s). `warn`: any other problem. `ok`: none. |
| `problems` | Slovak texts: the source on program cannot play (its videos do not open or its pipeline is degraded), nobody receives NDI `SP-program`, its picture stands because none comes back from the graphics card, or it is not listed right, an enabled audio output waits, a stored output is unreadable, the PC's production environment, the GPU's clocks (refused, throttled, a driver call that hangs), an unnamed PC |
| `machine` | `name`: the setting `rig_machine_name` (Nastavenia, "Počítač v rigu"), blank = the computer's name in lower case. `addresses`: the PC's IPv4 addresses on the rig's networks: in the subnet of its LAN address (`lan_ip` of `/api/v1/status`) or in a Dante subnet (the Dante guard's). Never a VPN's or a virtual switch's. `null` when nothing names the PC. |
| `state` | `on`: SongPlayer is the hall's program source; its only "off" is stopping the app, and its API with it |
| `switchable` | `false` |
| `links` | NDI `SP-program` and every enabled audio output, `direction` `down` (they leave the service). `kind`: `ndi`, `vban`, `asio`, `dante`. `to`: `SP-program`, the VBAN host, the ASIO driver, the Dante device's own name. `latency_ms` for a running ASIO / Dante output once measured; a VBAN output has none (its receiver's part is unknown). |

## Config

An explicit list. A secret, an output's transport (driver, address, channels,
rate, delay), and adding or removing an output are never here: a wrong value
there silences the hall.

| Field | Takes | Setting |
|---|---|---|
| `audio_outputs.<id>.name` | string, read only | the output's name; a `PUT` sends it back as read |
| `audio_outputs.<id>.enabled` | boolean | the output's switch |
| `audio_outputs.<id>.gain_db` | number, -60 to 12 dB | the output's gain (#403) |
| `program_ndi_gain_db` | number, -60 to 12 dB | the gain of NDI `SP-program`'s audio (#403) |
| `presentation_gain_db` | number, -30 to 12 dB | one volume for every presentation (#389) |
| `audio_fx_profile` | one of snv, pp | which set of playlist sounds plays (#355) |
| `program_transition.kind` | one of fade, cut | the transition of every cut (#215) |
| `program_transition.ms` | integer, 1 to 10000 ms | the fade's length |
| `gpu_clocks_hold` | boolean | hold the NVIDIA card's clocks while video plays (#317) |

- `<id>` is the output's id (`out-1`); an output's schema is titled by its
  name. With no output the group is `{}` and `readOnly`.
- A value is the one SongPlayer plays: a blank setting shows its default.
- A change is stored exactly as a Nastavenia save (the same checks, the same
  transaction, the same lock) and takes effect as fast: within about 5 s.
- A save made in Nastavenia in between changes the `ETag`, so the `PUT` gets
  412 and is read again. A `PUT` that changes nothing writes nothing and
  answers the same `ETag`.
- Every applied change is one INFO line: `caller`, `field`, `before`, `after`.
- While a stored output is unreadable (a rollback), the outputs cannot be
  changed here: a write replaces the whole list and would lose it.
