# SongPlayer control API, v1 (#410)

The API a controller (the Companion module) drives SongPlayer with: the only
control path (the obs-websocket emulation on port 4456 is deleted).

- Base: `http://<host>:8920`, JSON, no auth, LAN only. A connection arriving
  on a Dante-network address is dropped unread.
- Hosts: resolume-snv (10.77.9.21) and resolume-pp (10.77.8.201). Keep the
  host configurable.
- The route list in "Routes" is pinned against the server's router by a test
  (`api/control_api_doc_tests.rs`): a route renamed there fails it.

## Sources

A source is what a cut puts on program (`SP-program`: NDI, and Spout to the
LED wall).

- A playlist: its `id` from `GET /api/v1/playlists`. Each entry has `id`,
  `name`, `kind` (`youtube` | `custom` | `presentation` | `dabing` | `test`),
  `is_active` and `ndi_output_name` (its scene label, e.g. `SP-fast`). Skip
  `kind: test` (SongPlayer's measurement clip).
- `-2` "Blank": SongPlayer's own black and silence. Always accepted.
- `-3` "Zdieľanie NB": the notebook / iPhone screen share. A source only while
  someone shares (else 404).

## Routes

| Route | What it does |
|---|---|
| `GET /api/v1/playlists` | The playlists (the sources above). |
| `GET /api/v1/program` | The program's full state (large; poll it rarely, use the socket below). |
| `POST /api/v1/program/cut` | Body `{"source": <id>}`. Cuts the program to it with the transition set in SongPlayer's settings (fade or cut). 200 + the program state; 404 unknown or unavailable source; 409 refused, body `{"reason", "error"}` (`error` in Slovak, show it). `{"sound": <playlist id>}` puts only that playlist's sound on program and holds it: the picture stays, and a later cut to a presentation keeps the sound; a cut to any other source ends it. `{"sound": null}` gives the sound back to the picture. Both fields together switch both; neither is 400. |
| `GET /api/v1/control/ws` | The program's state pushed (below). |
| `GET /api/v1/wall/text/ws` | The words on the wall pushed (below). |
| `POST /api/v1/playback/{playlist_id}/play` | Play the playlist (off program unless it is on program). |
| `POST /api/v1/playback/{playlist_id}/pause` | Pause it. |
| `POST /api/v1/playback/{playlist_id}/skip` | Next song. |
| `POST /api/v1/playback/{playlist_id}/previous` | Previous song. |
| `PUT /api/v1/playback/{playlist_id}/mode` | Body `{"mode": <m>}`, `<m>` one of `"continuous"`, `"single"`, `"loop"`. |
| `POST /api/v1/playback/{playlist_id}/seek` | Body `{"position_ms": <u64>}`: seek the song playing. |
| `POST /api/v1/playlists/{id}/play-video` | Body `{"video_id": <id>}`, optional `"position_ms"`: play one item of a playlist or a presentation. 409 for a web page item: it cannot be played yet, nothing changes. |

The 409 reasons (`sp_core::program_refusal`):

- `playlist_inactive`: the playlist is not active.
- `no_scene`: its scene label is empty or shared with another active playlist.

## The pushed state: `GET /api/v1/control/ws`

A WebSocket. The server sends one JSON text frame on connect, then one
whenever the state differs from the frame it sent last. A cut reaches the
client at once (it is woken by the program's own publication), the rest within
about 100 ms. Each frame is the WHOLE state, never a diff:

```json
{
  "type": "program",
  "v": 1,
  "source": 1303,
  "sound_source": 1303,
  "sound_held": false,
  "fading": false,
  "cut_refused": [{"source": 7, "reason": "playlist_inactive"}],
  "on_air": {"playlist_id": 1303, "video_id": 879, "title": "O Come All Ye Faithful"}
}
```

- `source`: the source on program; `null` before any cut.
- `sound_source`: the source the sound comes from. `sound_held`: it was chosen
  apart from the picture (a cut's `sound`), so light the scene's sound button.
- `fading`: a transition is running.
- `cut_refused`: the playlists a cut refuses now, re-read every 2 s; `null`
  while they cannot be read. Grey those buttons out.
- `on_air`: the item SongPlayer shows; `null` while none. `title` is `null`
  when its row cannot be read.

What a client sends is ignored (read only to see the socket close). At most 16
sockets at once; one more is refused with 503 before the upgrade. Reconnect
with a backoff when the socket closes.

## The words on the wall: `GET /api/v1/wall/text/ws`

For who draws the song title and the subtitles in the place of Resolume Arena
(#451). A WebSocket: one JSON text frame on connect with what belongs on the
wall now, then one at every change, at the moment Arena gets it. Each frame is
the whole state:

```json
{
  "type": "wall_text",
  "v": 1,
  "title": "Way Maker - Sinach",
  "line": "You are here, moving in our midst",
  "next_line": "I worship You, I worship You",
  "line_sk": "Si tu, kráčaš medzi nami",
  "next_line_sk": "Uctievam Ťa, uctievam Ťa"
}
```

- `title`: the title while it is to be shown, `null` while not. SongPlayer says
  when; the fade is the reader's (Arena's takes 1 s).
- An empty line shows nothing. A song with English lyrics in its video has
  `line` and `next_line` empty. `\n` inside a line is a line break.
- Only of what is on program. The sound of another scene (`sound_held`) brings
  no words.
- At most 16 sockets, closing and reconnecting as above.
