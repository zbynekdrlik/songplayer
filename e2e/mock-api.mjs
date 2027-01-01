import express from "express";
import { WebSocketServer } from "ws";
import { createServer } from "http";
import { readFileSync } from "fs";
import { fileURLToPath } from "url";
import { dirname, join } from "path";

const __filename = fileURLToPath(import.meta.url);
const __dirname = dirname(__filename);

// Read the workspace VERSION file so the mock's /api/v1/status `version`
// field matches the same source the WASM frontend reads via
// sp_core::config::VERSION → CARGO_PKG_VERSION → workspace VERSION. The
// dashboard version-label spec asserts the two are equal (#85).
const SP_VERSION = readFileSync(join(__dirname, "..", "VERSION"), "utf8").trim();

// #178: canned fragmented-MP4 fixture streamed over the preview WebSocket.
// Split into the init segment (ftyp+moov) + one chunk per moof..next-moof
// fragment, mirroring the real server's fMP4 relay (init first, then
// keyframe-aligned fragments). Lets the chrome-channel preview E2E drive the
// MSE <video> to readyState>=3 with an advancing currentTime.
function splitFmp4(buf) {
  const boxes = [];
  let o = 0;
  const dv = new DataView(buf.buffer, buf.byteOffset, buf.byteLength);
  while (o + 8 <= buf.length) {
    let size = dv.getUint32(o);
    const type = String.fromCharCode(
      buf[o + 4],
      buf[o + 5],
      buf[o + 6],
      buf[o + 7],
    );
    let header = 8;
    if (size === 1) {
      size = Number(dv.getBigUint64(o + 8));
      header = 16;
    }
    if (size < header || o + size > buf.length) break;
    boxes.push({ type, start: o, end: o + size });
    o += size;
  }
  const firstMoof = boxes.findIndex((b) => b.type === "moof");
  if (firstMoof < 0) return [buf];
  const init = buf.subarray(0, boxes[firstMoof].start);
  const frags = [];
  for (let i = firstMoof; i < boxes.length; i++) {
    if (boxes[i].type !== "moof") continue;
    let end = buf.length;
    for (let j = i + 1; j < boxes.length; j++) {
      if (boxes[j].type === "moof") {
        end = boxes[j].start;
        break;
      }
    }
    frags.push(buf.subarray(boxes[i].start, end));
  }
  return [init, ...frags];
}
const PREVIEW_FMP4 = splitFmp4(
  readFileSync(join(__dirname, "fixtures", "preview-fixture.mp4")),
);

// #311: the server's preview stream never ends, so the mock's must not either.
// It repeats the fixture's fragments with every `tfdt` moved on by its track's
// own span and every `mfhd` sequence number moved on, so MSE (mode
// 'segments') appends each repeat after the one before. A fragment's media
// time comes from its boxes: `tfdt` + each `trun` sample's duration (else the
// `tfhd` default, else the `trex` default).
function fmp4Children(buf, from, to) {
  const dv = new DataView(buf.buffer, buf.byteOffset, buf.byteLength);
  const out = [];
  for (let o = from; o + 8 <= to; ) {
    const size = dv.getUint32(o);
    if (size < 8 || o + size > to) break;
    out.push({ type: String.fromCharCode(buf[o + 4], buf[o + 5], buf[o + 6], buf[o + 7]), start: o, end: o + size });
    o += size;
  }
  return out;
}

function fmp4Timing([init, ...frags]) {
  const dv = (b) => new DataView(b.buffer, b.byteOffset, b.byteLength);
  const timescale = new Map();
  const trexDuration = new Map();
  // tkhd / mdhd pair up per trak; trex per track id.
  for (const moov of fmp4Children(init, 0, init.length).filter((b) => b.type === "moov")) {
    for (const box of fmp4Children(init, moov.start + 8, moov.end)) {
      if (box.type === "trak") {
        let id = null;
        let scale = null;
        for (const t of fmp4Children(init, box.start + 8, box.end)) {
          if (t.type === "tkhd") id = dv(init).getUint32(t.start + (init[t.start + 8] === 1 ? 28 : 20));
          if (t.type === "mdia") {
            for (const m of fmp4Children(init, t.start + 8, t.end)) {
              if (m.type === "mdhd") scale = dv(init).getUint32(m.start + (init[m.start + 8] === 1 ? 28 : 20));
            }
          }
        }
        if (id !== null && scale !== null) timescale.set(id, scale);
      }
      if (box.type === "mvex") {
        for (const t of fmp4Children(init, box.start + 8, box.end)) {
          if (t.type === "trex") trexDuration.set(dv(init).getUint32(t.start + 12), dv(init).getUint32(t.start + 20));
        }
      }
    }
  }
  // Per fragment: each traf's track, tfdt offset (v1 = 64 bit), start and end.
  const parsed = frags.map((frag) => {
    const d = dv(frag);
    const out = { mfhdSeq: null, trafs: [] };
    for (const moof of fmp4Children(frag, 0, frag.length).filter((b) => b.type === "moof")) {
      for (const box of fmp4Children(frag, moof.start + 8, moof.end)) {
        if (box.type === "mfhd") out.mfhdSeq = box.start + 12;
        if (box.type !== "traf") continue;
        let track = null;
        let defDur = null;
        let tfdt = null;
        let dur = 0;
        for (const t of fmp4Children(frag, box.start + 8, box.end)) {
          if (t.type === "tfhd") {
            const flags = d.getUint32(t.start + 8) & 0xffffff;
            track = d.getUint32(t.start + 12);
            let o = t.start + 16;
            if (flags & 0x1) o += 8;
            if (flags & 0x2) o += 4;
            if (flags & 0x8) defDur = d.getUint32(o);
          }
          if (t.type === "tfdt") {
            const v1 = frag[t.start + 8] === 1;
            tfdt = { at: t.start + 12, v1, value: v1 ? Number(d.getBigUint64(t.start + 12)) : d.getUint32(t.start + 12) };
          }
          if (t.type === "trun") {
            const flags = d.getUint32(t.start + 8) & 0xffffff;
            const count = d.getUint32(t.start + 12);
            let o = t.start + 16;
            if (flags & 0x1) o += 4;
            if (flags & 0x4) o += 4;
            const per = ((flags & 0x100) ? 4 : 0) + ((flags & 0x200) ? 4 : 0) + ((flags & 0x400) ? 4 : 0) + ((flags & 0x800) ? 4 : 0);
            for (let i = 0; i < count; i++) {
              dur += flags & 0x100 ? d.getUint32(o + i * per) : (defDur ?? trexDuration.get(track) ?? 0);
            }
          }
        }
        if (track !== null && tfdt) out.trafs.push({ track, tfdt, end: tfdt.value + dur });
      }
    }
    return out;
  });
  // A track's span: its first fragment's start to its last fragment's end.
  const span = new Map();
  const first = new Map();
  for (const f of parsed) {
    for (const t of f.trafs) {
      if (!first.has(t.track)) first.set(t.track, t.tfdt.value);
      span.set(t.track, t.end - first.get(t.track));
    }
  }
  return { parsed, span, timescale };
}

const PREVIEW_TIMING = fmp4Timing(PREVIEW_FMP4);
const PREVIEW_VIDEO_TRACK = [...PREVIEW_TIMING.timescale.keys()][0];

/** Fragment `i` of repeat `k` (k = 0: the fixture's own bytes). */
function previewFragment(k, i) {
  const frag = PREVIEW_FMP4[1 + i];
  if (k === 0) return frag;
  const copy = Buffer.from(frag);
  const d = new DataView(copy.buffer, copy.byteOffset, copy.byteLength);
  const f = PREVIEW_TIMING.parsed[i];
  if (f.mfhdSeq !== null) d.setUint32(f.mfhdSeq, d.getUint32(f.mfhdSeq) + k * PREVIEW_TIMING.parsed.length);
  for (const t of f.trafs) {
    const v = t.tfdt.value + k * PREVIEW_TIMING.span.get(t.track);
    if (t.tfdt.v1) d.setBigUint64(t.tfdt.at, BigInt(v));
    else d.setUint32(t.tfdt.at, v);
  }
  return copy;
}

/** Fragment `i`'s video media time (ms): its start in repeat `k`, and its length. */
function previewFragmentMs(k, i) {
  const t = PREVIEW_TIMING.parsed[i].trafs.find((x) => x.track === PREVIEW_VIDEO_TRACK);
  const scale = PREVIEW_TIMING.timescale.get(PREVIEW_VIDEO_TRACK);
  if (!t) return { endMs: 0, lengthMs: 0 };
  const shift = k * PREVIEW_TIMING.span.get(PREVIEW_VIDEO_TRACK);
  return { endMs: ((t.end + shift) * 1000) / scale, lengthMs: ((t.end - t.tfdt.value) * 1000) / scale };
}

const app = express();
// rawBody: a route that must refuse what serde refuses reads the bytes sent
// (JSON.parse turns `68.0` into 68; the server's u64 refuses it, #362).
app.use(express.json({ verify: (req, _res, buf) => { req.rawBody = buf.toString(); } }));

// Connected WebSocket clients, so a test-only admin endpoint can broadcast a
// server-push message (e.g. a LyricsUpdate) to the live dashboard. Populated
// in the `wss.on("connection")` handler at the bottom of this file.
const wsClients = new Set();

// #225 review round 3: a socket gets its on-connect replay BEFORE any live
// message, as the server's `handle_ws` sends them (it writes the replay, then
// forwards the event bus). A live message for a socket whose replay has not
// gone out yet waits in that socket's queue and follows the replay, in order
// (a live NowPlaying that overtook the replay would be wiped by the replay's
// Idle for that playlist). Returns whether the socket is open.
function sendLive(ws, msg) {
  if (ws.readyState !== ws.OPEN) return false;
  if (ws.replayed) ws.send(msg);
  else ws.liveQueue.push(msg);
  return true;
}

// Serve the built WASM frontend from dist/
const distPath = join(__dirname, "..", "dist");
app.use(express.static(distPath));

// --- Mock data ---

const playlists = [
  {
    id: 1,
    name: "Worship",
    youtube_url: "https://youtube.com/playlist?list=PLtest1",
    ndi_output_name: "SP-worship",
    playback_mode: "continuous",
    is_active: true,
    created_at: "2026-01-01 00:00:00",
    updated_at: "2026-01-01 00:00:00",
  },
  {
    id: 2,
    name: "Background",
    youtube_url: "https://youtube.com/playlist?list=PLtest2",
    ndi_output_name: "SP-background",
    playback_mode: "continuous",
    is_active: true,
    created_at: "2026-01-01 00:00:00",
    updated_at: "2026-01-01 00:00:00",
  },
  // v0.22.0 addition — /live page resolves the ytlive playlist by name,
  // so the mock must expose one for the mobile-live Playwright test.
  {
    id: 184,
    name: "ytlive",
    youtube_url: "",
    ndi_output_name: "SP-live",
    playback_mode: "continuous",
    is_active: true,
    kind: "custom",
    created_at: "2026-01-01 00:00:00",
    updated_at: "2026-01-01 00:00:00",
  },
];

// #165: opt-in 12-playlist fixture for the dashboard-redesign spec (playlist
// selector + single workspace). Playlist id 1 ("Playlist 01") is the
// currently-playing one — the WS connection handler below marks playlist 1
// Playing regardless of the fixture mode, so the selector's "playing
// preselected + ▶" behaviour is exercised with no extra WS wiring. Only
// playlist 1 carries videos (it reuses the base `videos` fixture).
const twelvePlaylists = Array.from({ length: 12 }, (_, i) => {
  const id = i + 1;
  const nn = String(id).padStart(2, "0");
  return {
    id,
    name: `Playlist ${nn}`,
    youtube_url: `https://youtube.com/playlist?list=PLmock${nn}`,
    ndi_output_name: `SP-${nn}`,
    playback_mode: "continuous",
    is_active: true,
    created_at: "2026-01-01 00:00:00",
    updated_at: "2026-01-01 00:00:00",
  };
});

// #221 (ROZHODNUTÉ 6022247729): opt-in fixture for the program cut's refusal —
// the 3 default playlists plus one INACTIVE playlist and one active playlist
// with NO NDI output name. A dashboard cut to either is refused (409) and its
// Program-control button is disabled.
const refusalPlaylists = [
  ...playlists,
  {
    id: 30,
    name: "Archív",
    youtube_url: "https://youtube.com/playlist?list=PLarchiv",
    ndi_output_name: "SP-archiv",
    playback_mode: "continuous",
    is_active: false,
    created_at: "2026-01-01 00:00:00",
    updated_at: "2026-01-01 00:00:00",
  },
  {
    id: 31,
    name: "Bez výstupu",
    youtube_url: "https://youtube.com/playlist?list=PLbezvystupu",
    ndi_output_name: "",
    playback_mode: "continuous",
    is_active: true,
    created_at: "2026-01-01 00:00:00",
    updated_at: "2026-01-01 00:00:00",
  },
];

// "default" → the 3-playlist fixture above (every other spec relies on it);
// "twelve" → the 12-playlist fixture; "refusals" → the #221 refusal fixture.
// A spec that POSTs a non-default mode in beforeEach resets to "default" in
// afterEach so no state leaks into the serially-run sibling spec files
// (playwright.config.ts pins workers: 1). (The name predates #221: these are
// the fixture's playlists, inactive ones included, as `GET /api/v1/playlists`
// lists them.)
let fixtureMode = "default";
function activePlaylists() {
  if (fixtureMode === "twelve") return twelvePlaylists;
  if (fixtureMode === "refusals") return refusalPlaylists;
  return playlists;
}

// #221 ROZHODNUTÉ 6022247729: mirrors `program_switch::cut_scene` over
// `SceneCatalog::new` — a playlist names a scene when it is active, its NDI
// output name is not blank, and no other active playlist has the same name
// with only ASCII letters folded (untrimmed, like the server); an inactive
// one is refused `playlist_inactive`, an active one with no scene `no_scene`.
const asciiLower = (s) => s.replace(/[A-Z]/g, (c) => c.toLowerCase());
function cutRefusal(id) {
  const active = activePlaylists().filter((p) => p.is_active);
  const own = active.find((p) => p.id === id);
  if (!own) return "playlist_inactive";
  const raw = own.ndi_output_name || "";
  if (raw.trim() === "") return "no_scene";
  const name = asciiLower(raw);
  const sharing = active.filter(
    (p) => (p.ndi_output_name || "").trim() !== "" && asciiLower(p.ndi_output_name) === name,
  );
  return sharing.length === 1 ? null : "no_scene";
}
function cutRefused() {
  return activePlaylists()
    .map((p) => p.id)
    .sort((a, b) => a - b)
    .map((source) => ({ source, reason: cutRefusal(source) }))
    .filter((r) => r.reason !== null);
}
const CUT_REFUSAL_TEXT = {
  playlist_inactive:
    "the playlist is inactive: it has no output, so a cut would put black on SP-program and every consumer of it",
  no_scene:
    "the playlist names no scene (no NDI output name, or one another active playlist shares), so it cannot go on SP-program",
};

// `normalized` and `gemini_failed` are required (non-`#[serde(default)]`)
// fields on sp_core::models::Video — every fixture must include them or
// the dashboard's VideoList (#134) fails to deserialize GET
// /api/v1/playlists/:id/videos entirely.
const videos = [
  {
    id: 1,
    playlist_id: 1,
    youtube_id: "dQw4w9WgXcQ",
    title: "Never Gonna Give You Up",
    artist: "Rick Astley",
    duration_ms: 213000,
    cached: true,
    normalized: true,
    gemini_failed: false,
    download_attempts: 0,
    last_download_error: null,
    // #177: stems-ready song → karaoke works; the list marker shows ● and the
    // "len so stemami" filter keeps it.
    stems_state: "ready",
  },
  {
    id: 2,
    playlist_id: 1,
    youtube_id: "abc123",
    title: "Amazing Grace",
    artist: "Traditional",
    duration_ms: 180000,
    cached: false,
    normalized: false,
    gemini_failed: false,
    // #140: exercises the VideoList "⚠" hint on an un-normalized row that
    // has failed and is backing off.
    download_attempts: 2,
    last_download_error: "yt-dlp exited with 1: Requested format is not available",
    // #177: no stems yet → the filter hides it.
    stems_state: "queued",
  },
  {
    // #136 T1: a row with the exact Gemini-failed swap shape the ytalex
    // playlist hit (song holds the wrong half, artist the initialized
    // band). Owned by video-list-edit.spec.ts so correcting it in place
    // does not disturb the id=1/id=2 play-button specs.
    id: 3,
    playlist_id: 1,
    youtube_id: "nwmrD1k6yNE",
    title: "planetboom - Break Every Chain",
    song: "planetboom",
    artist: "P. Break!",
    duration_ms: 201000,
    cached: true,
    normalized: true,
    gemini_failed: true,
    download_attempts: 0,
    last_download_error: null,
    // #177: terminal-unsupported stems.
    stems_state: "unavailable",
  },
];

const settings = {
  obs_websocket_url: "ws://127.0.0.1:4455",
  obs_websocket_password: "",
  gemini_api_key: "",
  gemini_model: "gemini-2.5-flash",
  cache_dir: "./cache",
  // #184 round H step 2: the dub voice (Nastavenia "Hlas dabingu" select) —
  // `speaker` = the speaker's own voice. `dub_model` is deliberately absent so
  // the form shows its default.
  dub_voice: "speaker",
  // #233: audio_outputs_stamp / audio_network_rate are absent (an empty list,
  // 48 kHz), as on a box that never had VBAN.
  // #215: the program_* transition keys are absent too (the default 300 ms fade).
  // #229 item C: node_name and paid_ai_enabled are absent too (no node
  // segment, paid AI on).
};
// #210: the fixture as loaded, restored by `/__mock/settings-reset`.
const settingsInitial = { ...settings };

// #229: the settings API never shows a secret, as the server does. The source
// of truth is Rust: `sp_core::config::{SECRET_MASK, SECRET_SETTINGS,
// SECRET_SETTING_SUFFIXES, is_secret_setting}` and the GET / PATCH handlers
// in `crates/sp-server/src/api/settings.rs`. A secret setting is one on the
// list or one named like one (a retired credential still in a node's
// database is masked too). GET shows every non-blank secret as the mask (a
// blank one as stored: it reveals nothing); a PATCH value exactly the mask
// keeps the stored secret. The handlers below read and write `settings`
// itself, so the mock's own routes still see the stored values in clear,
// like the server's workers. (`peers` is not used by the dashboard and is
// not modelled.)
const SECRET_MASK = "********";
const SECRET_SETTINGS = [
  "gemini_api_key",
  "obs_websocket_password",
  "peer_api_key",
  "acme_cf_token",
];
const SECRET_SETTING_SUFFIXES = ["_key", "_token", "_password", "_secret"];

function isSecretSetting(key) {
  return (
    SECRET_SETTINGS.includes(key) ||
    SECRET_SETTING_SUFFIXES.some((suffix) => key.endsWith(suffix))
  );
}

/** The stored settings as `GET /api/v1/settings` shows them (#229). */
function shownSettings() {
  const shown = {};
  for (const [key, value] of Object.entries(settings)) {
    const masked =
      isSecretSetting(key) && typeof value === "string" && value.trim() !== "";
    shown[key] = masked ? SECRET_MASK : value;
  }
  return shown;
}

const resolumeHosts = [];
let nextResolumeId = 1;

// --- REST API ---

// Playlists
app.get("/api/v1/playlists", (_req, res) => {
  res.json(activePlaylists());
});

// #165: switch the playlists fixture between "default" (3) and "twelve" (12);
// #221: "refusals" (the 3 + an inactive and a scene-less playlist).
app.post("/__mock/fixture", (req, res) => {
  const mode = req.body?.mode;
  fixtureMode = mode === "twelve" || mode === "refusals" ? mode : "default";
  res.json({ mode: fixtureMode, count: activePlaylists().length });
});

app.post("/api/v1/playlists", (req, res) => {
  const pl = { id: playlists.length + 1, ...req.body };
  playlists.push(pl);
  res.status(201).json(pl);
});

app.get("/api/v1/playlists/:id", (req, res) => {
  const pl = activePlaylists().find((p) => p.id === Number(req.params.id));
  if (pl) res.json(pl);
  else res.status(404).json({ error: "not found" });
});

app.delete("/api/v1/playlists/:id", (req, res) => {
  // #362: a presentation is a playlist; its DELETE removes it.
  const id = Number(req.params.id);
  if (presentations.has(id)) {
    presentations.delete(id);
    const i = playlists.findIndex((p) => p.id === id);
    if (i >= 0) playlists.splice(i, 1);
  }
  res.status(204).end();
});

// Videos
app.get("/api/v1/playlists/:id/videos", (req, res) => {
  const pid = Number(req.params.id);
  res.json(videos.filter((v) => v.playlist_id === pid));
});

// #136 T1: operator metadata correction. Mirrors the real patch_video —
// rejects a whitespace-only `song` with 400, clears an empty artist to
// NULL, and mutates the in-memory fixture so the dashboard's reload shows
// the corrected value (the E2E asserts the round-trip in the real browser).
app.patch("/api/v1/videos/:id", (req, res) => {
  const v = videos.find((x) => x.id === Number(req.params.id));
  if (!v) {
    res.status(404).end();
    return;
  }
  const body = req.body || {};
  if (typeof body.song === "string" && body.song.trim() === "") {
    res.status(400).end();
    return;
  }
  if (typeof body.song === "string") v.song = body.song.trim();
  if (typeof body.artist === "string") {
    v.artist = body.artist.trim() === "" ? null : body.artist.trim();
  }
  res.status(204).end();
});

// #242: a playlist's own volume + EQ. Mirrors the real handlers: GET
// answers the row's settings + the live generation, PUT validates
// (sp_core::audio_fx limits) and answers 204 with no body, an unknown
// playlist is 404. `/__mock/playlist-audio` reads every PUT sent
// (`{id, body, at, done}`: when it arrived and when it was answered, the
// mock's ms clock), the LAST body (`last`, #278: the panel sends live) and
// the stored settings; `/__mock/playlist-audio-reset` clears them all and
// both delays, `/__mock/playlist-audio-set {id, fx}` seeds a row.
const AUDIO_KINDS = ["high_pass", "low_shelf", "peak", "high_shelf", "low_pass"];
let playlistAudio = new Map();
let playlistAudioPuts = [];
// How long GET …/audio waits before it answers (`/__mock/playlist-audio-delay`).
let playlistAudioDelayMs = 0;
// #278: how long PUT …/audio waits before it answers
// (`/__mock/playlist-audio-put-delay {ms}`): a slow server, to prove the
// panel never has two requests in flight.
let playlistAudioPutDelayMs = 0;
// #278: a status every PUT …/audio answers instead of the real one
// (`/__mock/playlist-audio-put-status {status}`, 0 = off): a failing server.
let playlistAudioPutStatus = 0;
// Bumped by every reset: a delayed PUT that arrived before a reset (a test
// that ended while its request waited) answers but stores nothing after it.
let playlistAudioEpoch = 0;
function playlistAudioOf(id) {
  return playlistAudio.get(id) ?? { gain_db: 0, eq: [], generation: 0 };
}
function playlistAudioRefusal(body) {
  if (body === null || typeof body !== "object" || Array.isArray(body)) {
    return "audio body: expected an object";
  }
  for (const key of Object.keys(body)) {
    if (key !== "gain_db" && key !== "eq") return `audio body: unknown field \`${key}\``;
  }
  const gain = body.gain_db ?? 0;
  if (typeof gain !== "number" || gain < -30 || gain > 12) {
    return `audio_gain_db ${gain} is outside -30..=12 dB`;
  }
  const eq = body.eq ?? [];
  if (!Array.isArray(eq)) return "audio body: eq is no list";
  if (eq.length > 8) return `audio_eq has ${eq.length} bands, at most 8`;
  for (const [i, b] of eq.entries()) {
    if (!AUDIO_KINDS.includes(b.kind)) return `audio body: band ${i} kind ${b.kind}`;
    if (!(b.freq_hz >= 20 && b.freq_hz <= 20000)) {
      return `audio_eq band ${i}: freq_hz ${b.freq_hz} is outside 20..=20000 Hz`;
    }
    const g = b.gain_db ?? 0;
    if (!(g >= -30 && g <= 12)) return `audio_eq band ${i}: gain_db ${g} is outside -30..=12 dB`;
    const q = b.q ?? Math.SQRT1_2;
    if (!(q >= 0.1 && q <= 10)) return `audio_eq band ${i}: q ${q} is outside 0.1..=10`;
  }
  return null;
}
app.get("/api/v1/playlists/:id/audio", async (req, res) => {
  const id = Number(req.params.id);
  if (playlistAudioDelayMs > 0) {
    await new Promise((resolve) => setTimeout(resolve, playlistAudioDelayMs));
  }
  if (!playlists.some((p) => p.id === id)) {
    res.status(404).end();
    return;
  }
  // #355 / #358: as the server — the node's profile, the set this playlist
  // plays, the values that play (under PP: the edit made here, else PP's
  // copy, else the row) and PP's copy.
  const activeProfile = fxProfile(settings.audio_fx_profile);
  const copy = playlistFxPp.get(id) ?? null;
  const edit = playlistFxPpEdit.get(id) ?? null;
  const working = activeProfile === "pp" ? (edit ?? copy) : null;
  const row = playlistAudioOf(id);
  res.json({
    gain_db: working ? working.gain_db : row.gain_db,
    eq: working ? working.eq : row.eq,
    generation: row.generation,
    active_profile: activeProfile,
    source: working ? "pp" : "snv",
    edited: activeProfile === "pp" && edit !== null,
    pp: copy,
  });
});
app.put("/api/v1/playlists/:id/audio", async (req, res) => {
  const id = Number(req.params.id);
  const put = { id, body: req.body, at: Date.now(), done: null };
  playlistAudioPuts.push(put);
  const epoch = playlistAudioEpoch;
  if (playlistAudioPutDelayMs > 0) {
    await new Promise((resolve) => setTimeout(resolve, playlistAudioPutDelayMs));
  }
  if (epoch !== playlistAudioEpoch) {
    res.status(204).end();
    return;
  }
  put.done = Date.now();
  if (playlistAudioPutStatus > 0) {
    res.status(playlistAudioPutStatus).type("text/plain").send("mock failure");
    return;
  }
  const refusal = playlistAudioRefusal(req.body);
  if (refusal) {
    res.status(400).type("text/plain").send(refusal);
    return;
  }
  if (!playlists.some((p) => p.id === id)) {
    res.status(404).end();
    return;
  }
  const eq = (req.body.eq ?? []).map((b) => ({
    kind: b.kind,
    freq_hz: b.freq_hz,
    gain_db: b.gain_db ?? 0,
    q: b.q ?? Math.SQRT1_2,
    enabled: b.enabled ?? true,
  }));
  // #358: a save made under a profile switched since the load is refused.
  if (
    req.query.profile !== undefined &&
    fxProfile(String(req.query.profile)) !== fxProfile(settings.audio_fx_profile)
  ) {
    res.status(409).type("text/plain").send("the playlist sound profile switched since the load");
    return;
  }
  // #358: under `pp` the edit is written (it plays), SNV's own row stays.
  const generation = playlistAudioOf(id).generation + 1;
  if (fxProfile(settings.audio_fx_profile) === "pp") {
    playlistFxPpEdit.set(id, { gain_db: req.body.gain_db ?? 0, eq });
    playlistAudio.set(id, { ...playlistAudioOf(id), generation });
  } else {
    playlistAudio.set(id, { gain_db: req.body.gain_db ?? 0, eq, generation });
  }
  res.status(204).end();
});
app.get("/__mock/playlist-audio", (_req, res) => {
  res.json({
    puts: playlistAudioPuts,
    last: playlistAudioPuts.length > 0 ? playlistAudioPuts[playlistAudioPuts.length - 1].body : null,
    stored: Object.fromEntries(playlistAudio),
    pp_edit: Object.fromEntries(playlistFxPpEdit),
  });
});
// #355: PP's copies (profile `pp`) and their receipt, as SNV stores a push
// (`/__mock/playlist-fx-pp {copies: {<id>: {gain_db, eq}}, received_at_ms,
// unmatched}`; `/__mock/playlist-audio-reset` clears them too).
let playlistFxPp = new Map();
let playlistFxPpReceipt = null;
// #358: the edits made under the PP profile (`pp_edit`).
let playlistFxPpEdit = new Map();
app.post("/__mock/playlist-fx-pp", (req, res) => {
  const { copies = {}, received_at_ms = Date.now(), unmatched = [] } = req.body ?? {};
  playlistFxPp = new Map(
    Object.entries(copies).map(([id, fx]) => [
      Number(id),
      { gain_db: fx.gain_db ?? 0, eq: fx.eq ?? [], received_at_ms, from_node: "pp" },
    ]),
  );
  playlistFxPpReceipt = { received_at_ms, from_node: "pp", unmatched };
  res.status(204).end();
});
app.post("/__mock/playlist-audio-reset", (_req, res) => {
  playlistAudio = new Map();
  playlistFxPp = new Map();
  playlistFxPpReceipt = null;
  playlistFxPpEdit = new Map();
  playlistAudioPuts = [];
  playlistAudioDelayMs = 0;
  playlistAudioPutDelayMs = 0;
  playlistAudioPutStatus = 0;
  playlistAudioEpoch += 1;
  res.status(204).end();
});
app.post("/__mock/playlist-audio-delay", (req, res) => {
  playlistAudioDelayMs = Number(req.body.ms) || 0;
  res.status(204).end();
});
app.post("/__mock/playlist-audio-put-delay", (req, res) => {
  playlistAudioPutDelayMs = Number(req.body.ms) || 0;
  res.status(204).end();
});
app.post("/__mock/playlist-audio-put-status", (req, res) => {
  playlistAudioPutStatus = Number(req.body.status) || 0;
  res.status(204).end();
});
app.post("/__mock/playlist-audio-set", (req, res) => {
  const { id, fx } = req.body;
  playlistAudio.set(Number(id), { gain_db: fx.gain_db ?? 0, eq: fx.eq ?? [], generation: 1 });
  res.status(204).end();
});

// Playlist sync
app.post("/api/v1/playlists/:id/sync", (_req, res) => {
  res.json({ status: "syncing" });
});

// Live-setlist state (custom-kind playlists). In-memory; survives within
// a single mock-api process so the /live page persistence test (#39)
// reloads and finds the items still there. Tests that need a clean slate
// POST to `/__mock/live-reset`.
let liveItems = [];

function makeLiveRow(video_id, position) {
  // Look up the source video from the catalog if available so the row
  // matches the dashboard's expectations (song / artist labels).
  const v = videos.find((x) => x.id === video_id);
  return {
    video_id,
    youtube_id: v?.youtube_id || `yt-${video_id}`,
    song: v?.title || `Song ${video_id}`,
    artist: v?.artist || "Mock Artist",
    position,
    has_lyrics: true,
  };
}

app.get("/api/v1/playlists/:id/items", (req, res) => {
  if (Number(req.params.id) === 184) {
    res.json([...liveItems]);
    return;
  }
  res.json([]);
});

app.post("/api/v1/playlists/:id/items", (req, res) => {
  const id = Number(req.params.id);
  const { video_id } = req.body || {};
  if (id !== 184 || typeof video_id !== "number") {
    res.status(400).json({ error: "expected ytlive playlist + video_id" });
    return;
  }
  if (liveItems.some((r) => r.video_id === video_id)) {
    res.json({ status: "already_present" });
    return;
  }
  const position = liveItems.length + 1;
  liveItems.push(makeLiveRow(video_id, position));
  res.json({ status: "added", position });
});

app.delete("/api/v1/playlists/:id/items/:vid", (req, res) => {
  const id = Number(req.params.id);
  const vid = Number(req.params.vid);
  if (id !== 184) {
    res.status(404).json({ error: "no such playlist" });
    return;
  }
  liveItems = liveItems.filter((r) => r.video_id !== vid);
  // Re-compact positions so the UI shows 1..N contiguous.
  liveItems = liveItems.map((r, idx) => ({ ...r, position: idx + 1 }));
  res.status(204).end();
});

// Every play-video the dashboard sent, in order (`GET /__mock/play-video-calls`,
// cleared by `/__mock/dabing-reset`).
let playVideoCalls = [];
app.post("/api/v1/playlists/:id/play-video", (req, res) => {
  const playlist_id = Number(req.params.id);
  const video_id = Number(req.body && req.body.video_id);
  const item_id = req.body?.item_id;
  playVideoCalls.push({ playlist_id, video_id, ...(item_id === undefined ? {} : { item_id }) });
  // #300: the Dabing playlist plays every video of the Dabing section (the
  // server's `models_dabing::dabing_video_membership`), whatever playlist the
  // video belongs to, and refuses any other (404); a row not downloaded yet
  // answers 409, as the server's. It is played OFF program, so the dashboard
  // is told what the server's engine tells it: the pipeline decodes
  // (`WaitingForScene` + transport `Playing`) and its song.
  if (playlist_id === DABING_PLAYLIST_ID) {
    const row = dubRows.find((r) => r.video_id === video_id);
    if (!row) {
      res.status(404).type("text/plain").send("video not in the Dabing section");
      return;
    }
    if (!row.playable) {
      res.status(409).type("text/plain").send("video not normalized");
      return;
    }
    playingOffAir.add(playlist_id);
    broadcastPlaybackState(playlist_id, "WaitingForScene", "Playing");
    const song = JSON.stringify({
      type: "NowPlaying",
      data: {
        playlist_id,
        video_id,
        song: row.title,
        artist: "",
        position_ms: 0,
        duration_ms: 200000,
      },
    });
    for (const ws of wsClients) sendLive(ws, song);
    res.status(204).end();
    return;
  }
  // #362: a presentation's tile plays off program, as the server's engine
  // tells it (the page's ⏮ / ⏭ step from the tile that plays).
  const pres = presentations.get(playlist_id);
  const presItem = pres && pres.items.find((i) => i.video_id === video_id && (item_id === undefined || i.id === item_id));
  if (pres && !presItem) return res.status(404).type("text/plain").send("no such item");
  // #415: without a page host the tap on a page is refused
  // (sp_core::web_page::NO_HOST_SK).
  if (presItem?.kind === "web" && !presWebHost) return res.status(409).type("text/plain").send("Webové stránky sa zatiaľ nedajú prehrať.");
  if (presItem) {
    playingOffAir.add(playlist_id);
    broadcastPlaybackState(playlist_id, "WaitingForScene", "Playing");
    // #376: the server plays from the item's start point; the bar is the
    // whole file's.
    tellPresentation(playlist_id, presItem, presItem.start_ms ?? 0);
    res.status(204).end();
    return;
  }
  // Any other playlist: a no-op for the mock — the WS interval already streams
  // NowPlaying updates, so the dashboard sees activity without us replaying.
  res.status(204).end();
});
// #362: presentations, as the server (`api/presentations.rs`): a presentation
// is a playlist of kind `presentation` (listed in /api/v1/playlists too); an
// upload goes in parts of `chunk_size` (8 MiB) and its item appears at
// `done` (the server imports it in the background; the mock at once, with
// the kind read from the file's MIME type). `/__mock/presentations-reset`
// clears them; `/__mock/presentations` shows the parts each upload got.
const PRES_CHUNK = 8 * 1024 * 1024;
let presentations = new Map(); // id -> {name, items: [{id, video_id, kind, title, source_name, duration_ms, ready}]}
let presUploads = new Map(); // uid -> {id, name, size, got: Set, bytes}
let presNext = 7000;
let presRenames = []; // {item, title} per rename, for the specs
let presThumbAsks = []; // item ids whose thumbnail the page asked
// #372: `/__mock/presentations-part-delay {name, ms}` holds every part answer
// of the upload with that file name (a slow first file).
let presPartDelay = null;
function presOf(req, res) {
  const p = presentations.get(Number(req.params.id));
  if (!p) res.status(404).type("text/plain").send("no such presentation");
  return p;
}
// #376: what each presentation plays, so a seek (paused or not) is told to the
// dashboard as the server tells it.
const presPlaying = new Map();
function tellPresentation(playlist_id, item, position_ms) {
  presPlaying.set(playlist_id, item);
  const now = JSON.stringify({
    type: "NowPlaying",
    data: { playlist_id, video_id: item.video_id, song: item.title, artist: "", position_ms, duration_ms: item.duration_ms ?? 7200000 },
  });
  for (const ws of wsClients) sendLive(ws, now);
}
// An item's points and fade (`sp_core::presentation_trim::Trim::checked`).
app.put("/api/v1/presentations/:id/items/:item/trim", (req, res) => {
  const it = presOf(req, res)?.items.find((i) => i.id === Number(req.params.item));
  if (res.headersSent) return;
  if (!it) return res.status(404).type("text/plain").send("no such item");
  if (it.kind === "image" || it.kind === "web") return res.status(400).type("text/plain").send("a picture has no start or end");
  const start = req.body?.start_ms ?? 0;
  const end = req.body?.end_ms ?? it.duration_ms;
  if (end > it.duration_ms || start >= it.duration_ms) return res.status(400).type("text/plain").send("a point lies outside the item");
  if (start >= end) return res.status(400).type("text/plain").send("the start must be before the end");
  it.start_ms = start > 0 ? start : null;
  it.end_ms = end < it.duration_ms ? end : null;
  res.status(204).end();
});
// The first presentation's first item once more: one file twice is one video
// and two items.
app.post("/__mock/presentation-twin", (_req, res) => {
  const [p] = presentations.values();
  p.items.push({ ...p.items[0], id: presNext++ });
  res.status(204).end();
});
app.put("/api/v1/presentations/:id/items/:item/fade", (req, res) => {
  const it = presOf(req, res)?.items.find((i) => i.id === Number(req.params.item));
  if (res.headersSent) return;
  if (!it) return res.status(404).type("text/plain").send("no such item");
  const ms = req.body?.fade_ms;
  if (it.kind === "image" || it.kind === "web" || !Number.isInteger(ms) || ms < 0 || ms > 10000) return res.status(400).type("text/plain").send("the fade is 10 s at most");
  it.fade_ms = ms;
  res.status(204).end();
});
// #392 gap 2: as the server — an item's own transition into it, `null` (or
// left out) = the presentation's, 0..5000 ms; strict body.
app.put("/api/v1/presentations/:id/items/:item/transition", (req, res) => {
  const it = presOf(req, res)?.items.find((i) => i.id === Number(req.params.item));
  if (res.headersSent) return;
  if (!it) return res.status(404).type("text/plain").send("no such item");
  const body = req.body ?? {};
  const keys = Object.keys(body);
  const ms = body.xfade_ms ?? null;
  const ok = keys.every((k) => k === "xfade_ms") && (ms === null || (Number.isInteger(ms) && ms >= 0 && ms <= 5000));
  if (!ok) return res.status(400).type("text/plain").send("the transition is 5 s at most");
  it.xfade_ms = ms;
  res.status(204).end();
});
// #392 gap 5: as the server — a video's end holds its last picture; a
// photo stands anyway, a sound has a black picture (400); strict body.
// #392 gap 3: as the server — how an item's pictures are placed, a photo's
// and a video's alike (`fit` | `fill` | `stretch`); strict body, the Slovak
// refusal (sp_core::presentation_trim::PLACE_REFUSAL) for any other text.
app.put("/api/v1/presentations/:id/items/:item/fit", (req, res) => {
  const it = presOf(req, res)?.items.find((i) => i.id === Number(req.params.item));
  if (res.headersSent) return;
  if (!it) return res.status(404).type("text/plain").send("no such item");
  const body = req.body ?? {};
  if (Object.keys(body).join() !== "fit" || typeof body.fit !== "string") {
    return res.status(400).type("text/plain").send("body: fit must be a text");
  }
  if (!["fit", "fill", "stretch"].includes(body.fit)) {
    return res.status(400).type("text/plain").send("Prispôsobenie je fit, fill alebo stretch.");
  }
  it.fit = body.fit;
  res.status(204).end();
});
app.put("/api/v1/presentations/:id/items/:item/end", (req, res) => {
  const it = presOf(req, res)?.items.find((i) => i.id === Number(req.params.item));
  if (res.headersSent) return;
  if (!it) return res.status(404).type("text/plain").send("no such item");
  const body = req.body ?? {};
  if (it.kind === "image" || it.kind === "web") return res.status(400).type("text/plain").send("a picture stands until the next tap");
  if (it.kind === "audio") return res.status(400).type("text/plain").send("a sound has no picture to hold");
  if (Object.keys(body).join() !== "hold" || typeof body.hold !== "boolean") {
    return res.status(400).type("text/plain").send("hold must be true or false");
  }
  it.end_hold = body.hold;
  res.status(204).end();
});
app.get("/api/v1/presentations", (_req, res) => {
  res.json([...presentations.entries()].map(([id, p]) => ({ id, name: p.name, items: p.items.length })));
});
app.post("/api/v1/presentations", (req, res) => {
  const name = String(req.body?.name ?? "").trim();
  if (!name) return res.status(400).type("text/plain").send("the name must be 1 to 200 characters");
  if (playlists.some((p) => p.name === name)) {
    return res.status(409).type("text/plain").send("a playlist of that name exists");
  }
  const id = presNext++;
  presentations.set(id, { name, items: [], slideshow: { ...SLIDESHOW_OFF } });
  playlists.push({
    id,
    name,
    youtube_url: "",
    ndi_output_name: `SP-pres${id}`,
    playback_mode: "single",
    is_active: true,
    kind: "presentation",
    created_at: "2026-01-01 00:00:00",
    updated_at: "2026-01-01 00:00:00",
  });
  res.status(201).json({ id });
});
app.get("/api/v1/presentations/:id", (req, res) => {
  const p = presOf(req, res);
  if (!p) return;
  res.json({
    id: Number(req.params.id),
    name: p.name,
    items: p.items.map((it, position) => ({ ...it, position, ready: it.kind === "web" ? presWebHost : it.ready })),
    imports: [],
    slideshow: p.slideshow,
    web_host: presWebHost,
  });
});
// #378: the slideshow, as the server (`sp_core::presentation_slideshow`):
// the whole settings replaced, 400 with the server's text out of range.
const SLIDESHOW_OFF = { on: false, slide_ms: 5000, fade_ms: 1000, loop: false };
let presSlideshowPuts = [];
app.put("/api/v1/presentations/:id/slideshow", (req, res) => {
  const p = presOf(req, res);
  if (!p) return;
  const b = req.body ?? {};
  const keys = Object.keys(b).sort().join(",");
  const ints = [b.slide_ms, b.fade_ms].every((v) => Number.isInteger(v) && v >= 0);
  if (keys !== "fade_ms,loop,on,slide_ms" || !ints || typeof b.on !== "boolean" || typeof b.loop !== "boolean") {
    return res.status(400).type("text/plain").send("bad body");
  }
  if (b.slide_ms < 1000 || b.slide_ms > 3600000) return res.status(400).type("text/plain").send("a photo stands 1 s to 1 h");
  if (b.fade_ms > 5000 || b.fade_ms >= b.slide_ms) {
    return res.status(400).type("text/plain").send("the crossfade is at most 5 s and shorter than a photo's time");
  }
  p.slideshow = { on: b.on, slide_ms: b.slide_ms, fade_ms: b.fade_ms, loop: b.loop };
  presSlideshowPuts.push({ id: Number(req.params.id), ...p.slideshow });
  res.status(204).end();
});
// #378: the item playing in presentation `playlist_id` ended by itself; the
// server's engine then plays the next one (`slideshow::next_after`): by
// position, the first again after the last with loop on, nothing with the
// slideshow off. Answers what plays now (null = nothing followed).
app.post("/__mock/presentation-ended", (req, res) => {
  const playlist_id = Number(req.body?.playlist_id);
  const pres = presentations.get(playlist_id);
  const now = presPlaying.get(playlist_id);
  if (!pres || !now) return res.status(404).type("text/plain").send("nothing plays");
  const at = pres.items.findIndex((i) => i.id === now.id);
  const show = pres.slideshow;
  let next = show.on && at >= 0 ? pres.items[at + 1] : undefined;
  if (show.on && at >= 0 && !next && show.loop) next = pres.items[0];
  if (!next) {
    presPlaying.delete(playlist_id);
    playingOffAir.delete(playlist_id);
    broadcastPlaybackState(playlist_id, "Idle", "Idle");
    return res.json({ next: null });
  }
  tellPresentation(playlist_id, next, next.start_ms ?? 0);
  res.json({ next: next.id });
});
app.post("/api/v1/presentations/:id/uploads", (req, res) => {
  if (!presOf(req, res)) return;
  // The server reads `size` as a u64: `68.0` is refused (serde), as here.
  if (!/"size"\s*:\s*\d+\s*[,}]/.test(req.rawBody ?? "")) {
    return res.status(400).type("text/plain").send("size: invalid type: floating point, expected u64");
  }
  const size = Number(req.body?.size);
  if (!(size >= 1)) return res.status(400).type("text/plain").send("the size must be 1 byte to 4 GiB");
  const uid = `u${presNext++}`;
  presUploads.set(uid, { id: Number(req.params.id), name: req.body.name, size, got: new Set(), type: "" });
  res.json({ upload_id: uid, chunk_size: PRES_CHUNK, parts: Math.max(1, Math.ceil(size / PRES_CHUNK)) });
});
app.put(
  "/api/v1/presentations/:id/uploads/:uid/:n",
  express.raw({ type: () => true, limit: PRES_CHUNK + 1024 }),
  (req, res) => {
    // #377: a part for a deleted presentation is a 404, as on the server.
    if (!presOf(req, res)) return;
    const up = presUploads.get(req.params.uid);
    if (!up) return res.status(404).type("text/plain").send("no such upload");
    const n = Number(req.params.n);
    const want = Math.min(PRES_CHUNK, up.size - n * PRES_CHUNK);
    if (!(want > 0) || req.body.length !== want) {
      return res.status(400).type("text/plain").send("the part does not fit the announced size");
    }
    up.got.add(n);
    up.type = req.get("content-type") || up.type;
    if (presPartDelay && presPartDelay.name === up.name) {
      setTimeout(() => res.status(204).end(), presPartDelay.ms);
      return;
    }
    res.status(204).end();
  },
);
app.post("/api/v1/presentations/:id/uploads/:uid/done", (req, res) => {
  const p = presOf(req, res);
  if (!p) return;
  const up = presUploads.get(req.params.uid);
  if (!up) return res.status(404).type("text/plain").send("no such upload");
  const parts = Math.max(1, Math.ceil(up.size / PRES_CHUNK));
  if (up.got.size !== parts) return res.status(400).type("text/plain").send(`${parts - up.got.size} part(s) missing`);
  presUploads.delete(req.params.uid);
  const ext = up.name.split(".").pop().toLowerCase();
  const kind = ["png", "jpg", "jpeg", "webp", "heic"].includes(ext) ? "image" : ["mp3", "wav", "m4a", "flac"].includes(ext) ? "audio" : "video";
  const title = up.name.includes(".") ? up.name.slice(0, up.name.lastIndexOf(".")) : up.name;
  p.items.push({ id: presNext++, video_id: presNext++, kind, title, source_name: up.name, duration_ms: kind === "image" ? 7200000 : 65000, ready: true, start_ms: null, end_ms: null, fade_ms: 1000, xfade_ms: null, end_hold: false, fit: "fit" });
  res.status(202).end();
});
app.post("/api/v1/presentations/:id/youtube", (req, res) => {
  const p = presOf(req, res);
  if (!p) return;
  const url = String(req.body?.url ?? "");
  if (!/youtu\.?be/.test(url)) return res.status(400).type("text/plain").send("URL does not look like a YouTube video link");
  const item = { id: presNext++, video_id: presNext++, kind: "youtube", title: "Mock YouTube video", source_name: url, duration_ms: 180000, ready: false, start_ms: null, end_ms: null, fade_ms: 1000, xfade_ms: null, end_hold: false, fit: "fit" };
  p.items.push(item);
  res.status(201).json({ item_id: item.id, video_id: item.video_id, title: item.title });
});
// #415: a web page as an item (`api/presentations_web.rs`): the limits and
// texts of `sp_core::web_page`, and "this PC" for its loopback and one name
// (`tento-pocitac.test`) that stands for a name resolving to it.
// `/__mock/web-host {on}` says whether the server has a page host; the reset
// turns it off.
let presWebHost = false;
app.post("/__mock/web-host", (req, res) => {
  presWebHost = !!req.body?.on;
  res.status(204).end();
});
// #415: the pages in the operator's hand (`api/web_page_view.rs`). A page is
// a plain picture that turns from red to green with a click (or with the
// mouse button going up). `state`/`reason`
// are what the server tells of every page, in the views and in the health row
// of the presentation that plays one: `/__mock/web-page {state, reason}` sets
// them, with `{drop: true}` every view's line breaks, with `{broken: true}`
// each gets a picture that is none, with `{marked, cut?}` that text is marked in
// the page, with `{ask}` (null = over) the page asks that; a GET shows what the pages were given.
const WEB_RED = Buffer.from("/9j/4AAQSkZJRgABAQAAAQABAAD/2wBDAA0JCgsKCA0LCgsODg0PEyAVExISEyccHhcgLikxMC4pLSwzOko+MzZGNywtQFdBRkxOUlNSMj5aYVpQYEpRUk//2wBDAQ4ODhMREyYVFSZPNS01T09PT09PT09PT09PT09PT09PT09PT09PT09PT09PT09PT09PT09PT09PT09PT09PT0//wAARCAAYAEADASIAAhEBAxEB/8QAFQABAQAAAAAAAAAAAAAAAAAAAAX/xAAUEAEAAAAAAAAAAAAAAAAAAAAA/8QAFgEBAQEAAAAAAAAAAAAAAAAAAAUG/8QAFBEBAAAAAAAAAAAAAAAAAAAAAP/aAAwDAQACEQMRAD8AhgJbeAAAAAAAAAAAAAAP/9k=", "base64");
const WEB_GREEN = Buffer.from("/9j/4AAQSkZJRgABAQAAAQABAAD/2wBDAA0JCgsKCA0LCgsODg0PEyAVExISEyccHhcgLikxMC4pLSwzOko+MzZGNywtQFdBRkxOUlNSMj5aYVpQYEpRUk//2wBDAQ4ODhMREyYVFSZPNS01T09PT09PT09PT09PT09PT09PT09PT09PT09PT09PT09PT09PT09PT09PT09PT09PT0//wAARCAAYAEADASIAAhEBAxEB/8QAFQABAQAAAAAAAAAAAAAAAAAAAAH/xAAUEAEAAAAAAAAAAAAAAAAAAAAA/8QAFQEBAQAAAAAAAAAAAAAAAAAAAAb/xAAUEQEAAAAAAAAAAAAAAAAAAAAA/9oADAMBAAIRAxEAPwCAJ1KAAAAAAAAAAAAAAP/Z", "base64");
let webPage = { state: "ready", reason: null };
let webSaid = []; // {item, ...message}, without the confirmations
let webOpens = 0;
let webAsk = null; // what the page asks: {ask, server, kind, text, …}
const webViews = new Set();
const webAsks = () => {
  for (const ws of webViews) ws.send(JSON.stringify(webAsk ? { type: "ask", ...webAsk } : { type: "ask_over" }));
};
const webTell = (ws) =>
  ws.send(JSON.stringify({ type: "page", width: ws.page.width, height: ws.page.height, ...webPage }));
app.get("/__mock/web-page", (_req, res) => res.json({ said: webSaid, logouts: webLogouts, opens: webOpens, open: [...webViews].map((ws) => ws.item) }));
app.post("/__mock/web-page", (req, res) => {
  const { state, reason, drop, broken, marked, cut, ask } = req.body ?? {};
  if (ask !== undefined) {
    webAsk = ask;
    webAsks();
    return res.status(204).end();
  }
  if (marked !== undefined) {
    for (const ws of webViews) ws.send(JSON.stringify({ type: "marked", text: marked, cut: !!cut }));
    return res.status(204).end();
  }
  if (state) webPage = { state, reason: reason ?? null };
  for (const ws of [...webViews]) drop ? ws.terminate() : broken ? ws.send(Buffer.from("no picture")) : webTell(ws);
  res.status(204).end();
});
// A file for the page's question (`api/web_page_files.rs`); `/__mock/web-page
// {ask: {…, refuse}}` refuses it with that text.
let webFiles = 0;
app.post("/api/v1/presentations/:id/items/:item/web-page/files", (req, res) => {
  let bytes = 0;
  req.on("data", (part) => (bytes += part.length));
  req.on("end", () => {
    const refuse = webAsk?.kind !== "file" || Number(req.query.ask) !== webAsk.ask ? "Stránka už na súbor nečaká." : webAsk.refuse;
    if (refuse) return res.status(409).type("text/plain").send(refuse);
    webFiles += 1;
    webSaid.push({ item: Number(req.params.item), type: "file", text: String(req.query.name), count: bytes });
    res.json({ file: webFiles });
  });
});
// Signing out of every page; the GET above counts them.
let webLogouts = 0;
app.post("/api/v1/web-pages/logout", (_req, res) => {
  webLogouts += 1;
  res.status(204).end();
});
function presWebRows() {
  const row = (playlist_id, playing) => ({ ...NDI_HEALTH_DEFAULT[2], playlist_id, ...playing });
  return [...presPlaying].flatMap(([playlist_id, item]) => {
    if (item.kind === "web") return [row(playlist_id, { web_page: { item_id: item.id, ...webPage } })];
    if (item.kind !== "ndi") return [];
    return [row(playlist_id, { ndi_input: { item_id: item.id, source: item.ndi_input.source || (item.ndi_input.dante ? "Dante" : item.ndi_input.vban.stream), shows: ndiShows, quiet: ndiQuiet } })];
  });
}
// One page is in the hand, as in `web_host/pages.rs`: while a view of it is
// open, and 5 s after the last one's line broke, not after a clean close.
const WEB_REJOIN_MS = 5000;
let webHand = null; // {item, until}
const webFree = (item) =>
  !webHand || webHand.item === item || (Date.now() >= webHand.until && ![...webViews].some((ws) => ws.item === webHand.item));
const webWss = new WebSocketServer({ noServer: true });
const WEB_VIEW_RE = /^\/api\/v1\/presentations\/(\d+)\/items\/(\d+)\/web-page\/view\.ws$/;
webWss.on("connection", (ws, page, item, click) => {
  Object.assign(ws, { page, item });
  if (click || webFree(item)) return webServe(ws, item);
  // It gets the hand once it is free; that it waits is said after 1.5 s.
  const reason = "Otvorená je iná stránka.";
  let tellAt = Date.now() + 1500;
  const look = setInterval(() => {
    if (webFree(item)) {
      clearInterval(look);
      webServe(ws, item);
    } else if (Date.now() >= tellAt) {
      ws.send(JSON.stringify({ type: "waiting", reason }));
      tellAt = Date.now() + 2000;
    }
  }, 250);
  ws.on("close", () => clearInterval(look));
});
function webServe(ws, item) {
  for (const other of [...webViews].filter((view) => view.item !== item)) {
    other.send(JSON.stringify({ type: "closed", reason: "Otvorená je iná stránka." }));
    other.close();
    webViews.delete(other);
  }
  webHand = { item, until: 0 };
  webViews.add(ws);
  webOpens += 1;
  let waits = false; // the last picture is not confirmed
  let next = WEB_RED;
  const push = () => {
    if (waits || !next) return;
    ws.send(next);
    [waits, next] = [true, null];
  };
  webTell(ws);
  if (webAsk) ws.send(JSON.stringify({ type: "ask", ...webAsk }));
  push();
  const tick = setInterval(() => webTell(ws), 2000);
  ws.on("message", (data) => {
    const said = JSON.parse(String(data));
    if (said.type === "here") return;
    if (said.type === "shown") waits = false;
    else webSaid.push({ item, ...said });
    if (said.type === "click" || said.type === "release") next = WEB_GREEN;
    if (said.type === "reload") next = WEB_RED;
    if (said.type === "answer" && said.ask === webAsk?.ask) {
      webAsk = null;
      webAsks();
    }
    push();
  });
  ws.on("close", (code) => {
    clearInterval(tick);
    // 1006: no close message came.
    if (webViews.delete(ws) && code === 1006 && webHand?.item === item) webHand.until = Date.now() + WEB_REJOIN_MS;
  });
}
const WEB_DEFAULTS = { width: 1920, height: 1080, zoom_percent: 100, gain_db: 0, keep_loaded: false, css: "" };
/** The page as stored, or null when it was refused. */
function presWebPage(body, res) {
  const refuse = (why) => (res.status(400).type("text/plain").send(why), null);
  const known = ["url", ...Object.keys(WEB_DEFAULTS)];
  if (typeof body?.url !== "string" || Object.keys(body).some((k) => !known.includes(k))) return refuse("body: bad page");
  const page = { ...WEB_DEFAULTS, ...body };
  if (!/^https?:\/\//i.test(page.url)) return refuse("Adresa musí začínať http:// alebo https://.");
  let url;
  try {
    url = new URL(page.url);
  } catch {
    return refuse("Adresa sa nedá prečítať.");
  }
  const local = /^(localhost|127\.0\.0\.1)$/.test(url.hostname) && Number(url.port) >= 1024 && url.port !== "8920";
  if (!local && /^(localhost|127\..*|tento-pocitac\.test)$/.test(url.hostname)) {
    return refuse("Adresa vedie na tento počítač. Program, ktorý na ňom beží, sa otvára len ako http://127.0.0.1:port (port od 1024, nie 8920).");
  }
  const size = (v, min, max) => Number.isInteger(v) && v >= min && v <= max && v % 2 === 0;
  if (!size(page.width, 320, 2560) || !size(page.height, 180, 1440)) {
    return refuse("Šírka je 320 až 2560 a výška 180 až 1440 bodov, obe párne.");
  }
  if (!Number.isInteger(page.zoom_percent) || page.zoom_percent < 25 || page.zoom_percent > 500) return refuse("Zväčšenie je 25 až 500 %.");
  if (!(page.gain_db >= -30 && page.gain_db <= 12)) return refuse("Hlasitosť je −30 až +12 dB.");
  if (page.css.trim().length > 8000 || /@import/i.test(page.css)) return refuse("CSS má najviac 8000 znakov a nesmie obsahovať @import.");
  return { ...page, url: url.href, css: page.css.trim() };
}
app.post("/api/v1/presentations/:id/web-pages", (req, res) => {
  const p = presOf(req, res);
  if (!p) return;
  const page = presWebPage(req.body?.page, res);
  if (!page) return;
  const title = String(req.body.title ?? "").trim() || new URL(page.url).hostname;
  const item = { id: presNext++, video_id: presNext++, kind: "web", title, source_name: "", duration_ms: null, ready: false, start_ms: null, end_ms: null, fade_ms: 1000, xfade_ms: null, end_hold: false, fit: "fit", web_page: page };
  p.items.push(item);
  res.status(201).json({ item_id: item.id, video_id: item.video_id, title });
});
app.put("/api/v1/presentations/:id/items/:item/web-page", (req, res) => {
  const p = presOf(req, res);
  if (!p) return;
  const page = presWebPage(req.body, res);
  if (!page) return;
  const it = p.items.find((i) => i.id === Number(req.params.item) && i.kind === "web");
  if (!it) return res.status(404).type("text/plain").send("no such web page");
  it.web_page = page;
  res.status(204).end();
});
// #415: a computer over NDI as an item (`api/presentations_ndi.rs`), the
// limits and texts of `sp_core::ndi_item`. `/__mock/ndi-sources {sources?,
// shows?, quiet?}` sets what the network has and what a playing one gives.
let ndiSources = [];
let ndiShows = "waiting";
let ndiQuiet = false;
app.get("/api/v1/ndi/sources", (_req, res) => res.json(ndiSources));
app.post("/__mock/ndi-sources", (req, res) => {
  ndiSources = req.body?.sources ?? ndiSources;
  ndiShows = req.body?.shows ?? ndiShows;
  ndiQuiet = req.body?.quiet ?? ndiQuiet;
  res.status(204).end();
});
const NDI_ITEM_DEFAULTS = { crop_left: 0, crop_top: 0, crop_right: 0, crop_bottom: 0, gain_db: 0, vban: null, dante: false };
/** The input as stored, or null when it was refused. */
function presNdiInput(body, res) {
  const refuse = (why) => (res.status(400).type("text/plain").send(why), null);
  const known = ["source", ...Object.keys(NDI_ITEM_DEFAULTS)];
  if (typeof body?.source !== "string" || Object.keys(body).some((k) => !known.includes(k))) return refuse("body: bad input");
  const input = { ...NDI_ITEM_DEFAULTS, ...body, source: body.source.trim() };
  if (input.dante) input.vban = null;
  if (input.vban) {
    const { stream = "", from = "", port = 6980 } = input.vban;
    input.vban = { stream: stream.trim(), from: from.trim(), port };
    const named = /^[ -~]{1,16}$/.test(input.vban.stream) && /^(\d+\.\d+\.\d+\.\d+)?$/.test(input.vban.from);
    if (!named || !(port >= 1024 && port <= 65535)) {
      return refuse("VBAN: názov prúdu má 1 až 16 znakov bez diakritiky, adresa je ako 10.77.9.1 alebo prázdna, port je 1024 až 65535.");
    }
  }
  if ((!input.source && !input.vban && !input.dante) || input.source.length > 200) return refuse("Zdroj je meno z NDI siete, najviac 200 znakov.");
  const cuts = [input.crop_left, input.crop_top, input.crop_right, input.crop_bottom];
  if (cuts.some((c) => !Number.isInteger(c) || c < 0 || c > 4096)) return refuse("Orezanie je 0 až 4096 bodov z každej strany.");
  if (!(input.gain_db >= -30 && input.gain_db <= 12)) return refuse("Hlasitosť je −30 až +12 dB.");
  return input;
}
app.post("/api/v1/presentations/:id/ndi-inputs", (req, res) => {
  const p = presOf(req, res);
  if (!p) return;
  const input = presNdiInput(req.body?.input, res);
  if (!input) return;
  const title = String(req.body.title ?? "").trim() || input.source || (input.dante ? "Dante" : input.vban.stream);
  const item = { id: presNext++, video_id: presNext++, kind: "ndi", title, source_name: "", duration_ms: null, ready: true, start_ms: null, end_ms: null, fade_ms: 1000, xfade_ms: null, end_hold: false, fit: "fit", ndi_input: input };
  p.items.push(item);
  res.status(201).json({ item_id: item.id, video_id: item.video_id, title });
});
app.put("/api/v1/presentations/:id/items/:item/ndi-input", (req, res) => {
  const p = presOf(req, res);
  if (!p) return;
  const input = presNdiInput(req.body, res);
  if (!input) return;
  const it = p.items.find((i) => i.id === Number(req.params.item) && i.kind === "ndi");
  if (!it) return res.status(404).type("text/plain").send("no such NDI input");
  it.ndi_input = input;
  res.status(204).end();
});
app.put("/api/v1/presentations/:id/order", (req, res) => {
  const p = presOf(req, res);
  if (!p) return;
  const order = req.body?.items ?? [];
  const have = p.items.map((i) => i.id).sort();
  if (JSON.stringify([...order].sort()) !== JSON.stringify(have)) {
    return res.status(400).type("text/plain").send("the order must name every item once");
  }
  p.items = order.map((id) => p.items.find((i) => i.id === id));
  res.status(204).end();
});
// The page renames a tile in place (the server's 1..=200 characters rule).
app.patch("/api/v1/presentations/:id/items/:item", (req, res) => {
  const p = presOf(req, res);
  if (!p) return;
  const title = String(req.body?.title ?? "").trim();
  if (title.length < 1 || title.length > 200) return res.status(400).type("text/plain").send("the title must be 1 to 200 characters");
  const it = p.items.find((i) => i.id === Number(req.params.item));
  if (!it) return res.status(404).type("text/plain").send("no such item");
  it.title = title;
  presRenames.push({ item: it.id, title });
  res.status(204).end();
});
// #380: the seek bar's pictures. A strip is ten numbered blocks (strip 3 reads
// 30 to 39), the exact picture one green block; SVG for the server's JPEG.
// `/__mock/scrub {delay_ms, none}` holds the answers, or gives 204 (no picture);
// `GET /__mock/scrub` lists the asks, both cleared by the next POST.
let scrub = { delay_ms: 0, none: false, asks: [] };
app.post("/__mock/scrub", (req, res) => {
  scrub = { delay_ms: req.body?.delay_ms ?? 0, none: !!req.body?.none, asks: [] };
  res.status(204).end();
});
app.get("/__mock/scrub", (_req, res) => res.json(scrub.asks));
function scrubPicture(req, res, width, height, body) {
  scrub.asks.push(req.path.split("/videos/")[1]);
  const none = scrub.none;
  setTimeout(() => {
    if (none) return res.status(204).end();
    res.type("image/svg+xml").send(`<svg xmlns="http://www.w3.org/2000/svg" width="${width}" height="${height}" font-family="sans-serif">${body}</svg>`);
  }, scrub.delay_ms);
}
app.get("/api/v1/videos/:id/scrub/at/:ms", (req, res) => {
  const s = Number(req.params.ms) / 1000;
  scrubPicture(req, res, 640, 360, `<rect width="640" height="360" fill="#0a5c36"/><text x="40" y="200" font-size="90" fill="#fff">${s} s</text>`);
});
app.get("/api/v1/videos/:id/scrub/:strip", (req, res) => {
  const block = (_, i) => {
    const n = Number(req.params.strip) * 10 + i;
    return `<rect x="${i * 192}" width="192" height="108" fill="hsl(${n * 3.6},60%,35%)"/><text x="${i * 192 + 60}" y="72" font-size="56" fill="#fff">${n}</text>`;
  };
  scrubPicture(req, res, 1920, 108, Array.from({ length: 10 }, block).join(""));
});
// A tile's thumbnail: a sound has none (404), an item not made yet neither,
// a picture / video gets a small PNG (the server's is a JPEG).
const PRES_THUMB = Buffer.from(
  "iVBORw0KGgoAAAANSUhEUgAAABAAAAAJCAIAAAC0SDtlAAAAE0lEQVR4nGPQsOkhCTGMahgUGgAXxYcBGMb6PgAAAABJRU5ErkJggg==",
  "base64",
);
app.get("/api/v1/presentations/:id/items/:item/thumb", (req, res) => {
  const p = presOf(req, res);
  if (!p) return;
  const it = p.items.find((i) => i.id === Number(req.params.item));
  if (!it) return res.status(404).type("text/plain").send("no such item");
  if (it.kind === "audio") return res.status(404).type("text/plain").send("a sound has no picture");
  if (it.kind === "web") return res.status(404).type("text/plain").send("a web page has no thumbnail");
  if (!it.ready) return res.status(404).type("text/plain").send("the item is not made yet");
  presThumbAsks.push(it.id);
  res.type("image/png").send(PRES_THUMB);
});
app.delete("/api/v1/presentations/:id/items/:item", (req, res) => {
  const p = presOf(req, res);
  if (!p) return;
  const before = p.items.length;
  p.items = p.items.filter((i) => i.id !== Number(req.params.item));
  if (p.items.length === before) return res.status(404).type("text/plain").send("no such item");
  res.status(204).end();
});
app.get("/__mock/presentations", (_req, res) => {
  res.json({
    presentations: Object.fromEntries(presentations),
    renames: presRenames,
    thumbAsks: presThumbAsks,
    slideshowPuts: presSlideshowPuts,
  });
});
app.post("/__mock/presentations-reset", (_req, res) => {
  for (const id of presentations.keys()) {
    const i = playlists.findIndex((p) => p.id === id);
    if (i >= 0) playlists.splice(i, 1);
  }
  presentations = new Map();
  presPlaying.clear();
  presUploads = new Map();
  presRenames = [];
  presSlideshowPuts = [];
  presThumbAsks = [];
  presPartDelay = null;
  presWebHost = false;
  ndiSources = [];
  ndiShows = "waiting";
  ndiQuiet = false;
  webPage = { state: "ready", reason: null };
  webSaid = [];
  webAsk = null;
  webFiles = 0;
  webLogouts = 0;
  webOpens = 0;
  for (const ws of webWss.clients) ws.terminate();
  webViews.clear();
  webHand = null;
  playVideoCalls = [];
  res.status(204).end();
});
app.post("/__mock/presentations-part-delay", (req, res) => {
  const name = String(req.body?.name ?? "");
  const ms = Number(req.body?.ms ?? 0);
  presPartDelay = name && ms > 0 ? { name, ms } : null;
  res.status(204).end();
});
app.get("/__mock/play-video-calls", (_req, res) => {
  res.json({ calls: playVideoCalls });
});

app.post("/__mock/live-reset", (_req, res) => {
  liveItems = [];
  res.json({ status: "reset" });
});

// Playback controls.
// Tests can flip individual endpoints to a fail mode via the admin
// helper below so the UI's error-handling path is exercisable.
const failModes = {
  play: false,
  pause: false,
  skip: false,
  previous: false,
  mode: false,
  preview: false,
  // #233: GET /api/v1/settings (Nastavenia must save nothing it did not load).
  settings: false,
  // #233 lane 3: GET /api/v1/audio/asio-drivers (a list never read marks no
  // stored driver "nenájdený").
  "asio-drivers": false,
};

function maybeFail(kind, res) {
  if (failModes[kind]) {
    res.status(500).json({ error: `mock: ${kind} fail-mode` });
    return true;
  }
  return false;
}

// #221 L4b: a ▶ claims no program. A playlist that is not on air (not
// SP-program's source, #221 B4 step 6) plays OFF program: the server
// broadcasts `WaitingForScene` with transport `Playing`, which the Player
// reads "Hrá mimo programu". On air it plays on program.
app.post("/api/v1/playback/:id/play", (req, res) => {
  if (maybeFail("play", res)) return;
  const pid = Number(req.params.id);
  const onAir = programState.source === pid || programState.sound === pid;
  if (onAir) playingOffAir.delete(pid);
  else playingOffAir.add(pid);
  broadcastPlaybackState(pid, onAir ? "Playing" : "WaitingForScene", "Playing");
  res.json({ status: "playing" });
});

// #221 L4b review round 6: the playlists a ▶ started OFF program. A program
// cut to one of them puts it on program without a state change (it was
// playing already), and the server then broadcasts its state from the scene
// change itself (`Playing`): the Player reads "Hrá", not "Hrá mimo programu".
const playingOffAir = new Set();

function broadcastPlaybackState(pid, state, transport) {
  const msg = JSON.stringify({
    type: "PlaybackStateChanged",
    data: { playlist_id: pid, state, mode: "Continuous", transport },
  });
  for (const ws of wsClients) sendLive(ws, msg);
}

app.post("/api/v1/playback/:id/pause", (req, res) => {
  if (maybeFail("pause", res)) return;
  playingOffAir.delete(Number(req.params.id));
  res.json({ status: "paused" });
});

app.post("/api/v1/playback/:id/skip", (_req, res) => {
  if (maybeFail("skip", res)) return;
  res.json({ status: "skipped" });
});

app.post("/api/v1/playback/:id/previous", (_req, res) => {
  if (maybeFail("previous", res)) return;
  res.json({ status: "rewound" });
});

app.put("/api/v1/playback/:id/mode", (_req, res) => {
  if (maybeFail("mode", res)) return;
  res.json({ status: "mode_changed" });
});

// #194: the shared Player + LyricsScroller seek to a position via
// `POST /api/v1/playback/{id}/seek {position_ms}` (moved off the old
// `/api/v1/playlists/{id}/seek` route). A no-op 204 for the mock — specs that
// need the body intercept it with `page.route` before it reaches here.
//
// #184: when `seek_hold_ms` (a `/__mock/tick` knob) is > 0 AND the tick is
// running, a seek does NOT snap the tick position — instead the tick keeps
// broadcasting the STALE (pre-seek) position for `seek_hold_ms` and only THEN
// jumps to the requested target, mirroring the pipeline's real post-seek
// fast-forward latency. This lets a spec prove the seek bar DISPLAYS the target
// across that latency window instead of jumping back to the stale live position.
app.post("/api/v1/playback/:id/seek", (req, res) => {
  const pid = Number(req.params.id);
  const target = Number(req.body?.position_ms);
  if (seekHoldMs > 0 && Number.isFinite(target)) {
    pendingSeek = { playlist_id: pid, target_ms: target, applyAt: Date.now() + seekHoldMs };
  }
  // #376: a presentation's bar is told where the seek landed.
  if (presentations.has(pid) && presPlaying.has(pid)) tellPresentation(pid, presPlaying.get(pid), target);
  res.status(204).end();
});

// #15 part 2: live video preview. A minimal 1x1 JPEG so the dashboard <img>
// gets a decodable image (non-zero naturalWidth) for playlist 1 (which the WS
// stream marks Playing below); other playlists have no frame → 204 (idle).
const PREVIEW_JPEG = Buffer.from(
  "/9j/4AAQSkZJRgABAQEAYABgAAD/2wBDAAgGBgcGBQgHBwcJCQgKDBQNDAsLDBkSEw8UHRof" +
    "Hh0aHBwgJC4nICIsIxwcKDcpLDAxNDQ0Hyc5PTgyPC4zNDL/wAALCAABAAEBAREA/8QAFAAB" +
    "AAAAAAAAAAAAAAAAAAAAAv/EABQQAQAAAAAAAAAAAAAAAAAAAAD/2gAIAQEAAD8AfwD/2Q==",
  "base64",
);
app.get("/api/v1/playback/:id/preview.jpg", (req, res) => {
  if (maybeFail("preview", res)) return;
  if (String(req.params.id) === "1") {
    res.set("Content-Type", "image/jpeg");
    res.set("Cache-Control", "no-store");
    res.send(PREVIEW_JPEG);
  } else {
    res.status(204).end();
  }
});

// Admin: flip a playback endpoint into 500-failure mode.
// Test-only — used by Playwright specs to assert the UI's error path.
app.post("/__mock/fail-mode", (req, res) => {
  const { kind, enabled } = req.body || {};
  if (!(kind in failModes)) {
    res.status(400).json({ error: `unknown kind: ${kind}` });
    return;
  }
  failModes[kind] = !!enabled;
  res.json({ kind, enabled: failModes[kind] });
});

// Control endpoint (used by playback_controls component via WebSocket ClientMsg)
app.post("/api/v1/control", (_req, res) => {
  res.json({ status: "ok" });
});

// Settings (#229: every secret masked, see `shownSettings`)
// #364 round 6: the NEXT settings GET only (`/__mock/settings-next-get
// {fail, delay_ms}`, cleared by `/__mock/settings-reset`): a read-back after a
// save that fails or comes late.
let settingsNextGet = null;
app.post("/__mock/settings-next-get", (req, res) => {
  settingsNextGet = { fail: !!req.body?.fail, delay_ms: Number(req.body?.delay_ms ?? 0) };
  res.json({ ok: true });
});

app.get("/api/v1/settings", (_req, res) => {
  if (maybeFail("settings", res)) return;
  const next = settingsNextGet;
  settingsNextGet = null;
  const answer = () => {
    if (next?.fail) {
      res.status(500).json({ error: "mock: the next settings read fails" });
    } else {
      res.json(shownSettings());
    }
  };
  if (next?.delay_ms) setTimeout(answer, next.delay_ms);
  else answer();
});

// #233: as the server (`audio_out_config::checked`) — a bad output list or
// network rate refuses the whole PATCH with 400 and the server's text,
// before anything is written (the cases the dashboard can send).
const MOCK_RATES = [44100, 48000, 88200, 96000, 192000];
// As `sp_core::audio_outputs::shown_id`: at most 32 characters, each one
// outside a-z 0-9 - shown as `?` (an error never echoes junk input).
function shownId(id) {
  return [...String(id ?? "")]
    .slice(0, 32)
    .map((c) => (/^[a-z0-9-]$/.test(c) ? c : "?"))
    .join("");
}
function outputsRefusal(body) {
  // #289 (`sp_core::audio_delay::checked`): an older version's keys.
  for (const key of ["audio_low_latency", "audio_outputs"]) {
    if (body[key] !== undefined) {
      return `${key} is kept as it was for older versions of SongPlayer and is not written any more: reload the page (the outputs are in audio_outputs_stamp)`;
    }
  }
  if (
    body.audio_network_rate !== undefined &&
    !MOCK_RATES.includes(Number(String(body.audio_network_rate).trim()))
  ) {
    return `audio_network_rate must be one of ${MOCK_RATES.join(", ")}`;
  }
  if (body.audio_outputs_stamp === undefined || String(body.audio_outputs_stamp).trim() === "") {
    return null;
  }
  let list;
  try {
    list = JSON.parse(body.audio_outputs_stamp);
  } catch {
    return "audio_outputs_stamp is not a JSON list (line 1, column 0)";
  }
  if (!Array.isArray(list)) return "audio_outputs_stamp is not a JSON list (line 1, column 0)";
  // The cases the dashboard can send, in the server's order and words: first
  // every entry read field by field (`audio_out_config::entry`: id, type,
  // its type's block — vban: host, port; asio: driver, channels — then
  // name; not vban.format, stream_name or the types of enabled / rate) …
  for (const [i, e] of list.entries()) {
    const first = `entry ${i + 1}`;
    if (e === null || typeof e !== "object" || Array.isArray(e)) return `${first} is not a JSON object`;
    if (e.id === undefined) return `${first}: id is missing`;
    if (typeof e.id !== "string") return `${first}: id has the wrong type`;
    const at = `${first} (id ${shownId(e.id)})`;
    if (e.type === undefined) return `${at}: type is missing`;
    if (typeof e.type !== "string") return `${at}: type has the wrong type`;
    if (!["vban", "asio", "dante"].includes(e.type)) return `${at}: type must be vban, asio or dante`;
    const blocks = { vban: vbanBlockRefusal, asio: asioBlockRefusal, dante: danteBlockRefusal };
    const block = blocks[e.type](e[e.type], at);
    if (block) return block;
    if (e.name === undefined) return `${at}: name is missing`;
    // #403: `gain_db` is a JSON number (`r.opt::<f64>`).
    if (e.gain_db !== undefined && typeof e.gain_db !== "number") {
      return `${at}: gain_db has the wrong type`;
    }
    // #289: so is `delay_ms`, with fractions; the flag a boolean.
    if (e.delay_ms !== undefined && typeof e.delay_ms !== "number") {
      return `${at}: delay_ms has the wrong type`;
    }
    if (e.hand_off_delay !== undefined && typeof e.hand_off_delay !== "boolean") {
      return `${at}: hand_off_delay has the wrong type`;
    }
  }
  // … then the shared validation (`validate_list`): the counts, then each
  // entry's host and port (an ASIO entry's driver and channels) before its
  // duplicate check, then a driver an earlier ASIO entry names (not the id,
  // name, rate or stream checks: the dashboard validates those).
  if (list.length > 16) return `audio_outputs_stamp has ${list.length} entries (at most 16)`;
  for (const [kind, max] of [
    ["vban", 8],
    ["asio", 4],
    ["dante", 1],
  ]) {
    const count = list.filter((e) => e.type === kind).length;
    if (count > max) return `audio_outputs_stamp has ${count} ${kind} entries (at most ${max})`;
  }
  const seen = new Set();
  const drivers = new Set();
  for (const [i, e] of list.entries()) {
    const at = `entry ${i + 1} (id ${shownId(e.id)})`;
    // #289 + #403: `validate_entry` checks the delay and the gain before the
    // type's block.
    if (e.delay_ms !== undefined && !(e.delay_ms >= 0 && e.delay_ms <= 2500)) {
      return `${at}: delay_ms must be a number from 0 to 2500 ms`;
    }
    if (e.gain_db !== undefined && !(e.gain_db >= -60 && e.gain_db <= 12)) {
      return `${at}: gain_db must be a number from -60 to +12 dB`;
    }
    if (e.type === "vban") {
      if (!e.vban.host) return `${at}: vban.host is empty`;
      if (e.vban.port === 0) return `${at}: vban.port must be 1-65535`;
    } else if (e.type === "dante") {
      // #382: with the adapter's name the address may be missing or empty.
      const named = !!(e.dante.nic || "").trim() && !e.dante.ip;
      if (!named && !/^\d+\.\d+\.\d+\.\d+$/.test(e.dante.ip)) {
        return `${at}: dante.ip must be an IPv4 address of this PC`;
      }
      // #334: the entry's own Dante latency, optional.
      const own = e.dante.latency_ms;
      if (own !== undefined && !(own >= 6 && own <= 100)) {
        return `${at}: dante.latency_ms must be a whole number from 6 to 100 ms`;
      }
    } else {
      if (!e.asio.driver.trim()) return `${at}: asio.driver is empty`;
      if (e.asio.channels.some((c) => c > 511)) return `${at}: asio.channels must be 0-511`;
      if (e.asio.channels[0] === e.asio.channels[1]) {
        return `${at}: asio.channels must name two different channels`;
      }
    }
    if (seen.has(e.id)) return `${at}: id is used by an earlier entry`;
    seen.add(e.id);
    if (e.type === "asio") {
      if (drivers.has(e.asio.driver)) {
        return `${at}: asio.driver is already used by an earlier ASIO entry (a driver takes one client)`;
      }
      drivers.add(e.asio.driver);
    }
  }
  return null;
}
// #285: as `audio_out_config::dante_dest`.
function danteBlockRefusal(d, at) {
  if (d === undefined) return `${at}: dante is missing`;
  if (d === null || typeof d !== "object" || Array.isArray(d)) return `${at}: dante is not a JSON object`;
  if (typeof d.device !== "string") return `${at}: dante.device is missing`;
  if (![undefined, null].includes(d.nic) && typeof d.nic !== "string") {
    return `${at}: dante.nic has the wrong type`;
  }
  const named = !!(d.nic || "").trim();
  if (typeof d.ip !== "string" && !(named && d.ip === undefined)) return `${at}: dante.ip is missing`;
  if (d.latency_ms !== undefined && !Number.isInteger(d.latency_ms)) {
    return `${at}: dante.latency_ms has the wrong type`;
  }
  return null;
}
function vbanBlockRefusal(v, at) {
  if (v === undefined) return `${at}: vban is missing`;
  if (v === null || typeof v !== "object" || Array.isArray(v)) return `${at}: vban is not a JSON object`;
  if (v.host === undefined) return `${at}: vban.host is missing`;
  if (typeof v.host !== "string") return `${at}: vban.host has the wrong type`;
  if (v.port === undefined) return `${at}: vban.port is missing`;
  if (!Number.isInteger(v.port) || v.port < 0 || v.port > 65535) return `${at}: vban.port has the wrong type`;
  return null;
}
// #233 lane 3: as `audio_out_config::asio_dest` (channels = [u32; 2]).
function asioBlockRefusal(a, at) {
  if (a === undefined) return `${at}: asio is missing`;
  if (a === null || typeof a !== "object" || Array.isArray(a)) return `${at}: asio is not a JSON object`;
  if (a.driver === undefined) return `${at}: asio.driver is missing`;
  if (typeof a.driver !== "string") return `${at}: asio.driver has the wrong type`;
  if (a.channels === undefined) return `${at}: asio.channels is missing`;
  const u32 = (c) => Number.isInteger(c) && c >= 0 && c <= 4294967295;
  if (!Array.isArray(a.channels) || a.channels.length !== 2 || !a.channels.every(u32)) {
    return `${at}: asio.channels has the wrong type`;
  }
  return null;
}

// #257: GET /api/v1/audio/faults — a fixed fixture of the audio fault
// ledger's answer (`audio_faults::answer::FaultsAnswer`), so the UI can be
// built against it: the program and a pipeline clean, FOH with one late
// packet (a risk), SoundGrid with two underruns (a loss, the worst) and its
// loop check's time. The server's `hours` rule (1..=2160, default 24) and
// its refusal text.
const AUDIO_FAULTS_REFUSAL = "hours must be a whole number from 1 to 2160";
// The ledger's 90 days (`audio_faults::RETENTION_MS`).
const AUDIO_KEPT_MS = 7_776_000_000;
function audioFaultsFixture(now, hours) {
  const start = now - 30 * 60_000;
  const risk = now - 20 * 60_000;
  const loss = now - 10 * 60_000;
  const clean = (path, detail, events = []) => ({
    path,
    detail,
    live: true,
    clean_since_ms: start,
    last_loss_ms: null,
    last_risk_ms: null,
    losses: 0,
    risks: 0,
    counts: {},
    events: [{ ts_ms: start, kind: "start", severity: "info", amount: 1 }, ...events],
  });
  return {
    now_ms: now,
    from_ms: now - hours * 3_600_000,
    hours,
    kept_from_ms: now - AUDIO_KEPT_MS,
    clean_since_ms: loss,
    worst: "out:out-2",
    truncated: false,
    paths: [
      { ...clean("loop:out-2", "Waves SoundGrid"), loop: { checked_s: 3540, blind_s: 60 } },
      {
        ...clean("out:out-1", "FOH", [{ ts_ms: risk, kind: "late_packet", severity: "risk", amount: 12500 }]),
        last_risk_ms: risk,
        risks: 1,
        counts: { late_packet: 1 },
      },
      {
        ...clean("out:out-2", "Waves SoundGrid", [{ ts_ms: loss, kind: "underrun", severity: "loss", amount: 2 }]),
        clean_since_ms: loss,
        last_loss_ms: loss,
        losses: 1,
        counts: { underrun: 2 },
      },
      clean("pipeline:1", "SP-fast"),
      clean("program", "SP-program"),
    ].map((path) => ({ ...path, ...audioTimeline(path.events, now - hours * 3_600_000, now) })),
  };
}

// #257 review: the timeline's 60 buckets, as sp-core's
// `audio_faults_timeline`: bucket i = [from + ceil(i * span / 60), …), an
// instant's bucket floor((t - from) * 60 / span), `to` in the last.
const AUDIO_BUCKETS = 60;
function audioBucketOf(t, from, to) {
  if (t < from || t > to || to <= from) return null;
  return Math.min(Math.floor(((t - from) * AUDIO_BUCKETS) / (to - from)), AUDIO_BUCKETS - 1);
}
// A path's timeline as the server sends it: loss and risk rows per bucket
// (every row of the window, never the capped event list) and its starts
// in the window (the newest 100, oldest first).
function audioTimeline(rows, from, to) {
  const loss_buckets = new Array(AUDIO_BUCKETS).fill(0);
  const risk_buckets = new Array(AUDIO_BUCKETS).fill(0);
  const starts = [];
  for (const r of rows) {
    const bucket = audioBucketOf(r.ts_ms, from, to);
    if (bucket === null) continue;
    if (r.severity === "loss") loss_buckets[bucket] += 1;
    else if (r.severity === "risk") risk_buckets[bucket] += 1;
    else if (r.severity === "info") starts.push(r.ts_ms);
  }
  starts.sort((x, y) => x - y);
  return { loss_buckets, risk_buckets, starts: starts.slice(-100) };
}

app.get("/api/v1/audio/faults", (req, res) => {
  const raw = req.query.hours;
  let hours = 24;
  if (raw !== undefined) {
    const n = typeof raw === "string" && /^[0-9]+$/.test(raw) ? Number(raw) : NaN;
    if (!(n >= 1 && n <= 2160)) {
      res.status(400).type("text/plain").send(AUDIO_FAULTS_REFUSAL);
      return;
    }
    hours = n;
  }
  const answer = () => {
    if (audioFaultsFail) {
      res.status(500).type("text/plain").send("audio fault ledger: the mock's fail knob");
      return;
    }
    const rows = audioScenarioRows(audioFaultsScenario);
    const now = audioFaultsNow ?? Date.now();
    res.json(rows ? audioAnswerFromRows(rows, now, hours) : audioFaultsFixture(now, hours));
  };
  if (audioFaultsDelayMs > 0) setTimeout(answer, audioFaultsDelayMs);
  else answer();
});

// #257 lane 2: the ledger's scenarios for the dashboard's specs. `POST
// /__mock/audio-faults {scenario}` picks one: "fixture" (lane 1's fixed
// answer above, the default), "clean", "risk", "recent" (a loss 3 min ago
// on SoundGrid, two older losses, two risks), "old" (one loss 3 h ago),
// "restart" (every path first started 10 d ago, the program lost samples
// 3 d 4 h ago, a deploy restarted every path 2 h 14 min ago), "flood" (600
// FOH risks in five clusters 1 / 3 / 5 / 7 / 9 h ago and a program loss
// 20 h ago: more than the answer's 500 events, so the loss is only on the
// timeline). `fail: true` answers every read 500 (the dashboard keeps its
// last answer, then reads "Zvuk: nedostupné"); `freeze: true` answers at
// one fixed `now` from then on (taken at the first frozen post), so two
// answers differ only where the scenario does;
// `POST /__mock/audio-faults-reset` = "fixture", no delay. `delay_ms` holds
// every answer back (a spec proves the dashboard never has two requests in
// flight). A scenario is ledger rows,
// answered over the asked window as the server answers them
// (`audio_faults::answer::build_answer`). Every live path started 2 h 14 min
// 30 s ago (a deploy); the offsets sit mid-minute, so a text in whole minutes
// holds for 30 s.
let audioFaultsScenario = "fixture";
let audioFaultsDelayMs = 0;
let audioFaultsFail = false;
let audioFaultsNow = null;
const AUDIO_LIVE = [
  ["program", "SP-program"],
  // The screen share's path: its thread runs on every box.
  ["input:share", "Zdieľanie NB"],
  ["pipeline:1", "SP-worship"],
  ["out:out-1", "FOH"],
  ["out:out-2", "Waves SoundGrid"],
  ["loop:out-2", "Waves SoundGrid"],
];
// As `model::row_counted`: one per row, the amount a magnitude.
const AUDIO_ROW_COUNTED = new Set(["late_packet", "host_down", "mismatch", "dropout", "slip", "no_return"]);
const MOCK_MIN = 60_000;
const MOCK_HOUR = 3_600_000;
// The rows of a scenario: [path, kind, severity, amount, ms before now].
function audioScenarioRows(name) {
  const started = 2 * MOCK_HOUR + 14 * MOCK_MIN + 30_000;
  const base = [
    ...AUDIO_LIVE.map(([path]) => [path, "start", "info", 1, started]),
    ["loop:out-2", "checked", "meter", 3_540_000, MOCK_MIN],
    ["loop:out-2", "blind", "meter", 60_000, MOCK_MIN],
  ];
  const lateFoh = ["out:out-1", "late_packet", "risk", 12_500, 20 * MOCK_MIN + 30_000];
  switch (name) {
    case "clean":
      return base;
    case "risk":
      return [...base, lateFoh];
    case "recent":
      return [
        ...base,
        ["out:out-2", "underrun", "loss", 2, 3 * MOCK_MIN + 30_000],
        ["loop:out-2", "dropout", "loss", 480, 40 * MOCK_MIN + 30_000],
        ["program", "filled", "loss", 3, 5 * MOCK_HOUR + 30_000],
        lateFoh,
        ["out:out-1", "late_packet", "risk", 11_000, 2 * MOCK_HOUR + 30_000],
      ];
    case "old":
      return [...base, ["program", "filled", "loss", 1, 3 * MOCK_HOUR + 30_000]];
    case "restart":
      return [
        ...AUDIO_LIVE.map(([path]) => [path, "start", "info", 1, 10 * 24 * MOCK_HOUR + 30_000]),
        ["program", "filled", "loss", 2, (3 * 24 + 4) * MOCK_HOUR + 30_000],
        ...base,
      ];
    case "flood":
      return [
        ...base,
        ...[1, 3, 5, 7, 9].flatMap((h) =>
          Array.from({ length: 120 }, (_, i) => [
            "out:out-1",
            "late_packet",
            "risk",
            12_500,
            h * MOCK_HOUR + 30_000 + i * 1_000,
          ]),
        ),
        ["program", "filled", "loss", 1, 20 * MOCK_HOUR + 30_000],
      ];
    default:
      return null;
  }
}
// As the server's `build_answer`: per path in the window its last loss /
// risk, its loss and risk rows, its counts per kind, its rows that are no
// meter (oldest first), a loop check's meters; paths in the server's
// (string) order; `worst` = the latest loss, the later path on a tie.
// `clean_since_ms` looks beyond the window: a path's newest loss over the
// 90 days kept, else its FIRST start ever (a restart is no fault; the prune
// keeps it), no older than the 90 days, else the ledger's oldest instant
// when the window has rows of it, else now; the answer's own = the newest
// loss of any path kept, else the first start. At most 500 events in the
// whole answer, the newest (`truncated`); the timeline holds every row.
function audioAnswerFromRows(rows, now, hours) {
  const from = now - hours * MOCK_HOUR;
  const kept = now - AUDIO_KEPT_MS;
  const marks = new Map();
  for (const [path, kind, severity, , ago] of rows) {
    const ts = now - ago;
    const m = marks.get(path) ?? { loss: null, start: null };
    if (severity === "loss" && ts >= kept) m.loss = Math.max(m.loss ?? ts, ts);
    if (kind === "start") m.start = Math.max(Math.min(m.start ?? ts, ts), kept);
    marks.set(path, m);
  }
  const paths = new Map();
  const acc = (path) => {
    if (!paths.has(path)) {
      paths.set(path, {
        path,
        detail: "",
        live: false,
        last_loss_ms: null,
        last_risk_ms: null,
        seen: false,
        losses: 0,
        risks: 0,
        counts: {},
        events: [],
        rows: [],
        checked: 0,
        blind: 0,
      });
    }
    return paths.get(path);
  };
  for (const [path, detail] of AUDIO_LIVE) {
    const a = acc(path);
    a.detail = detail;
    a.live = true;
  }
  const inWindow = rows
    .map(([path, kind, severity, amount, ago]) => ({ ts_ms: now - ago, path, kind, severity, amount }))
    .filter((r) => r.ts_ms >= from)
    .sort((x, y) => x.ts_ms - y.ts_ms);
  for (const r of inWindow) {
    const a = acc(r.path);
    a.seen = true;
    if (r.severity === "loss" || r.severity === "risk") {
      const last = r.severity === "loss" ? "last_loss_ms" : "last_risk_ms";
      a[last] = Math.max(a[last] ?? r.ts_ms, r.ts_ms);
      if (r.severity === "loss") a.losses += 1;
      else a.risks += 1;
      a.counts[r.kind] = (a.counts[r.kind] || 0) + (AUDIO_ROW_COUNTED.has(r.kind) ? 1 : r.amount);
    } else if (r.kind === "checked") {
      a.checked += r.amount;
    } else if (r.kind === "blind") {
      a.blind += r.amount;
    }
    if (r.severity !== "meter") {
      a.rows.push({ ts_ms: r.ts_ms, kind: r.kind, severity: r.severity, amount: r.amount });
    }
  }
  const listed = [...paths.values()]
    .flatMap((a) => a.rows.map((e) => ({ a, e })))
    .sort((x, y) => y.e.ts_ms - x.e.ts_ms);
  const truncated = listed.length > 500;
  for (const { a, e } of listed.slice(0, 500).reverse()) a.events.push(e);
  const anySeen = [...paths.values()].some((a) => a.seen);
  const newer = (x, y) => (x === null ? y : y === null ? x : Math.max(x, y));
  const out = [...paths.values()]
    .sort((x, y) => (x.path < y.path ? -1 : x.path > y.path ? 1 : 0))
    .map((a) => ({
      path: a.path,
      detail: a.detail,
      live: a.live,
      clean_since_ms:
        newer(marks.get(a.path)?.loss ?? null, a.last_loss_ms) ??
        marks.get(a.path)?.start ??
        (a.seen ? kept : now),
      last_loss_ms: a.last_loss_ms,
      last_risk_ms: a.last_risk_ms,
      losses: a.losses,
      risks: a.risks,
      counts: a.counts,
      events: a.events,
      ...audioTimeline(a.rows, from, now),
      ...(a.path.startsWith("loop:") ? { loop: { checked_s: a.checked / 1000, blind_s: a.blind / 1000 } } : {}),
    }));
  let worst = null;
  let newest = null;
  for (const p of out) {
    if (p.last_loss_ms !== null && (newest === null || p.last_loss_ms >= newest)) {
      newest = p.last_loss_ms;
      worst = p.path;
    }
  }
  const lossKept = [...marks.values()].map((m) => m.loss).filter((t) => t !== null);
  const startKept = [...marks.values()].map((m) => m.start).filter((t) => t !== null);
  const chainLoss = newer(lossKept.length ? Math.max(...lossKept) : null, newest);
  const clean_since_ms =
    chainLoss ?? (startKept.length ? Math.min(...startKept) : anySeen ? kept : now);
  return {
    now_ms: now,
    from_ms: from,
    hours,
    kept_from_ms: kept,
    clean_since_ms,
    worst,
    truncated,
    paths: out,
  };
}
app.post("/__mock/audio-faults", (req, res) => {
  const scenario = String((req.body || {}).scenario || "fixture");
  if (scenario !== "fixture" && audioScenarioRows(scenario) === null) {
    res.status(400).type("text/plain").send(`unknown scenario: ${scenario}`);
    return;
  }
  audioFaultsScenario = scenario;
  audioFaultsDelayMs = Number((req.body || {}).delay_ms || 0);
  audioFaultsFail = (req.body || {}).fail === true;
  audioFaultsNow = (req.body || {}).freeze === true ? (audioFaultsNow ?? Date.now()) : null;
  res.json({ scenario, delay_ms: audioFaultsDelayMs, fail: audioFaultsFail, now_ms: audioFaultsNow });
});
app.post("/__mock/audio-faults-reset", (_req, res) => {
  audioFaultsScenario = "fixture";
  audioFaultsDelayMs = 0;
  audioFaultsFail = false;
  audioFaultsNow = null;
  res.json({ scenario: audioFaultsScenario, delay_ms: audioFaultsDelayMs, fail: audioFaultsFail });
});

// #233 lane 3: the box's registered ASIO drivers (two, so a test can pick
// one that is not the first).
app.get("/api/v1/audio/asio-drivers", (_req, res) => {
  // As the server (#233 release review): a list it could not read is a 500
  // naming why, in plain text — never an empty list.
  if (failModes["asio-drivers"]) {
    res.status(500).type("text/plain").send("the ASIO driver list could not be read: mock fail-mode");
    return;
  }
  res.json({ drivers: ["Dante Virtual Soundcard (x64)", "Blackmagic ASIO"] });
});

// #229 item C: as `sp_core::config::paid_ai_enabled` — unset or blank = on,
// "true" = on (trimmed, any case), anything else = off.
function paidAiEnabled(raw) {
  if (raw === undefined || raw === null) return true;
  const v = String(raw).trim().toLowerCase();
  return v === "" || v === "true";
}
// As `paid_ai::checked`: true / false / "" only, stored lowercase.
function paidAiRefusal(body) {
  if (body.paid_ai_enabled === undefined) return null;
  const v = String(body.paid_ai_enabled).trim().toLowerCase();
  return ["", "true", "false"].includes(v) ? null : "paid_ai_enabled must be true or false";
}

// #321: as `sp_core::ai_tasks::checked_setting` — a task's OpenRouter model
// (`ai_model_<task>`) is stored trimmed; every task goes to OpenRouter.
const AI_TASKS = ["translate", "register", "metadata", "description", "cleanup", "spotify"];
function aiTaskValue(key, value) {
  if (AI_TASKS.some((t) => key === `ai_model_${t}`)) {
    return String(value).trim();
  }
  return undefined;
}

// #321: as `sp_core::ai_tasks::checked_setting` — the deleted Claude proxy
// path's settings (`ai_model`, `ai_api_url`, `ai_provider_<task>`; V45
// deleted the rows) refuse the whole PATCH, naming the key.
function retiredAiRefusal(body) {
  const key = Object.keys(body).find(
    (k) => k === "ai_model" || k === "ai_api_url" || k.startsWith("ai_provider_"),
  );
  return key === undefined
    ? null
    : `${key} is no longer a setting: every text AI task goes to OpenRouter, its model is ai_model_<task>`;
}

// #410: as `sp_core::config::checked_retired_remote` — the deleted :4456
// facade's settings (V54 deleted the rows) refuse the whole PATCH, naming the
// key.
const RETIRED_REMOTE_SETTINGS = ["remote_ws_enabled", "remote_ws_port", "remote_ws_password"];
function retiredRemoteRefusal(body) {
  const key = Object.keys(body).find((k) => RETIRED_REMOTE_SETTINGS.includes(k));
  return key === undefined
    ? null
    : `${key} is no longer a setting: the obs-websocket remote control is gone, Companion uses SongPlayer's HTTP API (docs/control-api.md)`;
}

// #355: as `sp_core::audio_fx_profile::profile` — "pp" (trimmed, any case)
// is PP's set; unset, blank or anything else SNV's own.
function fxProfile(raw) {
  return raw !== undefined && raw !== null && String(raw).trim().toLowerCase() === "pp" ? "pp" : "snv";
}
// As `sp_core::audio_fx_profile::checked`: snv / pp / "" only, stored lowercase.
function fxProfileRefusal(body) {
  if (body.audio_fx_profile === undefined) return null;
  const v = String(body.audio_fx_profile).trim().toLowerCase();
  return ["", "snv", "pp"].includes(v) ? null : "audio_fx_profile must be snv or pp";
}

// #389: as `sp_core::presentation_gain::checked`: "" or a number of dB
// from -30 to 12, stored trimmed.
function presentationGainRefusal(body) {
  if (body.presentation_gain_db === undefined) return null;
  const v = String(body.presentation_gain_db).trim();
  if (v === "") return null;
  const g = Number(v);
  // As the server's f64 parse: an exponent is a number too (`1e1`).
  return /^[-+]?(\d+\.?\d*|\.\d+)([eE][-+]?\d+)?$/.test(v) && g >= -30 && g <= 12
    ? null
    : "presentation_gain_db must be a number of dB from -30 to 12";
}

// #403: as `sp_core::output_gain::checked`: "" or a number of dB from -60
// to 12, stored trimmed; read as `output_gain::gain_db` (0 when unreadable).
function ndiGainRefusal(body) {
  if (body.program_ndi_gain_db === undefined) return null;
  const v = String(body.program_ndi_gain_db).trim();
  if (v === "") return null;
  const g = Number(v);
  return /^[-+]?(\d+\.?\d*|\.\d+)([eE][-+]?\d+)?$/.test(v) && g >= -60 && g <= 12
    ? null
    : "program_ndi_gain_db must be a number of dB from -60 to 12";
}
function ndiGainDb(raw) {
  const g = Number(String(raw ?? "").trim());
  return String(raw ?? "").trim() === "" || !Number.isFinite(g) ? 0 : Math.min(12, Math.max(-60, g));
}

// #364: the AirPlay settings, as `sp_core::screen_share_airplay::checked`.
function airplayRefusal(body) {
  const e = body.airplay_enabled;
  if (e !== undefined && !["", "true", "false"].includes(String(e).trim().toLowerCase())) {
    return "airplay_enabled must be true or false";
  }
  const n = body.airplay_name === undefined ? "" : String(body.airplay_name).trim();
  if (n !== "" && ([...n].length > 40 || n.startsWith("-") || /["\\\u0000-\u001f\u007f]/.test(n))) {
    return 'airplay_name must be 1 to 40 printable characters without " or \\, not starting with -';
  }
  const p = body.airplay_pin === undefined ? "" : String(body.airplay_pin).trim();
  if (p !== "" && !/^\d{4}$/.test(p)) return "airplay_pin must be four digits";
  return null;
}

// #404: the node's https name and its Cloudflare token, as
// `sp_core::web_tls::checked`.
function webTlsRefusal(body) {
  const name = body.web_tls_name === undefined ? "" : String(body.web_tls_name).trim();
  const label = "[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?";
  const host = new RegExp(`^(?:${label}\\.){2,}(?=[a-z0-9-]*[a-z])${label}$`);
  if (name !== "" && (name.length > 253 || !host.test(name))) {
    return "web_tls_name must be one lower-case host name under a zone (host.example.org), without a scheme, port, path or wildcard";
  }
  const token = body.acme_cf_token === undefined ? "" : String(body.acme_cf_token).trim();
  if (token !== "" && token !== SECRET_MASK && !/^[A-Za-z0-9_-]{20,256}$/.test(token)) {
    return "acme_cf_token must be 20 to 256 letters, digits, _ or -";
  }
  return null;
}

// #405: this PC's name on the rig, as `sp_core::rig::checked`.
function rigMachineRefusal(body) {
  const name = body.rig_machine_name === undefined ? "" : String(body.rig_machine_name).trim();
  return name === "" || /^[a-z0-9]([a-z0-9-]{0,61}[a-z0-9])?$/.test(name)
    ? null
    : "rig_machine_name must be 1 to 63 lower-case letters, digits or hyphens, no hyphen at either end";
}

// #404: `web_tls` on the status: off with no name, no_token with no token,
// else serving until one fixed end, as a real certificate (an end counted
// anew at each poll changed its day at midnight, CI run 52026654588). `/__mock/web-tls {…}` sets fields over it
// (a failed renewal, a taken port); `{}` or `/__mock/settings-reset` clears
// them.
const webTlsEnd = Math.floor(Date.now() / 1000) + 60 * 86_400;
let webTlsOverride = {};
app.post("/__mock/web-tls", (req, res) => {
  webTlsOverride = req.body ?? {};
  res.json(webTlsStatus());
});
function webTlsStatus() {
  const name = String(settings.web_tls_name ?? "").trim();
  const off = {
    name: null,
    state: "off",
    listening: false,
    not_after: null,
    last_error: null,
  };
  if (name === "") return off;
  const status =
    String(settings.acme_cf_token ?? "").trim() === ""
      ? {
          ...off,
          name,
          state: "no_token",
          listening: true,
          last_error: "no Cloudflare token (acme_cf_token) to get a certificate with",
        }
      : { ...off, name, state: "serving", listening: true, not_after: webTlsEnd };
  return { ...status, ...webTlsOverride };
}

// #317: `gpu_clocks` of `GET /api/v1/status` (`sp_core::gpu_clocks`): off
// unless the setting says exactly "true".
function gpuClocksStatus() {
  const enabled = String(settings.gpu_clocks_hold ?? "").trim() === "true";
  return {
    enabled,
    state: enabled ? "idle" : "off",
    graphics_mhz: null,
    memory_mhz: null,
    running_graphics_mhz: null,
    running_memory_mhz: null,
    since_ms: 1_766_000_000_000,
    error: null,
  };
}

// #429: the Miracast switch, as `sp_core::screen_share_cast::checked`.
function castRefusal(body) {
  const e = body.cast_enabled;
  return e === undefined || ["", "true", "false"].includes(String(e).trim().toLowerCase())
    ? null
    : "cast_enabled must be true or false";
}

// #429: `share.cast` from the stored settings, as its task makes it: it
// listens while switched on, or waits with `/__mock/cast-waiting {reason}`
// (cleared by `/__mock/settings-reset`).
let castWaiting = null;
app.post("/__mock/cast-waiting", (req, res) => {
  castWaiting = req.body?.reason ?? null;
  res.json({ ok: true });
});
function castBody() {
  const enabled = String(settings.cast_enabled ?? "").trim() === "true";
  const running = enabled && castWaiting === null;
  return {
    enabled,
    state: enabled ? (running ? "running" : "waiting") : "off",
    ready: running,
    reason: enabled ? castWaiting : null,
    name: airplayBody().name,
    pid: running ? 4343 : null,
    starts: running ? 1 : 0,
    exits: 0,
    casts: 0,
  };
}

// #364: a phone casting (`/__mock/airplay-casting {on}`, cleared by
// `/__mock/settings-reset`): the packet counters move on every read, so the
// status the page polls changes every second, as on the box.
let airplayCastingSince = null;
app.post("/__mock/airplay-casting", (req, res) => {
  airplayCastingSince = req.body?.on ? Date.now() : null;
  res.json({ ok: true });
});

// #364: `share.airplay` from the stored settings, as the receiver's task makes
// it: running while switched on (a PIN made as the server does when none).
function airplayBody() {
  const enabled = String(settings.airplay_enabled ?? "").trim().toLowerCase() === "true";
  const name = String(settings.airplay_name ?? "").trim() || "SongPlayer";
  let pin = String(settings.airplay_pin ?? "").trim();
  if (enabled && !/^\d{4}$/.test(pin)) {
    pin = "4826";
    settings.airplay_pin = pin;
  }
  return {
    enabled,
    state: enabled ? "running" : "off",
    reason: null,
    name,
    pin: /^\d{4}$/.test(pin) ? pin : null,
    pid: enabled ? 4242 : null,
    starts: enabled ? 1 : 0,
    exits: 0,
    video_packets: airplayCastingSince === null ? 0 : Math.floor((Date.now() - airplayCastingSince) / 100),
    audio_packets: 0,
    bad_packets: 0,
    units: 0,
    broken_units: 0,
    lost_packets: 0,
    filled_frames: 0,
    stale_frames: 0,
    relays: 0,
    refused: 0,
    new_streams: 0,
    video_restarts: 0,
  };
}

// #229: as the server — a value exactly the mask for a secret setting keeps
// the stored one (nothing written), any other value replaces it (`""` clears
// it), and the answer is 204 with NO body.
// #223 S13: GET /api/v1/video-upgrade — the in-place 4K upgrade's status as
// the server answers it (`video_upgrade::worker::counts` + its state): the
// switch and the live cap follow the stored settings (unset cap = 2160), the counts are a fixed fixture.
app.get("/api/v1/video-upgrade", (_req, res) => {
  const enabled = String(settings.video_upgrade_enabled ?? "").trim() === "true";
  const stored = String(settings.max_resolution ?? "").trim();
  const cap = stored === "" ? 2160 : Math.min(2160, Math.max(480, Number(stored)));
  res.json({
    enabled,
    cap,
    pending: 339,
    upgraded: 3,
    no_better: 4,
    refused: 0,
    failed: 0,
    busy: 0,
    rolled_back: 0,
    paused_until_ms: null,
    waiting: enabled ? null : "off",
    last: null,
  });
});

// #223 S9a: the server refuses a `max_resolution` that is not "" or a whole
// number from 480 to 2160 (`format::checked`), and writes nothing.
function maxResolutionRefusal(body) {
  if (!Object.hasOwn(body, "max_resolution")) {
    return null;
  }
  const value = String(body.max_resolution).trim();
  if (value === "") {
    return null;
  }
  const height = Number(value);
  if (/^[0-9]+$/.test(value) && height >= 480 && height <= 2160) {
    return null;
  }
  return "max_resolution must be a whole number of pixels from 480 to 2160, or empty for the default";
}

app.patch("/api/v1/settings", (req, res) => {
  const refusal =
    outputsRefusal(req.body) ??
    paidAiRefusal(req.body) ??
    retiredAiRefusal(req.body) ??
    retiredRemoteRefusal(req.body) ??
    fxProfileRefusal(req.body) ??
    presentationGainRefusal(req.body) ??
    ndiGainRefusal(req.body) ??
    airplayRefusal(req.body) ??
    castRefusal(req.body) ??
    webTlsRefusal(req.body) ??
    rigMachineRefusal(req.body) ??
    maxResolutionRefusal(req.body);
  if (refusal) {
    res.status(400).send(refusal);
    return;
  }
  // #358: a switch INTO the PP profile loads PP's copy afresh (the edits
  // made under PP are dropped), as `playlist_fx_profile::switch_loads`.
  const entersPp =
    req.body.audio_fx_profile !== undefined &&
    fxProfile(settings.audio_fx_profile) !== "pp" &&
    fxProfile(req.body.audio_fx_profile) === "pp";
  if (entersPp) playlistFxPpEdit = new Map();
  for (const [key, value] of Object.entries(req.body)) {
    if (value === SECRET_MASK && isSecretSetting(key)) {
      continue;
    }
    if (key === "paid_ai_enabled" || key === "audio_fx_profile") {
      settings[key] = String(value).trim().toLowerCase();
    } else if (aiTaskValue(key, value) !== undefined) {
      settings[key] = aiTaskValue(key, value);
    } else if (key === "airplay_enabled" || key === "cast_enabled") {
      settings[key] = String(value).trim().toLowerCase();
    } else if (
      key === "max_resolution" ||
      key === "presentation_gain_db" ||
      key === "program_ndi_gain_db" ||
      key === "airplay_name" ||
      key === "airplay_pin" ||
      key === "web_tls_name" ||
      key === "acme_cf_token" ||
      key === "rig_machine_name"
    ) {
      // stored trimmed, as `format::checked` / `presentation_gain::checked` do
      settings[key] = String(value).trim();
    } else {
      settings[key] = value;
    }
  }
  // #364 round 5: AirPlay on with no PIN gets one made in the same write,
  // as the server's settings PATCH (`api::settings::prepare`).
  const airplayKeySent = req.body.airplay_enabled !== undefined || req.body.airplay_pin !== undefined;
  if (
    airplayKeySent &&
    String(settings.airplay_enabled ?? "").trim() === "true" &&
    String(settings.airplay_pin ?? "").trim() === ""
  ) {
    settings.airplay_pin = "4826";
  }
  res.status(204).end();
});

// #210: test-only — restore the settings fixture (specs that save settings
// reset in beforeEach/afterEach so no saved value leaks into a later spec).
app.post("/__mock/settings-reset", (_req, res) => {
  for (const key of Object.keys(settings)) {
    delete settings[key];
  }
  Object.assign(settings, settingsInitial);
  failModes.settings = false;
  failModes["asio-drivers"] = false;
  airplayCastingSince = null;
  castWaiting = null;
  webTlsOverride = {};
  settingsNextGet = null;
  outputsSkipped.clear();
  asioHeld.clear();
  asioMeasuring.clear();
  asioResampling.clear();
  vbanHeld.clear();
  res.json({ status: "reset" });
});

// Karaoke (#14, #177): live mode + vocal gain + stem progress + per-song
// now-playing stems state. `/__mock/mix-last` exposes the last PATCH body
// so specs can assert what the UI sent. `now_playing[]` binds the panel to the
// SELECTED playlist's song — default: playlist 1's song is stems-READY so the
// mode/fader controls are enabled (the #14/#186 specs rely on that). The #177
// spec flips it via `/__mock/karaoke-now-playing`.
const DEFAULT_KARAOKE_NOW_PLAYING = [
  {
    playlist_id: 1,
    video_id: 1,
    title: "Never Gonna Give You Up",
    stems_state: "ready",
    stems_error: null,
    queue_position: null,
  },
];
let karaokeNowPlaying = DEFAULT_KARAOKE_NOW_PLAYING.map((e) => ({ ...e }));
// #184 round G2: the ONE mixer console with TWO kind-scoped memories — a SONG
// memory and a DUB memory. There is NO global "active kind": GET returns BOTH
// memories as nested objects, and PATCH NAMES the memory it edits (`kind`,
// required). Each strip (in the UI) reads the object for ITS item's kind, so
// several outputs render different memories at once. `/__mock/mix-last` exposes the
// last PATCH body; `/__mock/mix-reset` restores both memories (song (1,1,1), dub
// (0,1,1)).
let mixSong = { vokaly: 1.0, podklad: 1.0, dabing: 1.0 };
let mixDub = { vokaly: 0.0, podklad: 1.0, dabing: 1.0 };
let lastMixPatch = null;
const clamp01 = (x) => Math.max(0, Math.min(1, x));
app.get("/api/v1/mix", (_req, res) => {
  res.json({
    // The SONG memory (its dabing is unused, so it is not sent).
    song: { vokaly: mixSong.vokaly, podklad: mixSong.podklad },
    // The DUB memory (all three faders live).
    dub: { vokaly: mixDub.vokaly, podklad: mixDub.podklad, dabing: mixDub.dabing },
    stems_pending: 2,
    stems_done: 5,
    now_playing: karaokeNowPlaying,
  });
});
app.patch("/api/v1/mix", (req, res) => {
  const b = req.body || {};
  // `kind` is required (400 without it); `dabing` is not a song fader.
  if (b.kind !== "song" && b.kind !== "dub") {
    res.status(400).json({ error: 'kind is required ("song" | "dub")' });
    return;
  }
  if (b.kind === "song" && typeof b.dabing === "number") {
    res.status(400).json({ error: "dabing is not a song fader" });
    return;
  }
  lastMixPatch = b;
  const m = b.kind === "dub" ? mixDub : mixSong;
  for (const k of ["vokaly", "podklad", "dabing"]) {
    if (typeof b[k] === "number" && !Number.isNaN(b[k])) m[k] = clamp01(b[k]);
  }
  const echo =
    b.kind === "dub"
      ? { kind: "dub", vokaly: m.vokaly, podklad: m.podklad, dabing: m.dabing }
      : { kind: "song", vokaly: m.vokaly, podklad: m.podklad };
  res.status(200).json(echo);
});
app.get("/__mock/mix-last", (_req, res) => {
  res.json(lastMixPatch || {});
});
app.post("/__mock/mix-reset", (_req, res) => {
  mixSong = { vokaly: 1.0, podklad: 1.0, dabing: 1.0 };
  mixDub = { vokaly: 0.0, podklad: 1.0, dabing: 1.0 };
  lastMixPatch = null;
  // Also restore the default now_playing[] (playlist 1's stems-READY song): the
  // kind-flip specs replace it with dub items, and a later spec file (karaoke.spec)
  // reads the state line before its own afterEach restore — a leaked dub-only
  // array made it show "Stemy — nič nehrá" (#184 round G1 CI).
  karaokeNowPlaying = DEFAULT_KARAOKE_NOW_PLAYING.map((e) => ({ ...e }));
  res.json({ ok: true });
});
// #177 admin: replace the now_playing[] array so a spec can drive the disabled
// controls + enqueue button for an unavailable / failed / queued song.
app.post("/__mock/karaoke-now-playing", (req, res) => {
  if (!Array.isArray(req.body)) {
    res.status(400).json({ error: "expected a JSON array" });
    return;
  }
  karaokeNowPlaying = req.body;
  res.json({ status: "set", count: karaokeNowPlaying.length });
});

// #177: operator "Zaradiť do fronty" — re-enqueue a song for stem separation.
// Records the last enqueued id so the spec can assert the backend effect.
let lastEnqueuedVideoId = null;
app.post("/api/v1/stems/:video_id/enqueue", (req, res) => {
  lastEnqueuedVideoId = Number(req.params.video_id);
  res.json({ status: "enqueued", queue_position: 1 });
});
app.get("/__mock/stems-enqueue-last", (_req, res) => {
  res.json({ video_id: lastEnqueuedVideoId });
});

// --- Dabing (#180) ---
// The seeded kind='dabing' playlist + an in-memory list of dub-requested
// videos. Mirrors GET /api/v1/dabing → {playlist_id, videos:[DubRow…]} and the
// import / toggle / mixer routes.
const DABING_PLAYLIST_ID = 500;
let dubRows = [];
let nextDubId = 9000;

function chainStateFor(dubStatus) {
  // The mock only ever produces `queued` rows (the chain is D3/D4); the server
  // derives the rest. Keep it in lockstep with the wire strings.
  return dubStatus === "none" ? "queued" : dubStatus;
}

app.get("/api/v1/dabing", (_req, res) => {
  res.json({ playlist_id: DABING_PLAYLIST_ID, videos: dubRows });
});

app.post("/api/v1/dabing/import", (req, res) => {
  const url = (req.body && req.body.url) || "";
  if (!url.trim()) {
    res.status(400).end();
    return;
  }
  const video_id = nextDubId++;
  const row = {
    video_id,
    playlist_id: DABING_PLAYLIST_ID,
    title: `Dabing ${video_id}`,
    dub_status: "queued",
    dub_error: null,
    dub_mix_ratio: 1.0,
    dub_file_path: null,
    stem_status: null,
    lyrics_present: false,
    chain_state: "queued",
    dub_voice: null,
    // The mock has no download worker: a pasted video is playable at once.
    playable: true,
  };
  // Newest first.
  dubRows.unshift(row);
  res.status(201).json({
    video_id,
    youtube_id: "mockdab0001",
    title: row.title,
  });
});

let lastDubToggle = null;
app.patch("/api/v1/videos/:id/dub", (req, res) => {
  const id = Number(req.params.id);
  const requested = !!(req.body && req.body.requested);
  lastDubToggle = { video_id: id, requested };
  if (requested) {
    if (!dubRows.some((r) => r.video_id === id)) {
      dubRows.unshift({
        video_id: id,
        playlist_id: DABING_PLAYLIST_ID,
        title: `Video ${id}`,
        dub_status: "queued",
        dub_error: null,
        dub_mix_ratio: 1.0,
        dub_file_path: null,
        stem_status: null,
        lyrics_present: false,
        chain_state: chainStateFor("queued"),
        dub_voice: null,
        playable: true,
      });
    }
  } else {
    dubRows = dubRows.filter((r) => r.video_id !== id);
  }
  res.status(204).end();
});
app.get("/__mock/dub-toggle-last", (_req, res) => {
  res.json({ toggle: lastDubToggle });
});

// #184 round G: the per-video dub-mix route is DELETED — the mixer is now the ONE
// global console (`PATCH /api/v1/mix`, above).

// #183 round 2: push a fully-formed DubRow so a test can assert a terminal state
// (e.g. a dub-ready video WITHOUT stems — stem_status stays null — still renders
// `pripravené`, proving the 2-stream mix path is a first-class ready state).
app.post("/__mock/dabing-add", (req, res) => {
  const b = req.body || {};
  const video_id = Number(b.video_id ?? nextDubId++);
  const dub_status = b.dub_status ?? "ready";
  const row = {
    video_id,
    // #300: a video toggled for dubbing in another playlist keeps that one.
    playlist_id: b.playlist_id ?? DABING_PLAYLIST_ID,
    title: b.title ?? `Dabing ${video_id}`,
    dub_status,
    dub_error: b.dub_error ?? null,
    dub_mix_ratio: b.dub_mix_ratio ?? 1.0,
    dub_file_path: b.dub_file_path ?? "/c/a_dub.flac",
    stem_status: b.stem_status ?? null,
    lyrics_present: !!b.lyrics_present,
    chain_state: b.chain_state ?? chainStateFor(dub_status),
    dub_voice: b.dub_voice ?? null,
    // #300: false = not downloaded yet (the server's gate answers 409).
    playable: b.playable ?? true,
  };
  dubRows.unshift(row);
  res.status(201).json(row);
});

app.post("/__mock/dabing-reset", (_req, res) => {
  dubRows = [];
  nextDubId = 9000;
  playVideoCalls = [];
  res.json({ ok: true });
});

// #233: the production environment the health bar polls every 10 s (and
// `/api/v1/status.environment`), as `sp_core::prod_env::EnvironmentStatus`.
// The mock is no Windows box, so by default it holds the way the server does
// off Windows (checked, ok, a note); `POST /__mock/environment {…}` sends
// those fields over that, `POST /__mock/environment-reset` restores it.
const ENV_HOLDS = {
  checked: true,
  ok: true,
  note: "not Windows: the production environment is checked on Windows only",
  edition_id: null,
  product_name: null,
  build_number: null,
  ltsc: null,
  edition_allowed: null,
  defender_realtime: null,
  defender_passive: null,
  defender_protections_on: null,
  defender_mode: null,
  defender_antivirus_enabled: null,
  antivirus_on: null,
  firewall: {
    domain: null,
    private: null,
    public: null,
    mode: null,
    defaults: [null, null, null],
    dante_leg_group_rules: null,
    block_rules_outside_group: null,
  },
  // #255: the production PC's audio profile: nothing read off Windows, so
  // no note either (a spec sends `audio: {notes: […]}` for the grey
  // "Profil PC" segment).
  audio: {
    soundgrid: null,
    soundgrid_port_mac: null,
    soundgrid_nic: null,
    windows_update: { no_auto_update: null, drivers_excluded: null, store_auto_updates_off: null },
    mmcss: {
      system_responsiveness: null,
      network_throttling_index: null,
      pro_audio_priority: null,
      pro_audio_scheduling_category: null,
    },
    power: { scheme_guid: null, scheme_name: null, core_parking_min_cores_pct: null },
    wired_nics: null,
    notes: [],
  },
  // #255 item D: the two-network facts (none read off Windows).
  two_networks: null,
  problems: [],
  read_errors: [],
  checked_at_ms: null,
};
let environment = { ...ENV_HOLDS };
app.get("/api/v1/environment", (_req, res) => {
  res.json(environment);
});
app.post("/__mock/environment", (req, res) => {
  environment = { ...ENV_HOLDS, ...req.body };
  res.json(environment);
});
app.post("/__mock/environment-reset", (_req, res) => {
  environment = { ...ENV_HOLDS };
  res.json(environment);
});

// #259: the LED wall report the health bar polls every 5 s, as
// `sp_core::wall::WallStatus`. The mock's Resolume uses its simple output,
// so by default the bar shows no wall segment (as on a box whose Resolume
// drives no physical display); `POST /__mock/wall {…}` sends those fields
// over that, `POST /__mock/wall-reset` restores it. #275: the report's
// `songplayer_clip` (whether SongPlayer's clip runs in Resolume) is
// `unknown` by default; the GET stamps its `now_ms` with the mock's clock at
// each answer, as the server does with its own.
const WALL_DEFAULT = {
  checked: true,
  state: "simple_output",
  problems: [],
  read: {
    arena_running: true,
    arena_windows: [],
    arena_output: { advanced: false, preset: null, preset_found: false, displays: [] },
    displays: [],
    nvidia: "not_read",
    connected: null,
    grids: null,
  },
  read_errors: [],
  checked_at_ms: null,
  // #254: the guard that ends a crashed or hung Arena: nothing ended.
  guard: { ends: 0, last: null, phase: "idle" },
  // #275: SongPlayer's clip in Resolume: not read.
  songplayer_clip: {
    state: "unknown",
    clips: [],
    ndi_clips: [],
    since_ms: null,
    now_ms: null,
    read_error: null,
    reader_fault: false,
  },
};
let wall = { ...WALL_DEFAULT };
app.get("/api/v1/wall", (_req, res) => {
  res.json({ ...wall, songplayer_clip: { ...wall.songplayer_clip, now_ms: Date.now() } });
});
app.post("/__mock/wall", (req, res) => {
  wall = { ...WALL_DEFAULT, ...req.body };
  res.json(wall);
});
app.post("/__mock/wall-reset", (_req, res) => {
  wall = { ...WALL_DEFAULT };
  res.json(wall);
});

// #261: the data dir's size on `/api/v1/status` (null until the server's
// first measure). The default: 123,4 GB, the cache 120,0 GB, measured two
// hours before the mock started. `/__mock/data-size {…}` replaces the three
// fields (nulls included); `/__mock/data-size-reset` restores the default.
const GIB = 1_073_741_824;
const DATA_SIZE_DEFAULT = {
  data_dir_bytes: 123 * GIB + Math.floor((4 * GIB) / 10),
  cache_bytes: 120 * GIB,
  data_dir_measured_ms: Date.now() - 2 * 3_600_000,
};
let dataSize = { ...DATA_SIZE_DEFAULT };
app.post("/__mock/data-size", (req, res) => {
  dataSize = {
    data_dir_bytes: req.body.data_dir_bytes ?? null,
    cache_bytes: req.body.cache_bytes ?? null,
    data_dir_measured_ms: req.body.data_dir_measured_ms ?? null,
  };
  res.json(dataSize);
});
app.post("/__mock/data-size-reset", (_req, res) => {
  dataSize = { ...DATA_SIZE_DEFAULT };
  res.json(dataSize);
});

// Status
app.get("/api/v1/status", (_req, res) => {
  res.json({
    version: SP_VERSION,
    obs_connected: false,
    active_scene: null,
    ytdlp_available: true,
    ffmpeg_available: true,
    playlists_count: activePlaylists().length,
    // #51: LAN sp.local advertisement — the dashboard's LanAddress component
    // reads these to show the offline-LAN URL + raw-IP fallback.
    lan_url: "http://sp.local:8920",
    lan_ip: "10.77.9.201",
    dante_refusals: { http: 0, https: 0 },
    // #404: the node's own HTTPS on :443.
    web_tls: webTlsStatus(),
    // #317: the GPU's clocks held while video plays; the mock has no card
    // and nothing that decodes, so a switched-on hold is idle.
    gpu_clocks: gpuClocksStatus(),
    // #229 item C: the node's name and its paid-AI switch, as the server
    // (`paid_ai_held` = the kinds held while off; the mock's lyrics and
    // metadata always are).
    node_name: String(settings.node_name ?? "").trim() || null,
    paid_ai_enabled: paidAiEnabled(settings.paid_ai_enabled),
    paid_ai_held: paidAiEnabled(settings.paid_ai_enabled) ? [] : ["lyrics", "metadata"],
    // #233: the production environment, as `/api/v1/environment`.
    environment,
    // #261: the data dir's size, at the status's top level as the server's.
    ...dataSize,
    // #355: which set of playlist sounds plays, PP's last push received.
    audio_fx_profile: {
      active: fxProfile(settings.audio_fx_profile),
      pp_received_at_ms: playlistFxPpReceipt?.received_at_ms ?? null,
      pp_from_node: playlistFxPpReceipt?.from_node ?? null,
      pp_copies: playlistFxPp.size,
      pp_unmatched: playlistFxPpReceipt?.unmatched ?? [],
      without_pp_copy: playlistFxPpReceipt
        ? playlists.filter((p) => !playlistFxPp.has(p.id)).map((p) => p.name)
        : [],
      now_ms: Date.now(),
      push: null,
    },
  });
});

// Resolume hosts
app.get("/api/v1/resolume/hosts", (_req, res) => {
  res.json(resolumeHosts);
});

app.post("/api/v1/resolume/hosts", (req, res) => {
  const host = { id: nextResolumeId++, ...req.body };
  resolumeHosts.push(host);
  res.status(201).json(host);
});

app.delete("/api/v1/resolume/hosts/:id", (_req, res) => {
  res.status(204).end();
});

// Resolume push-chain health — polled every 5 s by the dashboard's
// ResolumeHealthCard on a spawn_local loop. An empty array means no
// configured hosts / no alerts, which keeps the quiet-by-default card
// hidden. The endpoint must exist so the frontend's async completion
// (snapshot.set) actually runs in the E2E instead of failing to
// deserialize the SPA-fallback index.html.
// #262: the Resolume push-chain health the health bar polls every 5 s. No
// host by default; `POST /__mock/resolume-health {hosts: […]}` sets the
// rows, `POST /__mock/resolume-health {}` clears them.
let resolumeHealth = [];
app.get("/api/v1/resolume/health", (_req, res) => {
  res.json(resolumeHealth);
});
app.post("/__mock/resolume-health", (req, res) => {
  resolumeHealth = Array.isArray(req.body?.hosts) ? req.body.hosts : [];
  res.json(resolumeHealth);
});

// #230: the background hold the health bar polls every 5 s. Not held by
// default; `POST /__mock/background-hold {…}` sets the fields sent (over
// the idle value), `POST /__mock/background-hold-reset` clears it.
const HOLD_IDLE = {
  held: false,
  until_utc_ms: null,
  remaining_s: 0,
  hold_scene: "sp-90s",
  release_scene: "sp-slow",
  held_jobs: [],
};
let backgroundHold = { ...HOLD_IDLE };
app.get("/api/v1/background-hold", (_req, res) => {
  res.json(backgroundHold);
});
app.post("/__mock/background-hold", (req, res) => {
  backgroundHold = { ...HOLD_IDLE, ...req.body };
  res.json(backgroundHold);
});
app.post("/__mock/background-hold-reset", (_req, res) => {
  backgroundHold = { ...HOLD_IDLE };
  res.json(backgroundHold);
});

// #414: `GET /api/v1/crash-restarts` (sp-core `CrashRestarts`): the keeper
// watches and nothing crashed by default. `POST /__mock/crash-restarts
// {kept, ends, error}` sets them (an end's `ago_ms` becomes its `at_ms`),
// `{}` clears them.
let crashRestarts = { kept: true, ends: [], error: null };
app.get("/api/v1/crash-restarts", (_req, res) => {
  res.json({ ...crashRestarts, now_ms: Date.now() });
});
app.post("/__mock/crash-restarts", (req, res) => {
  const { kept = true, ends = [], error = null } = req.body ?? {};
  crashRestarts = {
    kept,
    error,
    ends: ends.map(({ ago_ms, ...end }) => ({
      ...end,
      at_ms: Date.now() - ago_ms,
    })),
  };
  res.json(crashRestarts);
});

// #256: the dashboard's usage log, as the server takes it
// (`sp_core::ui_usage`): `POST /api/v1/ui-usage` reads the body as text
// whatever its content type (a `navigator.sendBeacon` string arrives as
// text/plain), takes at most 200 events, page and control at most 120
// characters, kind click|change|submit|page, no negative stamp, else a 400
// with the fixed text and nothing kept; a kept batch is a 204, each stamp
// capped at the clock. Each kept POST is recorded with
// its content type for the specs (`GET /__mock/ui-usage` → `{posts:
// [{content_type, events}]}`, cleared by `POST /__mock/ui-usage-reset`).
// `GET /api/v1/ui-usage/summary?days=N` (1..=400, default 400) answers the
// server's shape from what was recorded; the mock has no program source, so
// no row counts a use on air.
const UI_USAGE_KINDS = ["click", "change", "submit", "page"];
const UI_USAGE_MAX_EVENTS = 200;
const UI_USAGE_MAX_CHARS = 120;
const UI_USAGE_DAY_MS = 86_400_000;
const UI_USAGE_REFUSAL =
  'a usage batch is {"events": [{"ts_ms", "page", "control", "kind"}]}: at most 200 events, ' +
  "ts_ms not negative, page and control at most 120 characters each, kind click, change, " +
  "submit or page";
const UI_USAGE_DAYS_REFUSAL = "days must be a whole number from 1 to 400";
let uiUsagePosts = [];

// The batch's events as the server keeps them (each stamp capped at the
// clock: a use cannot come after its arrival), or null when it refuses.
function uiUsageEvents(body) {
  let batch = body;
  if (typeof body === "string") {
    try {
      batch = JSON.parse(body);
    } catch {
      return null;
    }
  }
  if (!batch || !Array.isArray(batch.events)) return null;
  if (batch.events.length > UI_USAGE_MAX_EVENTS) return null;
  const events = [];
  for (const e of batch.events) {
    if (!e || !Number.isInteger(e.ts_ms) || e.ts_ms < 0) return null;
    if (typeof e.page !== "string" || typeof e.control !== "string") return null;
    if (!UI_USAGE_KINDS.includes(e.kind)) return null;
    if ([...e.page].length > UI_USAGE_MAX_CHARS) return null;
    if ([...e.control].length > UI_USAGE_MAX_CHARS) return null;
    const ts_ms = Math.min(e.ts_ms, Date.now());
    events.push({ ts_ms, page: e.page, control: e.control, kind: e.kind });
  }
  return events;
}

app.post("/api/v1/ui-usage", express.text({ type: () => true }), (req, res) => {
  const events = uiUsageEvents(req.body);
  if (events === null) {
    res.status(400).type("text/plain").send(UI_USAGE_REFUSAL);
    return;
  }
  uiUsagePosts.push({ content_type: req.get("content-type") || "", events });
  res.status(204).end();
});
// A body sent as JSON that is no JSON fails in the global express.json()
// before the route: answer it as the server does (the fixed text), never
// express's HTML page.
app.use("/api/v1/ui-usage", (err, _req, res, next) => {
  if (!err) {
    next();
    return;
  }
  res.status(400).type("text/plain").send(UI_USAGE_REFUSAL);
});
app.get("/api/v1/ui-usage/summary", (req, res) => {
  let days = 400;
  if (req.query.days !== undefined) {
    const raw = req.query.days;
    const n = typeof raw === "string" && /^[0-9]+$/.test(raw) ? Number(raw) : 0;
    if (n < 1 || n > 400) {
      res.status(400).type("text/plain").send(UI_USAGE_DAYS_REFUSAL);
      return;
    }
    days = n;
  }
  const now_ms = Date.now();
  const from_ms = now_ms - days * UI_USAGE_DAY_MS;
  const groups = new Map();
  for (const post of uiUsagePosts) {
    for (const e of post.events) {
      if (e.ts_ms < from_ms) continue;
      const key = JSON.stringify([e.page, e.control, e.kind]);
      const g = groups.get(key) ?? {
        page: e.page,
        control: e.control,
        kind: e.kind,
        count: 0,
        days: new Set(),
        first_ms: e.ts_ms,
        last_ms: e.ts_ms,
      };
      g.count += 1;
      g.days.add(new Date(e.ts_ms).toDateString());
      g.first_ms = Math.min(g.first_ms, e.ts_ms);
      g.last_ms = Math.max(g.last_ms, e.ts_ms);
      groups.set(key, g);
    }
  }
  // SQLite's own text order (by code point), never the locale's.
  const cmp = (a, b) => (a < b ? -1 : a > b ? 1 : 0);
  const order = (a, b) =>
    b.count - a.count || cmp(a.page, b.page) || cmp(a.control, b.control) || cmp(a.kind, b.kind);
  const rows = [...groups.values()].sort(order).map((g) => ({
    page: g.page,
    control: g.control,
    kind: g.kind,
    count: g.count,
    days_used: g.days.size,
    first_ms: g.first_ms,
    last_ms: g.last_ms,
    on_air: 0,
  }));
  const events = rows.reduce((sum, r) => sum + r.count, 0);
  const first_ms = rows.length ? Math.min(...rows.map((r) => r.first_ms)) : null;
  res.json({ now_ms, days, from_ms, events, first_ms, rows });
});
app.get("/__mock/ui-usage", (_req, res) => {
  res.json({ posts: uiUsagePosts });
});
app.post("/__mock/ui-usage-reset", (_req, res) => {
  uiUsagePosts = [];
  res.json({ posts: uiUsagePosts });
});

// #265: the node's song block list, as the server's routes
// (`api/blocked.rs`): GET the list (newest first), POST {youtube_id} → 201
// with the stored row (404 for a song the node has no row of; a second
// block keeps the first one), DELETE → 204 (404 when not blocked). The
// title is the wall's text (`song_block::shown_title`). Reset with
// `POST /__mock/blocked-reset`.
let blockedSongs = [];
function wallTitle(song, artist) {
  if (song && artist) return `${song} - ${artist}`;
  return song || artist || "";
}
function shownTitle(v) {
  return wallTitle((v.song ?? "").trim(), (v.artist ?? "").trim()) || (v.title ?? "").trim();
}
app.get("/api/v1/blocked", (_req, res) => {
  // The server's order: the newest block first, then by YouTube id.
  res.json(
    [...blockedSongs].sort(
      (a, b) =>
        b.blocked_at_ms - a.blocked_at_ms ||
        (a.youtube_id < b.youtube_id ? -1 : a.youtube_id > b.youtube_id ? 1 : 0),
    ),
  );
});
app.post("/api/v1/blocked", (req, res) => {
  const youtubeId = typeof req.body?.youtube_id === "string" ? req.body.youtube_id.trim() : null;
  if (youtubeId === null) {
    res.status(422).send("missing field `youtube_id`");
    return;
  }
  const rows = videos.filter((v) => v.youtube_id === youtubeId);
  if (rows.length === 0) {
    res.status(404).send("no such song on this node");
    return;
  }
  let stored = blockedSongs.find((b) => b.youtube_id === youtubeId);
  if (!stored) {
    const row = rows.find((v) => (v.song ?? "").trim() !== "") ?? rows[0];
    stored = { youtube_id: youtubeId, title: shownTitle(row), blocked_at_ms: Date.now() };
    blockedSongs.push(stored);
  }
  res.status(201).json(stored);
});
app.delete("/api/v1/blocked/:youtube_id", (req, res) => {
  const before = blockedSongs.length;
  blockedSongs = blockedSongs.filter((b) => b.youtube_id !== req.params.youtube_id);
  if (blockedSongs.length === before) {
    res.status(404).send("the song is not blocked");
    return;
  }
  res.status(204).end();
});
app.post("/__mock/blocked-reset", (_req, res) => {
  blockedSongs = [];
  res.json({ blocked: blockedSongs });
});

// NDI genlock health (#150) — polled every 1 s by the dashboard's
// GlobalLockBadge (which fills store.ndi_health for the per-card LockBadges).
// Mirrors the real `GET /api/v1/ndi/health` array of PipelineHealthSnapshot:
// per output `lock_state` (#149) / `lock_reason`, `clock` (#146),
// `pacing` (#147), `audio` (#148). Mutable so a test can drive all three
// states via `POST /__mock/ndi-health` (`POST /__mock/ndi-health-reset` puts
// the default back). #229: every row carries `open_failures` (`null` while no
// video failed to open since the last song started), as the server's does.
// #279 P3a: and `gpu_decoded` (its song decodes GPU-resident; the Player
// offers its live preview all the same, `player-gpu-preview.spec.ts`).
//
// Default fixture exercises the three badges at once:
//   - SP-worship   → LOCKED   (live, clock ok)
//   - SP-background → DEGRADED (live, "resync in 60 s")
//   - SP-live       → UNLOCKED (Idle → non-live, "pacing disabled")
// The global summary counts only LIVE outputs, so it resolves to
// `DEGRADED — SP-background` (the non-live UNLOCKED SP-live is ignored).
const NDI_HEALTH_DEFAULT = [
  {
    ndi_name: "SP-worship",
    playlist_id: 1,
    state: "Playing",
    // #201 round 2: the raw transport the API now exposes (default from state).
    transport: "Playing",
    // #168 r6b: decoder source fps, additive; the UI ignores it (30-fps fixture).
    source_fps: 30,
    lock_state: "LOCKED",
    lock_reason: "locked",
    clock: { is_locked: true, mode: "LOCK", offset_ns: 1200, clock_ok: true },
    pacing: {
      enabled: true,
      late_frames: 0,
      jitter_p99_us: 40,
      repeats: 0,
      resyncs: 0,
      lag_slots: 0,
      av_align_err_ms: 0.4,
    },
    audio: { underruns: 0 },
    open_failures: null,
    gpu_decoded: false,
  },
  {
    ndi_name: "SP-background",
    playlist_id: 2,
    state: "Playing",
    transport: "Playing",
    source_fps: 30,
    lock_state: "DEGRADED",
    lock_reason: "resync in 60 s",
    clock: { is_locked: true, mode: "LOCK", offset_ns: 950, clock_ok: true },
    pacing: {
      enabled: true,
      late_frames: 0,
      jitter_p99_us: 55,
      repeats: 0,
      resyncs: 1,
      lag_slots: 0,
      av_align_err_ms: -0.6,
    },
    audio: { underruns: 0 },
    open_failures: null,
    gpu_decoded: false,
  },
  {
    ndi_name: "SP-live",
    playlist_id: 184,
    state: "Idle",
    transport: "Idle",
    source_fps: 30,
    lock_state: "UNLOCKED",
    lock_reason: "pacing disabled",
    clock: { is_locked: false, mode: "", offset_ns: null, clock_ok: false },
    pacing: {
      enabled: false,
      late_frames: 0,
      jitter_p99_us: 0,
      repeats: 0,
      resyncs: 0,
      lag_slots: 0,
      av_align_err_ms: 0,
    },
    audio: { underruns: 0 },
    open_failures: null,
    gpu_decoded: false,
  },
];

let ndiHealth = structuredClone(NDI_HEALTH_DEFAULT);

// #229: like the server, a row's `open_failures` carries `retry_in_ms`, the
// wait left until `retry_at_ms` read at this request (0 once due). Its
// `on_program` (the pending retry belongs to the playlist as
// SP-program's source, ROZHODNUTÉ 6029773698) passes through as a spec set
// it; absent, the Player reads `false`.
app.get("/api/v1/ndi/health", (_req, res) => {
  const now = Date.now();
  res.json(
    [...ndiHealth, ...presWebRows()].map((row) => {
      const f = row.open_failures;
      if (!f) return row;
      const left = f.retry_at_ms == null ? null : Math.max(0, f.retry_at_ms - now);
      return { ...row, open_failures: { ...f, retry_in_ms: left } };
    }),
  );
});

// Admin: replace the NDI health fixture with the posted JSON array.
// Test-only — used by the frontend spec to flip the global badge to LOCKED.
app.post("/__mock/ndi-health", (req, res) => {
  if (!Array.isArray(req.body)) {
    res.status(400).json({ error: "expected a JSON array" });
    return;
  }
  ndiHealth = req.body;
  res.json({ status: "set", count: ndiHealth.length });
});

// Admin: put the default NDI health fixture back (#229: a spec that sets
// `open_failures` restores the rows other specs read).
app.post("/__mock/ndi-health-reset", (_req, res) => {
  ndiHealth = structuredClone(NDI_HEALTH_DEFAULT);
  res.json({ status: "reset", count: ndiHealth.length });
});

// #209 program bus: mirrors the real `GET /api/v1/program` /
// `POST /api/v1/program/cut` (404 for an unknown playlist). The mock applies a
// cut at once (the real one lands on the boundary after next).
// `sound` (#450) is the held sound's source, null = it follows the picture.
let programState = { source: 1, sound: null, previous: null, cuts: 0, transitions: 0, mixed: 0 };
let programLastCut = null;
// #215: the mock runs no program sender, so a spec can inject a running fade
// window (`/__mock/program-transition-active`); cleared by
// `/__mock/program-reset`. A spec can also set SP-program's receiver count
// (`/__mock/program-connections`, #221 B4 step 6).
let programActiveWindow = null;
let programConnections = 0;
// #357: SP-program's NDI listing state (`/__mock/program-ndi-listing`).
let programNdiListing = "discoverable";
// #221 test-only: answer `cut_refused: null` (the server could not read its
// playlists), so the dashboard disables nothing while the cut still refuses
// (`/__mock/program-refusals-hidden {hidden}`, cleared by
// `/__mock/program-reset`).
let programRefusalsHidden = false;
// #215: the program transition — mirrors the server's `effective_spec`:
// `cut` → a Cut, `fade` → a Fade of `program_transition_ms` (the operator's
// choice); anything else (none, the retired `obs`) → the default Fade of
// `program_transition_ms` (`fallback`).
function transitionMode() {
  const mode = (settings.program_transition || "").trim();
  return mode === "fade" || mode === "cut" ? mode : null;
}
function transitionMs() {
  const raw = (settings.program_transition_ms || "").trim();
  const ms = /^\d+$/.test(raw) ? Number.parseInt(raw, 10) : 0;
  return ms >= 1 ? ms : 300;
}
function fadeSpec(ms, source) {
  return {
    kind: "fade",
    duration_ms: ms,
    n_slots: Math.min(300, Math.max(1, Math.round((ms * 30) / 1000))),
    source,
  };
}
function transitionSpec() {
  const mode = transitionMode();
  if (mode === "cut") {
    return { kind: "cut", duration_ms: 0, n_slots: 0, source: "setting" };
  }
  if (mode === "fade") {
    return fadeSpec(transitionMs(), "setting");
  }
  return fadeSpec(transitionMs(), "fallback");
}
function programBody() {
  return {
    ndi_name: "SP-program",
    source: programState.source,
    // #450: the source of the sound, and whether it was chosen apart.
    sound_source: programState.sound ?? programState.source,
    sound_held: programState.sound !== null,
    // #221 B4 step 6: SP-program's receiver expectation, as
    // `ndi_health_expect::program_degraded_reason` decides it for a POLLED
    // count (the mock has no unpolled state: its count is always a reading).
    degraded_reason:
      programState.source !== null && programConnections < 1
        ? "no NDI receiver on SP-program"
        : null,
    // #221 ROZHODNUTÉ 6022247729: the playlists a cut refuses now.
    cut_refused: programRefusalsHidden ? null : cutRefused(),
    previous: programState.previous,
    cut_boundary_100ns: programState.cuts > 0 ? 17900000000000000 : null,
    health: {
      forwarded: 0,
      filled: 0,
      late_dropped: 0,
      resyncs: 0,
      coalesced: 0,
      cuts: programState.cuts,
      submitted: 0,
      connections: programConnections,
      last_stamp_100ns: 0,
      // #210: the sender's per-boundary timing (mirrors
      // `BoundaryTimingStatus`); the mock sends no boundary.
      timing: {
        boundaries: 0,
        ready_late_us_max: 0,
        vban_feed_late_us_max: 0,
        submit_us_max: 0,
        ready_late_over_5ms: 0,
        vban_feed_late_over_5ms: 0,
        submit_over_5ms: 0,
        vban_feed_late_over_10ms: 0,
        vban_feed_late_over_budget: 0,
        warned: 0,
      },
    },
    // #215: the transition the next cut uses; the mock applies a cut at once,
    // so each cut counts as done and a window runs only when a spec injects one.
    transition: {
      ...transitionSpec(),
      active: programActiveWindow,
      transitions_done: programState.transitions,
      mixed_boundaries: programState.mixed,
      side_fills: 0,
      // #215 cue gate: the mock's cut never waits for a live pair.
      cue_wait_boundaries: 0,
      cue_timeouts: 0,
    },
    // #233: every audio output (mirrors `audio_out::OutputStatus`) from the
    // stored list, like the server's outputs task; the mock "runs" every
    // enabled entry. #210's top-level `vban` block moved under each entry.
    audio_network_rate: Number(settings.audio_network_rate || 48000),
    outputs_problems: mockOutputsProblems(),
    outputs: mockOutputs(),
    // #223 S2: SP-program-MAX (mirrors `MaxStatus`). The setting is ON unless
    // it says "false"; the mock has no GPU, like the Linux server: unsupported.
    max: {
      enabled: String(settings.program_max_enabled ?? "").trim() !== "false",
      state: "unsupported",
      width: 3840,
      height: 2160,
      submitted: 0,
      coalesced: 0,
      failed: 0,
      upload_us_p99: 0,
      draw_us_p99: 0,
      send_us_p99: 0,
      // #279 P0: what the composes upload (MB/s, pictures/s); no GPU here.
      upload_mb_s: 0,
      uploads_per_s: 0,
      send_at_us_p50: 0,
      send_at_us_p99: 0,
      send_at_us_max: 0,
      send_late: 0,
      // #223 follow-up: no GPU, no display output to pace on.
      vblank_output: null,
      vblank_state: null,
      vblank_tracking: false,
      vblank_period_ns: 0,
      vblank_phase_us: mockVblankPhaseUs(),
      // #251: where each compose starts after the vblank (the setting).
      compose_phase_us: mockComposePhaseUs(),
      send_off_grid: 0,
      send_phase_us_p50: 0,
      send_phase_us_p99: 0,
      compose_phase_us_p50: 0,
      compose_phase_us_p99: 0,
      compose_late: 0,
      // #317: the last late composes / sends {utc_ms, kind, late_us, after_offer_us}.
      late_events: [],
      slot_repicks: 0,
      device_resets: 0,
      sender_backoffs: 0,
      spout_name: "SP-program-MAX",
      adapter: null,
      // #243 follow-up: the program that keeps Spout's sender list (none).
      list_holder: null,
      // #239: the SP-program Spout sender (1920x1080) next to MAX.
      fhd: mockFhdStatus(),
      // #272: the grid the sends follow; no boundary and no wall-bridge here.
      arena: {
        grid: "none",
        engine: "not_asked",
        offset_us:
          String(settings.program_max_arena_offset_ms ?? "").trim().toLowerCase() === "off"
            ? null
            : mockPhaseUs(settings.program_max_arena_offset_ms, 12200),
        arrival_age_ms: null,
        period_ns: 0,
        send_to_arrival_us_p1: 0,
        send_to_arrival_us_p50: 0,
        send_to_arrival_us_p99: 0,
        steps: 0,
        source_changes: 0,
      },
    },
    // #279: NDI SP-program's feed (mirrors `ndi_feed::NdiStatus`). The mock
    // sends nothing, so no picture is late.
    ndi: {
      delay_slots: 1,
      fourcc: "UYVA",
      stale: false,
      repeats: 0,
      readback_late: 0,
      readback_late_events: [],
      feed_coalesced: 0,
      readback_us_p99: 0,
      uyvy_us_p99: 0,
      // #403: NDI SP-program audio's own gain (`program_ndi_gain_db`).
      gain_db: ndiGainDb(settings.program_ndi_gain_db),
      gain_limited_frames: 0,
      // #305 item 3: SP-program's discoverability (mirrors
      // `ndi_discover::DiscoverStatus`); the mock reads it as listed.
      discoverable: {
        state: programNdiListing,
        since_ms: 0,
        seen_at_ms: 0,
        address: programNdiListing === "on_dante_network" ? "10.77.7.107:5961" : "127.0.0.1:5961",
        on_dante: programNdiListing === "on_dante_network",
        reads: 1,
        misses: 0,
        expected: "MOCK (SP-program)",
        reason: null,
      },
    },
    // #279 P3a: the compositor's sides (mirrors `program_max::GpuStatus`);
    // the mock composes nothing.
    gpu: {
      gpu_sides_per_s: 0,
      cpu_sides_per_s: 0,
      km_acquire_timeouts: 0,
      abandoned: 0,
      open_failures: 0,
      gpu_opens: 0,
    },
  };
}
// #239: `max.fhd` (mirrors `FhdStatus`). Its setting is ON unless it says
// "false"; it is off with a reason while MAX or its own setting is off (MAX
// first, the server's `fhd_off_reason`); the mock has no GPU: unsupported.
function mockFhdStatus() {
  const maxOn = String(settings.program_max_enabled ?? "").trim() !== "false";
  const fhdOn = String(settings.program_spout_fhd_enabled ?? "").trim() !== "false";
  return {
    enabled: fhdOn,
    state: "unsupported",
    reason: !maxOn ? "max_off" : !fhdOn ? "setting_off" : null,
    spout_name: "SP-program",
    listed_width: 0,
    listed_height: 0,
    submitted: 0,
    failed: 0,
    sender_backoffs: 0,
    spout_relists: 0,
    // #251 step 2: no upload_us_p99 (the FHD target is drawn from MAX's
    // upload); draw_us_p99 is its own part of the draw.
    draw_us_p99: 0,
    send_us_p99: 0,
  };
}
// #223 follow-up: `program_max_vblank_phase_ms` in µs by the server's rule
// (`sp_core::config::program_max_vblank_phase_us`): ms from 0 to under
// 1000, rounded to the µs, else 14000.
function mockVblankPhaseUs() {
  return mockPhaseUs(settings.program_max_vblank_phase_ms, 14000);
}
// #251: `program_max_compose_phase_ms` by the same rule, else 13000
// (`sp_core::config::program_max_compose_phase_us`).
function mockComposePhaseUs() {
  return mockPhaseUs(settings.program_max_compose_phase_ms, 13000);
}
function mockPhaseUs(stored, fallback) {
  const raw = String(stored ?? "").trim();
  const ms = raw === "" ? NaN : Number(raw);
  return Number.isFinite(ms) && ms >= 0 && ms < 1000 ? Math.round(ms * 1000) : fallback;
}
// #233: the outputs as `GET /api/v1/program` lists them, from the stored
// list (an unreadable one lists nothing); an enabled VBAN entry carries its
// `vban` telemetry like the server's (the fields the dashboard and the
// gates read, no traffic).
function mockStoredOutputs() {
  let list = [];
  try {
    list = JSON.parse(settings.audio_outputs_stamp || "[]");
  } catch {
    list = [];
  }
  return Array.isArray(list) ? list : [];
}
// #233: stored entries the mock's "outputs task" skips (`/__mock/outputs-skip
// {ids}`, cleared by `/__mock/settings-reset`): not in `outputs[]`, each named
// in `outputs_problems` as the server names a skipped entry.
const outputsSkipped = new Set();
app.post("/__mock/outputs-skip", (req, res) => {
  outputsSkipped.clear();
  for (const id of (req.body && req.body.ids) || []) outputsSkipped.add(String(id));
  res.json({ skipped: [...outputsSkipped] });
});
function mockOutputsProblems() {
  return mockStoredOutputs().flatMap((e, i) =>
    outputsSkipped.has(e.id) ? [`entry ${i + 1} (id ${shownId(e.id)}): type must be vban or asio`] : [],
  );
}
// #233 lane 3: ASIO outputs the mock holds waiting (`/__mock/asio-state
// {id, reason_code, reason, retry_in_s}`), and running ones whose servo has
// not measured a window yet (`/__mock/asio-measuring {ids}`: latency 0), all
// cleared by `/__mock/settings-reset`.
const asioHeld = new Map();
const asioMeasuring = new Set();
app.post("/__mock/asio-measuring", (req, res) => {
  for (const id of (req.body || {}).ids || []) asioMeasuring.add(String(id));
  res.json({ measuring: [...asioMeasuring] });
});
app.post("/__mock/asio-state", (req, res) => {
  const b = req.body || {};
  asioHeld.set(String(b.id), {
    reason_code: b.reason_code ?? null,
    reason: b.reason ?? null,
    retry_in_s: b.retry_in_s ?? null,
  });
  res.json({ held: [...asioHeld.keys()] });
});
// #233 release review: VBAN outputs the mock holds waiting (`/__mock/vban-state
// {id, reason_code, reason}`, as the server's `vban_reason_code`), cleared by
// `/__mock/settings-reset`.
const vbanHeld = new Map();
app.post("/__mock/vban-state", (req, res) => {
  const b = req.body || {};
  vbanHeld.set(String(b.id), { reason_code: b.reason_code ?? null, reason: b.reason ?? null });
  res.json({ held: [...vbanHeld.keys()] });
});
// #233 (the owner's resampling row): a running ASIO output's resampling
// figures the mock serves instead of its defaults (`/__mock/asio-resampling
// {id, ...fields of outputs[i].asio}`), cleared by `/__mock/settings-reset`.
const asioResampling = new Map();
app.post("/__mock/asio-resampling", (req, res) => {
  const { id, ...fields } = req.body || {};
  asioResampling.set(String(id), fields);
  res.json({ set: [...asioResampling.keys()] });
});
// #289: an entry's delay, ms (`audio_delay::DEFAULT_DELAY_MS` when absent),
// and the least one an ASIO / Dante output here can play: the splice's hold,
// a callback, the guard, the hand-off, the resampler, the device.
const mockDelay = (e) => e.delay_ms ?? 85;
const ASIO_MIN_DELAY_MS = 22.333;
// An ASIO entry as the server lists it: the driver "runs" at the network
// rate (Int32LSB, 128 frames); a disabled one carries no `asio`.
function mockAsioOutput(e, network) {
  const enabled = e.enabled !== false;
  const held = asioHeld.get(e.id);
  const running = enabled && !held;
  // #289: the delay counts from the stamp (never under the least one); an
  // entry from before (`hand_off_delay`) adds two slots, the resampler and
  // the device to its number.
  const old = e.hand_off_delay === true;
  const min = running ? ASIO_MIN_DELAY_MS : null;
  const plays = old ? 70.667 + mockDelay(e) : Math.max(mockDelay(e), ASIO_MIN_DELAY_MS);
  const latency = running && !asioMeasuring.has(e.id) ? plays : 0;
  return {
    id: e.id,
    type: "asio",
    name: e.name,
    enabled,
    state: !enabled ? "disabled" : held ? "waiting" : "running",
    reason: enabled && held ? held.reason : null,
    rate: enabled ? network : 0,
    format: enabled ? "Int32LSB" : "",
    channels: 2,
    delay_ms: mockDelay(e),
    gain_db: e.gain_db || 0,
    gain_limited_frames: 0,
    latency_ms: latency,
    min_delay_ms: min,
    blocks_sent: 0,
    blocks_dropped: 0,
    ...(enabled
      ? {
          asio: {
            driver: e.asio.driver,
            channels: e.asio.channels,
            driver_rate: network,
            buffer_frames: 128,
            out_channels: 64,
            sample_type: "Int32LSB",
            ppm: running ? 0.4 : 0,
            rate_ppm: running ? 0.4 : 0,
            locked: running,
            latency_ms: latency,
            stamp_delay_ms: running ? (old ? plays : mockDelay(e)) : null,
            min_delay_ms: min,
            offset_ms: 0,
            slew_eta_s: null,
            underruns: 0,
            late_blocks: 0,
            thin_margins: 0,
            resets: 0,
            hard_recentres: 0,
            last_hard_recentre: null,
            resyncs: 0,
            callback_gap_max_ms: 1.3,
            late_callbacks: 0,
            fast_callbacks: 0,
            last_late_callback: null,
            overflows: 0,
            overloads: 0,
            retry_in_s: held ? held.retry_in_s : null,
            reason_code: held ? held.reason_code : null,
            ...(running ? asioResampling.get(e.id) || {} : {}),
          },
        }
      : {}),
  };
}
// #285: a Dante entry as the server lists it: the ASIO worker's line, its
// `type`, and the stack's figures while it runs. The worker hands the device
// the program's 48 kHz whatever the network's rate (dlink converts on the
// device, #285 step 2), so its rate is 48 kHz.
function mockDanteOutput(e) {
  const line = mockAsioOutput({ ...e, asio: { driver: e.dante.device, channels: [0, 1] } }, 48000);
  const dante = {
    ip: e.dante.ip || "10.77.7.21",
    clock_ready: true,
    live_flows: 1,
    late_bins: [900, 12, 0, 0, 0, 0],
    late_max_us: 420,
    send_max_us: 60,
    pump_late: 0,
    pump_missed: 0,
    pump_overruns: 0,
    tx_send_errors: 0,
    // #325: dstack v0.6.127's pump wakes and thread scheduling.
    pump_rebootstraps: 0,
    pump_rebootstraps_late: 0,
    pump_rebootstraps_clock_back: 0,
    pump_rebootstraps_reanchor: 0,
    pump_rebootstraps_retime: 0,
    wake_behind_max_us: 640,
    wake_behind_minute_max_us: 410,
    wake_behind_buckets: [5400, 12, 0, 0, 0, 0, 0, 0],
    late_wakes: 0,
    late_wakes_recent: [],
    threads: [
      { thread: "pump", scheduling: "mmcss_high", mmcss_task: 2 },
      { thread: "tx", scheduling: "mmcss_high", mmcss_task: 3 },
    ],
  };
  return { ...line, type: "dante", ...(line.state === "running" ? { dante } : {}) };
}

function mockOutputs() {
  const list = mockStoredOutputs().filter((e) => !outputsSkipped.has(e.id));
  const network = Number(settings.audio_network_rate || 48000);
  return list.map((e) => {
    if (e.type === "asio") return mockAsioOutput(e, network);
    if (e.type === "dante") return mockDanteOutput(e);
    const rate = e.rate === "network" || e.rate === undefined ? network : Number(e.rate);
    const enabled = e.enabled !== false;
    const held = enabled ? vbanHeld.get(e.id) : undefined;
    // #289: the hold, the hand-off and the rate converter.
    const min = 15 + ({ 44100: 2.698, 88200: 2.71, 96000: 2.708, 192000: 2.708 }[rate] ?? 0);
    return {
      id: e.id,
      type: e.type,
      name: e.name,
      enabled,
      state: !enabled ? "disabled" : held ? "waiting" : "running",
      reason: held ? held.reason : null,
      ...(held && held.reason_code ? { reason_code: held.reason_code } : {}),
      rate,
      format: (e.vban && e.vban.format) || "int24",
      channels: 2,
      delay_ms: mockDelay(e),
      gain_db: e.gain_db || 0,
      gain_limited_frames: 0,
      latency_ms: Math.max(mockDelay(e), min),
      min_delay_ms: min,
      blocks_sent: 0,
      blocks_dropped: 0,
      ...(enabled && e.vban
        ? {
            vban: {
              enabled: true,
              running: true,
              stream_name: e.vban.stream_name || "sp-program",
              blocks_sent: 0,
              packets_sent: 0,
              send_errors: 0,
              blocks_dropped: 0,
              blocks_substituted: 0,
              gaps: 0,
              late_sends: 0,
              late_max_us: 0,
              late_events: [],
              send_interval_p99_us: 0,
              frame_counter: 0,
              slew_owed_us: 0,
              targets: [{ target: `${e.vban.host}:${e.vban.port}`, addr: null, error: null }],
            },
          }
        : {}),
    };
  });
}

// #360: the screen share — mirrors `ShareStatus` (`sp_core::screen_share`)
// from the mock's one share socket: a hello starts the session, every binary
// frame is counted by kind (`GET /__mock/share-stats`), a closed socket ends
// it. The mock sends the status every second like the server.
let shareSession = null; // { name, has_audio, rate }
const freshShareStats = () => ({ hellos: 0, key: 0, delta: 0, audio: 0, audio_bytes: 0, refused: 0, first_video: null, silence_frames: 0, taken_back: 0, parts: 0, beats: 0, sound_breaks: 0, rates: [] });
let shareStats = freshShareStats();
let shareDropped = 0; // of this session; POST /__mock/share-drop: one more
let shareNeedsKey = false; // since the last drop no key unit came
app.post("/__mock/share-drop", (_req, res) => {
  shareDropped += 1;
  shareNeedsKey = true;
  res.json({ ok: true });
});
function shareBody() {
  const s = shareSession;
  return {
    id: -3,
    label: "Zdieľanie NB",
    state: s ? "playing" : "idle",
    connected: !!s,
    sharer: s ? s.name : null,
    has_audio: !!(s && s.has_audio),
    audio_rate: s && s.has_audio ? s.rate : 0,
    buffer_ms: s && s.has_audio ? 400 : 0,
    target_ms: 400,
    ppm: 0,
    rate_ppm: 0,
    locked: false,
    underruns: 0,
    decode_errors: 0,
    video_dropped: shareDropped,
    needs_key: shareNeedsKey,
    keys_done: s ? s.keys : 0,
    sound_breaks: shareStats.sound_breaks,
    sound_breaks_suppressed: 0,
    fps_in: s ? 30 : 0,
    pictures: shareStats.key + shareStats.delta,
    shown: shareStats.key + shareStats.delta,
    skips: 0,
    overflow_frames: 0,
    sound_frames: shareStats.audio_bytes / 4,
    filled_frames: shareStats.silence_frames - shareStats.taken_back,
    video_size: null,
    sessions: shareStats.hellos,
    refused: shareStats.refused,
    boundaries: 0,
    resyncs: 0,
    airplay: airplayBody(),
    cast: castBody(),
  };
}
app.get("/__mock/share-stats", (_req, res) => {
  res.json({ ...shareStats, connected: !!shareSession });
});
app.post("/__mock/share-reset", (_req, res) => {
  shareStats = freshShareStats();
  shareDropped = 0;
  shareNeedsKey = false;
  res.json({ ok: true });
});

app.get("/api/v1/program", (_req, res) => {
  res.json({ ...programBody(), share: shareBody() });
});
app.post("/api/v1/program/cut", (req, res) => {
  // #450: `sound` = an id (held), null (follows the picture) or left out;
  // `source` left out = the picture stays.
  const { source: asked = null, sound } = req.body ?? {};
  if (asked === null && sound === undefined) {
    res.status(400).send("name a source or a sound");
    return;
  }
  const source = asked === null ? programState.source : Number(asked);
  const known = (id) => activePlaylists().some((p) => p.id === id);
  if (sound !== undefined && sound !== null && !known(sound)) {
    res.status(404).send("unknown playlist");
    return;
  }
  if (source === -3) {
    // #360: the screen share is a source only while a sharer is connected.
    if (!shareSession) {
      res.status(404).send("nobody shares a screen");
      return;
    }
  } else if (source !== -2 && !activePlaylists().some((p) => p.id === source)) {
    // #245: -2 is Blank, SongPlayer's own black, always a source.
    res.status(404).send("unknown playlist");
    return;
  }
  // Every body that reaches a cut decision, refused ones included, so a spec
  // can prove a disabled button posted nothing.
  programLastCut = req.body;
  // #221 ROZHODNUTÉ 6022247729: an inactive or scene-less playlist is
  // refused (409) and nothing changes.
  const refusal =
    (asked === null || source === -2 || source === -3 ? null : cutRefusal(source)) ??
    (sound ? cutRefusal(sound) : null);
  if (refusal !== null) {
    res.status(409).json({ reason: refusal, error: CUT_REFUSAL_TEXT[refusal] });
    return;
  }
  // The server's `program_switch::held_after`.
  const toPresentation = activePlaylists().find((p) => p.id === source)?.kind === "presentation";
  const keeps = asked === null || toPresentation;
  const held = sound !== undefined ? sound : keeps ? programState.sound : null;
  programState = { ...programState, sound: held };
  if (held !== null && playingOffAir.delete(held)) broadcastPlaybackState(held, "Playing", "Playing");
  if (programState.source !== source) {
    programState = {
      source,
      sound: held,
      previous: programState.source,
      cuts: programState.cuts + 1,
      transitions: programState.transitions + 1,
      mixed: programState.mixed + transitionSpec().n_slots,
    };
    if (playingOffAir.delete(source)) broadcastPlaybackState(source, "Playing", "Playing");
  }
  res.json({ ...programBody(), share: shareBody() });
});
// #147: mirrors `GET /api/v1/program/trace` (`playback::program_trace::
// TraceAnswer`): the mock runs no SP-program sender, so the trace holds no
// record; the window, its clamp to 2 min and the 400 refusals (a fixed text,
// never the value sent) are the server's.
const TRACE_MAX_SPAN_MS = 120000;
const TRACE_COLUMNS = [
  "utc_ms",
  "wire_100ns",
  "source",
  "kind",
  "live",
  "taken_us",
  "fed_us",
  "submit_start_us",
  "submitted_us",
  "late",
  "close",
  "song",
];
function traceBound(raw) {
  if (raw === undefined) return { ok: true, value: null };
  if (typeof raw !== "string" || !/^[+-]?\d+$/.test(raw)) return { ok: false };
  return { ok: true, value: Number.parseInt(raw, 10) };
}
app.get("/api/v1/program/trace", (req, res) => {
  const from = traceBound(req.query.from_utc_ms);
  if (!from.ok) {
    res.status(400).send("from_utc_ms must be an integer (UTC ms)");
    return;
  }
  const to = traceBound(req.query.to_utc_ms);
  if (!to.ok) {
    res.status(400).send("to_utc_ms must be an integer (UTC ms)");
    return;
  }
  const toMs = to.value ?? Date.now();
  const fromMs = from.value ?? toMs - TRACE_MAX_SPAN_MS;
  if (fromMs > toMs) {
    res.status(400).send("from_utc_ms is after to_utc_ms");
    return;
  }
  const clamped = toMs - fromMs > TRACE_MAX_SPAN_MS;
  res.json({
    from_utc_ms: fromMs,
    to_utc_ms: clamped ? fromMs + TRACE_MAX_SPAN_MS : toMs,
    clamped,
    max_span_ms: TRACE_MAX_SPAN_MS,
    capacity: 18000,
    held: 0,
    oldest_utc_ms: null,
    newest_utc_ms: null,
    clumps: { boundaries: 0, late: 0, close: 0, songs: 0 },
    columns: TRACE_COLUMNS,
    rows: [],
  });
});
// Test-only: the last cut body the dashboard posted (backend-effect check).
app.get("/__mock/program-last-cut", (_req, res) => {
  res.json({ body: programLastCut });
});
app.post("/__mock/program-reset", (_req, res) => {
  programState = { source: 1, sound: null, previous: null, cuts: 0, transitions: 0, mixed: 0 };
  playingOffAir.clear();
  programLastCut = null;
  programActiveWindow = null;
  programConnections = 0;
  programRefusalsHidden = false;
  programNdiListing = "discoverable";
  res.json({ status: "reset" });
});
// #357 test-only: SP-program's NDI listing state
// (`ndi.discoverable.state`), `{state}`; reset to "discoverable".
app.post("/__mock/program-ndi-listing", (req, res) => {
  const state = req.body?.state;
  programNdiListing = typeof state === "string" ? state : "discoverable";
  res.json({ state: programNdiListing });
});
app.post("/__mock/program-refusals-hidden", (req, res) => {
  programRefusalsHidden = req.body?.hidden === true;
  res.json({ hidden: programRefusalsHidden });
});
// #221 B4 step 6 test-only: SP-program's NDI receiver count
// (`health.connections`), `{connections: N}`.
app.post("/__mock/program-connections", (req, res) => {
  const n = Number(req.body?.connections);
  programConnections = Number.isInteger(n) ? n : 0;
  res.json({ connections: programConnections });
});
// #215 test-only: a running fade window of `progress` % (mirrors
// `ActiveWindow`), or `{}` for none.
app.post("/__mock/program-transition-active", (req, res) => {
  const progress = req.body?.progress;
  programActiveWindow =
    typeof progress === "number"
      ? {
          from: programState.previous,
          to: programState.source,
          start_boundary_100ns: 17900000000000000,
          n_slots: transitionSpec().n_slots,
          served_slots: Math.round((progress * transitionSpec().n_slots) / 100),
          progress,
        }
      : null;
  res.json({ active: programActiveWindow });
});

// Lyrics pipeline queue
app.get('/api/v1/lyrics/queue', (_req, res) => {
  res.json({
    bucket0_count: 2,
    bucket1_count: 12,
    bucket2_count: 187,
    pipeline_version: 2,
    processing: null,
  });
});

// #152: per-song SK translation gender override, kept mutable so the PATCH
// handler below echoes the value back in the songs list.
const translationGenders = {};

// Lyrics songs list (supports ?playlist_id=N filter)
app.get('/api/v1/lyrics/songs', (req, res) => {
  res.json([
    {
      video_id: 1,
      youtube_id: 'abc',
      title: 'Song One',
      song: 'One',
      artist: 'Artist',
      source: 'lrclib+mtl@rev1/g35t-ok',
      pipeline_version: 2,
      quality_score: 0.82,
      has_lyrics: true,
      is_stale: false,
      manual_priority: false,
      lyrics_reference: true,
      translation_gender: translationGenders[1] ?? null,
    },
    {
      video_id: 2,
      youtube_id: 'def',
      title: 'Song Two',
      song: 'Two',
      artist: 'Artist',
      source: null,
      pipeline_version: 0,
      quality_score: null,
      has_lyrics: false,
      is_stale: false,
      manual_priority: false,
      lyrics_reference: false,
      translation_gender: translationGenders[2] ?? null,
    },
  ]);
});

// #142: ★ reference marker feedback + admin toggle (test-only mocks —
// just acknowledge the write, the dashboard's own optimistic state update
// is what the e2e spec asserts).
app.post('/api/v1/lyrics/songs/:id/reference-feedback', (_req, res) => {
  res.status(204).end();
});
app.post('/api/v1/lyrics/songs/:id/reference', (_req, res) => {
  res.status(204).end();
});
// #152: per-song translation gender toggle. Validates m/f/null, stores it so
// the songs list echoes it, and replies 204 (mirrors the real handler).
app.patch('/api/v1/lyrics/songs/:id/translation-gender', (req, res) => {
  const gender = req.body?.gender ?? null;
  if (gender !== null && gender !== 'm' && gender !== 'f') {
    res.status(400).end();
    return;
  }
  translationGenders[Number(req.params.id)] = gender;
  res.status(204).end();
});

// Lyrics song detail
app.get('/api/v1/lyrics/songs/:id', (req, res) => {
  res.json({
    list_item: {
      video_id: Number(req.params.id),
      youtube_id: 'abc',
      song: 'Song',
      artist: 'Artist',
      source: 'lrclib+mtl@rev1/g35t-ok',
      pipeline_version: 2,
      quality_score: 0.82,
      has_lyrics: true,
      is_stale: false,
      manual_priority: false,
      lyrics_reference: false,
    },
    lyrics_json: { version: 2, source: 'lrclib+mtl@rev1/g35t-ok', lines: [] },
    audit_json: {
      providers_run: ['mtl', 'gemini-3-5-transcribe'],
      quality_metrics: { avg_confidence: 0.82 },
    },
  });
});

// #194 r3c: the song's full LyricsTrack (the shared LyricsView scroll mode in
// the Lyrics details modal fetches this). A small two-line track is enough for
// the list + active-line highlight; a missing route would 404 and trip the
// zero-console check.
const lyricsTrack = {
  version: 22,
  source: 'gemini-3-5-transcribe',
  language_source: 'en',
  language_translation: 'sk',
  lines: [
    { start_ms: 0, end_ms: 2000, en: 'Line one', sk: 'Riadok jeden' },
    { start_ms: 2000, end_ms: 4000, en: 'Line two', sk: 'Riadok dva' },
  ],
};

// #184 round F: a LONG track (100 lines, one every 2 s) so the shared
// LyricsView's auto-follow can be proven — the active line has to travel far
// past the 260 px panel. `lyrics-follow.spec.ts` selects it via `mode: "long"`.
const LONG_LINE_MS = 2000;
const longLyricsTrack = {
  version: 22,
  source: 'gemini-3-5-transcribe',
  language_source: 'en',
  language_translation: 'sk',
  lines: Array.from({ length: 100 }, (_, i) => ({
    start_ms: i * LONG_LINE_MS,
    end_ms: (i + 1) * LONG_LINE_MS,
    en: `Line ${i + 1}`,
    sk: `Riadok ${i + 1}`,
  })),
};

// #198 item 3/9: drive the shared LyricsView's loading / error / empty states.
//   "track" (default) → 200 + the 2-line track
//   "long"            → 200 + the 100-line track (#184 round F auto-follow)
//   "empty"           → 204 (no lyrics; the real handler's no-lyrics reply)
//   "error"           → 500
//   "slow"            → 200 after a delay so the loading state is observable
// Test-only; reset to "track" in each spec's afterEach (global in-memory state).
let lyricsMode = 'track';
app.post('/__mock/lyrics-mode', (req, res) => {
  const mode = req.body?.mode;
  if (!['track', 'long', 'empty', 'error', 'slow'].includes(mode)) {
    res.status(400).json({ error: `unknown mode: ${mode}` });
    return;
  }
  lyricsMode = mode;
  res.json({ mode: lyricsMode });
});

app.get('/api/v1/videos/:id/lyrics', (_req, res) => {
  if (lyricsMode === 'empty') {
    res.status(204).end();
    return;
  }
  if (lyricsMode === 'error') {
    res.status(500).json({ error: 'mock: lyrics fetch failed' });
    return;
  }
  if (lyricsMode === 'slow') {
    setTimeout(() => res.json(lyricsTrack), 2000);
    return;
  }
  if (lyricsMode === 'long') {
    res.json(longLyricsTrack);
    return;
  }
  res.json(lyricsTrack);
});

// Mutable reprocess result so tests can drive the dashboard's banner
// path for #98 (blocked_by_asr_gap surfacing). Defaults to a no-block
// outcome so existing specs keep their expectations. Both the targeted
// reprocess and the all-stale sweep share the same shape now that #101
// landed — the all-stale handler computes the asr_gap count.
const reprocessResult = { queued: 1, blocked_by_asr_gap: 0 };
const reprocessAllStaleResult = { queued: 187, blocked_by_asr_gap: 0 };

app.post('/api/v1/lyrics/reprocess', (_req, res) =>
  res.json({ ...reprocessResult }),
);
app.post('/api/v1/lyrics/reprocess-all-stale', (_req, res) =>
  res.json({ ...reprocessAllStaleResult }),
);
app.post('/api/v1/lyrics/clear-manual-queue', (_req, res) => res.json({ queued: 2 }));

// Admin: set the next reprocess response shape.
// Test-only — used by Playwright specs to drive the asr_gap banner.
// `target` selects which endpoint the override applies to:
//   omitted / "reprocess" → /api/v1/lyrics/reprocess
//   "all-stale"           → /api/v1/lyrics/reprocess-all-stale
app.post('/__mock/reprocess-result', (req, res) => {
  const { queued, blocked_by_asr_gap, target } = req.body || {};
  const slot = target === 'all-stale' ? reprocessAllStaleResult : reprocessResult;
  if (typeof queued === 'number') slot.queued = queued;
  if (typeof blocked_by_asr_gap === 'number') {
    slot.blocked_by_asr_gap = blocked_by_asr_gap;
  }
  res.json({ ...slot });
});

// Admin: broadcast a LyricsUpdate over the WebSocket to every connected
// client. Test-only — the #163 fixed-height karaoke-panel spec uses it to
// drive the current-line block with text and then with no text, without a
// real playback engine. The body IS the `data` payload of the
// `ServerMsg::LyricsUpdate` variant (`{ playlist_id, line_en, line_sk,
// prev_line_en, next_line_en, active_word_index, word_count }`; every field
// but `playlist_id` is optional — omit to send `None`).
app.post("/__mock/lyrics-update", (req, res) => {
  const data = req.body || {};
  if (typeof data.playlist_id !== "number") {
    res.status(400).json({ error: "expected a numeric playlist_id" });
    return;
  }
  const msg = JSON.stringify({ type: "LyricsUpdate", data });
  let sent = 0;
  for (const ws of wsClients) {
    if (sendLive(ws, msg)) sent += 1;
  }
  res.json({ status: "sent", clients: sent });
});

// #170: flip a playlist's live playback state on demand so the dashboard-
// selector spec can prove the selector row order + identity survive a state
// change (a non-first playlist starting to play must NOT reorder to the top).
// Body: { playlist_id: <number>, state?: "Playing" | "WaitingForScene" | "Idle" }.
app.post("/__mock/set-playing", (req, res) => {
  const data = req.body || {};
  if (typeof data.playlist_id !== "number") {
    res.status(400).json({ error: "expected a numeric playlist_id" });
    return;
  }
  const state = typeof data.state === "string" ? data.state : "Playing";
  // #201: carry transport too (default Playing when state is Playing, else
  // Paused, mirroring the tick-item derivation) so a toggle assertion after
  // this helper reads the honest label — the Player now reads transport.
  const transport =
    typeof data.transport === "string"
      ? data.transport
      : state === "Playing"
        ? "Playing"
        : "Paused";
  const msg = JSON.stringify({
    type: "PlaybackStateChanged",
    data: { playlist_id: data.playlist_id, state, mode: "Continuous", transport },
  });
  let sent = 0;
  for (const ws of wsClients) {
    if (sendLive(ws, msg)) sent += 1;
  }
  res.json({ status: "sent", clients: sent });
});

// #194: broadcast a `NowPlaying` for an ARBITRARY playlist so a spec can make a
// dub video "play" on the Dabing playlist (id 500). The shared Player chooses
// the dub mixer adapter when the now-playing `video_id` for the playlist matches
// a row in `GET /api/v1/dabing` `videos[]` — so `player.spec.ts`/`mixer.spec.ts`
// dabing-add a ready dub row, then broadcast its `video_id` here to surface the
// mix faders inside the Dabing Player. Body IS the NowPlaying `data`
// payload: `{playlist_id, video_id, song?, artist?, position_ms?, duration_ms?}`.
app.post("/__mock/now-playing", (req, res) => {
  const data = req.body || {};
  if (typeof data.playlist_id !== "number") {
    res.status(400).json({ error: "expected a numeric playlist_id" });
    return;
  }
  const msg = JSON.stringify({
    type: "NowPlaying",
    data: {
      playlist_id: data.playlist_id,
      video_id: typeof data.video_id === "number" ? data.video_id : 0,
      song: typeof data.song === "string" ? data.song : "",
      artist: typeof data.artist === "string" ? data.artist : "",
      position_ms: typeof data.position_ms === "number" ? data.position_ms : 0,
      duration_ms: typeof data.duration_ms === "number" ? data.duration_ms : 0,
    },
  });
  let sent = 0;
  for (const ws of wsClients) {
    if (sendLive(ws, msg)) sent += 1;
  }
  res.json({ status: "sent", clients: sent });
});

// #194 hotfix: now-playing TICK mode. When enabled, the mock advances
// `position_ms` for each configured item every 500 ms and broadcasts a
// `NowPlaying`, so a spec can prove a live position tick does NOT tear down the
// Player / preview or snatch a fader / seek out from under a drag (exactly what
// the suite never exercised, so the owner's box regression went uncaught). OFF
// by default — existing specs are unaffected — and a spec toggles it per test
// via `POST /__mock/tick`, turning it OFF again in afterEach.
let tickItems = [];
let tickEnabled = false;
// #184: the post-seek fast-forward latency knob. When > 0, a `POST …/seek`
// schedules `pendingSeek` and the tick keeps broadcasting the STALE position for
// `seekHoldMs` before jumping to the requested target (see the seek handler +
// the interval below). Default 0 = the seek applies on the next tick.
let seekHoldMs = 0;
let pendingSeek = null;

function tickBroadcast(obj) {
  const msg = JSON.stringify(obj);
  for (const ws of wsClients) sendLive(ws, msg);
}

function tickNowPlaying(it) {
  tickBroadcast({
    type: "NowPlaying",
    data: {
      playlist_id: it.playlist_id,
      video_id: it.video_id,
      song: it.song,
      artist: it.artist,
      position_ms: it.position_ms,
      duration_ms: it.duration_ms,
    },
  });
}

// Body: { enabled: bool, items?: [{playlist_id, video_id?, song?, artist?,
// duration_ms?, position_ms?, step_ms?, state?}] }. Enabling with items also
// pushes the initial PlaybackStateChanged + first NowPlaying immediately so
// `is_decoding` / `has_content` flip without waiting for the first 500 ms tick.
app.post("/__mock/tick", (req, res) => {
  const b = req.body || {};
  tickEnabled = !!b.enabled;
  // #184: the post-seek stale-position hold (0 = off). Reset any in-flight held
  // seek on every tick toggle so no state leaks between specs.
  seekHoldMs = typeof b.seek_hold_ms === "number" ? b.seek_hold_ms : 0;
  pendingSeek = null;
  if (tickEnabled) {
    if (Array.isArray(b.items)) {
      tickItems = b.items.map((it) => ({
        playlist_id: Number(it.playlist_id),
        video_id: typeof it.video_id === "number" ? it.video_id : 0,
        song: typeof it.song === "string" ? it.song : "",
        artist: typeof it.artist === "string" ? it.artist : "",
        duration_ms:
          typeof it.duration_ms === "number" ? it.duration_ms : 200000,
        position_ms: typeof it.position_ms === "number" ? it.position_ms : 0,
        step_ms: typeof it.step_ms === "number" ? it.step_ms : 500,
        state: typeof it.state === "string" ? it.state : "Playing",
        // #201: the pipeline's own transport, INDEPENDENT of `state`'s
        // on/off-program folding. Defaults to Playing when the scene-aware
        // `state` is Playing, else Paused — so an off-program decoding item is
        // driven with {state:"WaitingForScene", transport:"Playing"}.
        transport:
          typeof it.transport === "string"
            ? it.transport
            : it.state === "Playing"
              ? "Playing"
              : "Paused",
      }));
    }
    for (const it of tickItems) {
      tickBroadcast({
        type: "PlaybackStateChanged",
        data: {
          playlist_id: it.playlist_id,
          state: it.state,
          mode: "Continuous",
          transport: it.transport,
        },
      });
      tickNowPlaying(it);
    }
  } else {
    tickItems = [];
  }
  res.json({ status: "ok", enabled: tickEnabled, items: tickItems.length });
});

// The 500 ms position-advance broadcaster (module-global, started once). It is
// a no-op unless a spec turned tick mode on.
setInterval(() => {
  if (!tickEnabled) return;
  // #184: apply a held seek once its latency window elapses — the tick position
  // jumps to the requested target (the pipeline's fast-forward has caught up).
  if (pendingSeek && Date.now() >= pendingSeek.applyAt) {
    const it = tickItems.find((t) => t.playlist_id === pendingSeek.playlist_id);
    if (it) it.position_ms = Math.min(pendingSeek.target_ms, it.duration_ms);
    pendingSeek = null;
  }
  for (const it of tickItems) {
    it.position_ms = Math.min(it.position_ms + it.step_ms, it.duration_ms);
    tickNowPlaying(it);
  }
}, 500);

// #225: the on-connect replay, as the server sends it
// (`playback/dashboard_replay.rs`). EVERY playlist gets its state, so the
// Player can tell "not known yet" from "nothing plays": a playlist that plays
// gets its last NowPlaying FIRST, then its state; one that plays nothing gets
// an explicit Idle. Playlist 1 plays "Never Gonna Give You Up" on program (the
// mock's long-standing default); the items of a running tick add to and
// override it, so a reload while a tick runs reads its state + transport + song
// with NO later live message (#201 round 2). Knobs, reset with `{}`:
//   delay_ms — when the replay lands after the socket opens (default 100);
//   now_playing_delay_ms — send a playing playlist's NowPlaying this long AFTER
//     its state instead of before it (default 0): a first NowPlaying that
//     arrives late, as a live ▶ before its song's `Started`;
//   no_song — `[{playlist_id, state, transport}]`: playlists that have NO song
//     now (review round 2: a server restart, a removed pipeline). The replay
//     tells each this state and no NowPlaying, and the 2 s playlist-1 song
//     interval skips them (read at every tick).
const WS_REPLAY_DEFAULTS = { delay_ms: 100, now_playing_delay_ms: 0, no_song: [] };
let wsReplay = { ...WS_REPLAY_DEFAULTS };
app.post("/__mock/ws-replay", (req, res) => {
  const b = req.body || {};
  wsReplay = {
    delay_ms:
      typeof b.delay_ms === "number" ? b.delay_ms : WS_REPLAY_DEFAULTS.delay_ms,
    now_playing_delay_ms:
      typeof b.now_playing_delay_ms === "number"
        ? b.now_playing_delay_ms
        : WS_REPLAY_DEFAULTS.now_playing_delay_ms,
    no_song: Array.isArray(b.no_song) ? b.no_song : WS_REPLAY_DEFAULTS.no_song,
  };
  res.json(wsReplay);
});

// Review round 2: close every dashboard socket (as a server restart does); the
// dashboard reconnects ~2 s later and gets a fresh replay.
app.post("/__mock/ws-drop", (_req, res) => {
  let closed = 0;
  for (const ws of wsClients) {
    if (ws.readyState === ws.OPEN) {
      ws.close();
      closed += 1;
    }
  }
  res.json({ status: "closed", clients: closed });
});

function hasNoSong(pid) {
  return wsReplay.no_song.some((n) => n.playlist_id === pid);
}

const PLAYLIST_1_NOW_PLAYING = {
  playlist_id: 1,
  video_id: 1,
  song: "Never Gonna Give You Up",
  artist: "Rick Astley",
  position_ms: 42000,
  duration_ms: 213000,
};

// playlist_id → { state, transport, now_playing } of what plays right now.
function replayPlaying() {
  const playing = new Map([
    [1, { state: "Playing", transport: "Playing", now_playing: PLAYLIST_1_NOW_PLAYING }],
  ]);
  if (tickEnabled) {
    for (const it of tickItems) {
      playing.set(it.playlist_id, {
        state: it.state,
        transport: it.transport,
        now_playing: {
          playlist_id: it.playlist_id,
          video_id: it.video_id,
          song: it.song,
          artist: it.artist,
          position_ms: it.position_ms,
          duration_ms: it.duration_ms,
        },
      });
    }
  }
  for (const n of wsReplay.no_song) {
    playing.set(n.playlist_id, {
      state: n.state,
      transport: n.transport,
      now_playing: null,
    });
  }
  return playing;
}

// Send the replay to one socket. A held-back NowPlaying's timer goes into
// `timers`, so the socket's close clears it.
function sendReplay(ws, timers) {
  const send = (obj) => {
    if (ws.readyState === ws.OPEN) ws.send(JSON.stringify(obj));
  };
  const playing = replayPlaying();
  const ids = [
    ...new Set([
      ...activePlaylists().map((p) => p.id),
      DABING_PLAYLIST_ID,
      ...playing.keys(),
    ]),
  ];
  const late = [];
  for (const pid of ids) {
    const p = playing.get(pid);
    if (p && p.state !== "Idle") {
      if (p.now_playing === null) {
        // no song: the state alone
      } else if (wsReplay.now_playing_delay_ms > 0) late.push(p.now_playing);
      else send({ type: "NowPlaying", data: p.now_playing });
      send({
        type: "PlaybackStateChanged",
        data: { playlist_id: pid, state: p.state, mode: "Continuous", transport: p.transport },
      });
    } else {
      send({
        type: "PlaybackStateChanged",
        data: { playlist_id: pid, state: "Idle", mode: "Continuous", transport: "Idle" },
      });
    }
  }
  if (late.length > 0) {
    timers.push(
      setTimeout(() => {
        for (const np of late) send({ type: "NowPlaying", data: np });
      }, wsReplay.now_playing_delay_ms),
    );
  }
}

// SPA fallback — serve index.html for unmatched routes
app.get("*", (_req, res) => {
  res.sendFile(join(distPath, "index.html"));
});

// --- HTTP + WebSocket server ---

const server = createServer(app);

// Two WebSocket endpoints share one HTTP server. `noServer` + a single manual
// upgrade router dispatches by path — a path-scoped `{ server, path }` wss would
// instead `abortHandshake(400)` every non-matching upgrade (killing the preview
// socket before the second server could handle it). #178.
const wss = new WebSocketServer({ noServer: true });
const previewWss = new WebSocketServer({ noServer: true });
const shareWss = new WebSocketServer({ noServer: true });
shareWss.on("connection", (ws) => {
  let mine = false;
  const tick = setInterval(() => {
    if (mine) ws.send(JSON.stringify(shareBody()));
  }, 1000);
  ws.on("message", (data, isBinary) => {
    if (!mine) {
      if (isBinary) return ws.close(4400, "the first message must be the hello");
      let hello;
      try {
        hello = JSON.parse(String(data));
      } catch {
        return ws.close(4400, "bad hello");
      }
      if (hello.type !== "hello" || !String(hello.video?.codec || "").startsWith("avc1.")) {
        return ws.close(4400, "bad hello");
      }
      if (shareSession) {
        shareStats.refused += 1;
        return ws.close(4409, `už zdieľa: ${shareSession.name}`);
      }
      mine = true;
      shareStats.hellos += 1;
      shareSession = { name: hello.name, has_audio: !!hello.audio, rate: hello.audio?.rate || 0, keys: 0 };
      return;
    }
    if (!isBinary) {
      const msg = JSON.parse(String(data));
      if (msg.type === "beat") shareStats.beats += 1;
      if (msg.type === "sound_break") shareStats.sound_breaks += 1;
      if (msg.type === "audio") {
        shareStats.rates.push(msg.rate);
        shareSession.rate = msg.rate;
      }
      return;
    }
    const kind = data[0];
    if (kind === 6) shareStats.parts += 1;
    if (kind === 4) shareStats.silence_frames += data.readUInt32LE(9);
    if (kind === 5) shareStats.taken_back += data.readUInt32LE(9);
    if ((kind === 1 || kind === 2) && shareStats.first_video === null) shareStats.first_video = kind;
    if (kind === 1) {
      shareStats.key += 1;
      shareSession.keys += 1;
      shareNeedsKey = false;
    } else if (kind === 2) shareStats.delta += 1;
    else if (kind === 3) {
      shareStats.audio += 1;
      shareStats.audio_bytes += data.length - 9;
    }
  });
  ws.on("close", () => {
    clearInterval(tick);
    if (mine) shareSession = null;
  });
});
const PREVIEW_WS_RE = /^\/api\/v1\/playback\/(\d+)\/preview\.ws$/;

server.on("upgrade", (req, socket, head) => {
  let pathname, query;
  try {
    ({ pathname, searchParams: query } = new URL(req.url, "http://localhost"));
  } catch {
    socket.destroy();
    return;
  }
  const web = WEB_VIEW_RE.exec(pathname);
  if (web) {
    const item = presWebHost && presentations.get(Number(web[1]))?.items.find((i) => i.id === Number(web[2]) && i.kind === "web");
    if (!item) return socket.destroy();
    webWss.handleUpgrade(req, socket, head, (ws) => webWss.emit("connection", ws, item.web_page, item.id, query.get("click") === "true"));
  } else if (pathname === "/api/v1/share/ws") {
    shareWss.handleUpgrade(req, socket, head, (ws) => shareWss.emit("connection", ws, req));
  } else if (pathname === "/api/v1/ws") {
    wss.handleUpgrade(req, socket, head, (ws) => wss.emit("connection", ws, req));
  } else if (PREVIEW_WS_RE.test(pathname)) {
    previewWss.handleUpgrade(req, socket, head, (ws) =>
      previewWss.emit("connection", ws, req),
    );
  } else {
    socket.destroy();
  }
});

// #184 round G: a ONE-SHOT fault for the NEXT preview connection only (the page
// flags apply to every connection, so they cannot express "the first socket is
// bad, the reconnected one is healthy"). Body: { delay_ms?: N } — that socket's
// post-init frames are delivered N ms late (a backlog, like `pong_delay_ms`);
// { close_after_frags?: N } — the server closes that socket after N fragments
// (a server restart / relay close); { hold_init: true } — that socket opens but
// never sends anything, not even its init (an encoder that never starts).
// `{}` clears a pending fault.
// #184 round G2: `{ sequence: [fault, fault, …] }` queues one fault per NEXT
// connection, in order (each entry has the single-fault shape above; `{}` = a
// healthy socket) — so a test can drive several failing sockets in a row and
// measure the reconnect BACKOFF between them.
let previewFaultQueue = [];
function parsePreviewFault(b) {
  const fault = {};
  if (typeof b.delay_ms === "number" && b.delay_ms > 0) fault.delay_ms = b.delay_ms;
  if (typeof b.close_after_frags === "number" && b.close_after_frags >= 0) {
    fault.close_after_frags = b.close_after_frags;
  }
  if (b.hold_init === true) fault.hold_init = true;
  return fault;
}
app.post("/__mock/preview-fault", (req, res) => {
  const b = req.body || {};
  if (Array.isArray(b.sequence)) {
    previewFaultQueue = b.sequence.map((f) => parsePreviewFault(f || {}));
  } else {
    const fault = parsePreviewFault(b);
    previewFaultQueue = Object.keys(fault).length ? [fault] : [];
  }
  res.json({ ok: true, faults: previewFaultQueue });
});

// #184 round G: the server closes every open preview socket NOW (a server
// restart / encoder respawn, at a moment the test chooses).
app.post("/__mock/preview-close", (_req, res) => {
  let closed = 0;
  for (const c of previewWss.clients) {
    c.close();
    closed++;
  }
  res.json({ ok: true, closed });
});

// #178: stream the canned fMP4 fixture — init segment first, then each fragment
// with a small gap — so the card's MSE <video> reaches readyState>=3 and its
// currentTime advances. #311: then the fixture repeats at real time, forever.
previewWss.on("connection", (ws, req) => {
  const fault = previewFaultQueue.shift() || {};
  const [init, ...frags] = PREVIEW_FMP4;
  // #184 round F: an optional `?lag_ms=<N>` knob on the upgrade url inflates the
  // beacon so the lag-readout E2E can force the "picture behind the wall" state.
  // Mock-only — the production dashboard never adds the flag to preview.ws.
  // #184 round G: an optional `?pong_delay_ms=<N>` knob emulates a tunnel
  // BACKLOG (the owner's Cloudflare-hairpin defect): every server→client frame
  // AFTER the init segment — media fragments, the lag beacon AND the pong answer
  // to the shim's `{"ping":N}` — is delivered N ms late, exactly like frames
  // queued behind a stalled `cloudflared` stream. The init goes out at once (the
  // backlog builds while the stream runs). Mock-only, forwarded from the PAGE
  // url by the shim like `lag_ms`.
  let lagMs = 0;
  let pongDelayMs = 0;
  try {
    const q = new URL(req.url, "http://localhost").searchParams;
    const lag = q.get("lag_ms");
    if (lag !== null && /^\d+$/.test(lag)) lagMs = Number(lag);
    const delay = q.get("pong_delay_ms");
    if (delay !== null && /^\d+$/.test(delay)) pongDelayMs = Number(delay);
  } catch {
    // malformed upgrade url — no knob
  }
  // The one-shot fault (above) wins over the page flag for this socket only.
  if (fault.delay_ms) pongDelayMs = fault.delay_ms;
  const closeAfterFrags =
    typeof fault.close_after_frags === "number" ? fault.close_after_frags : null;
  // Deliver one frame through the (optionally delayed) "tunnel". A frame whose
  // socket closed while it sat in the backlog is dropped silently.
  const pending = new Set();
  const deliver = (payload) => {
    const send = () => {
      if (ws.readyState !== ws.OPEN) return;
      try {
        ws.send(payload);
      } catch {
        // client vanished mid-send — ignore.
      }
    };
    if (pongDelayMs <= 0) {
      send();
      return;
    }
    const t = setTimeout(() => {
      pending.delete(t);
      send();
    }, pongDelayMs);
    pending.add(t);
  };
  // The one-shot "encoder never starts" fault: the socket stays open and silent.
  if (fault.hold_init) return;
  try {
    ws.send(init);
  } catch {
    return;
  }
  let fragsSent = 0;
  let producedMs = 0;
  // #184 round F: the SAME 1 Hz lag beacon the real server sends — produced
  // media time = the end of the last video fragment sent (#311: its real
  // media time, the stream repeats), plus the mock lag knob. Send one
  // immediately so the readout appears without waiting a full second.
  const sendBeacon = () => {
    if (ws.readyState !== ws.OPEN) return;
    deliver(JSON.stringify({ produced_ms: Math.round(producedMs) + lagMs }));
  };
  sendBeacon();
  // #311: the stream never ends, like the server's. The fixture's first pass
  // goes out every 120 ms (the tests start fast); every repeat after it at
  // real time (each fragment after its own length), so the browser's buffer
  // stays bounded.
  let timer = null;
  const sendNext = () => {
    timer = null;
    if (ws.readyState !== ws.OPEN) return;
    if (closeAfterFrags !== null && fragsSent >= closeAfterFrags) {
      // The one-shot "server closed the socket" fault.
      ws.close();
      return;
    }
    const k = Math.floor(fragsSent / frags.length);
    const i = fragsSent % frags.length;
    deliver(previewFragment(k, i));
    const { endMs, lengthMs } = previewFragmentMs(k, i);
    producedMs = Math.max(producedMs, endMs);
    fragsSent++;
    const nextK = Math.floor(fragsSent / frags.length);
    timer = setTimeout(sendNext, nextK === 0 ? 120 : Math.max(50, lengthMs));
  };
  timer = setTimeout(sendNext, 120);
  const beacon = setInterval(sendBeacon, 1000);
  // #184 round G: answer the shim's application-level `{"ping":N}` with
  // `{"pong":N}` (the same echo `api/preview.rs::pong_frame` does), queued
  // behind the same (optionally delayed) tunnel as the media.
  ws.on("message", (data, isBinary) => {
    if (isBinary) return;
    let msg;
    try {
      msg = JSON.parse(data.toString());
    } catch {
      return; // not JSON — ignore, like the real server
    }
    if (msg && typeof msg.ping === "number" && Number.isFinite(msg.ping)) {
      deliver(JSON.stringify({ pong: msg.ping }));
    }
  });
  const stop = () => {
    if (timer) clearTimeout(timer);
    clearInterval(beacon);
    for (const t of pending) clearTimeout(t);
    pending.clear();
  };
  ws.on("close", stop);
  ws.on("error", stop);
});

wss.on("connection", (ws) => {
  console.log("[mock-api] WebSocket client connected");
  // #225 review round 3: live messages wait for this socket's replay.
  ws.replayed = false;
  ws.liveQueue = [];
  wsClients.add(ws);

  // #194 r3b: seed the shared HealthBar's OBS + tools segments so the strip
  // shows real values in the E2E (the real server pushes these over WS).
  try {
    ws.send(
      JSON.stringify({
        type: "ObsStatus",
        data: { connected: true, active_scene: "sp-alex" },
      }),
    );
    ws.send(
      JSON.stringify({
        type: "ToolsStatus",
        data: {
          ytdlp_available: true,
          ffmpeg_available: true,
          ytdlp_version: "2026.09.01",
          js_runtime_ok: true,
          deno_version: "2.0.0",
        },
      }),
    );
  } catch {
    // client vanished before the seed — ignore.
  }

  // #225: the on-connect replay (`sendReplay` above): every playlist's state,
  // a playing one's NowPlaying first. Playlist 1 plays on program, so its card
  // renders the live preview and the Dashboard toggle reads `⏸ Pauza`.
  const replayTimers = [];
  const replayTimer = setTimeout(() => {
    if (ws.readyState === ws.OPEN) {
      sendReplay(ws, replayTimers);
      // Playlist 2 then gets now-playing info but stays Idle (no further
      // PlaybackStateChanged), so its card renders the idle preview
      // placeholder, not the <img>.
      ws.send(
        JSON.stringify({
          type: "NowPlaying",
          data: {
            playlist_id: 2,
            video_id: 2,
            song: "Idle Song",
            artist: "Idle Artist",
            position_ms: 0,
            duration_ms: 100000,
          },
        }),
      );
      // Then every live message that waited for the replay, in order.
      ws.replayed = true;
      for (const msg of ws.liveQueue) ws.send(msg);
      ws.liveQueue = [];
    }
  }, wsReplay.delay_ms);

  // #167: one-shot LyricsQueueUpdate carrying the "startup grace — wall unknown"
  // worker state (a song-less processing entry). Delayed so it lands after the
  // card's initial HTTP fetch; buckets match /api/v1/lyrics/queue so the
  // bucket-count test is unaffected. Drives the idle-gate badge render.
  const badgeTimer = setTimeout(() => {
    if (ws.readyState === ws.OPEN) {
      sendLive(
        ws,
        JSON.stringify({
          type: "LyricsQueueUpdate",
          data: {
            bucket0_count: 2,
            bucket1_count: 12,
            bucket2_count: 187,
            pipeline_version: 2,
            processing: {
              video_id: 0,
              youtube_id: "",
              song: "",
              artist: "",
              stage: "startup grace — wall unknown",
              provider: null,
              started_at_unix_ms: 0,
            },
          },
        }),
      );
    }
  }, 500);

  // Send a NowPlaying event periodically. #225: a held-back replay
  // (`/__mock/ws-replay`) holds this song too, so a spec's "song not here
  // yet" window is the knob's, not this timer's (the defaults change nothing:
  // the first tick comes at 2 s).
  const songHoldUntil =
    Date.now() + wsReplay.delay_ms + wsReplay.now_playing_delay_ms;
  const interval = setInterval(() => {
    if (Date.now() < songHoldUntil || hasNoSong(1)) return;
    const msg = {
      type: "NowPlaying",
      data: {
        playlist_id: 1,
        video_id: 1,
        song: "Never Gonna Give You Up",
        artist: "Rick Astley",
        position_ms: Math.floor(Math.random() * 213000),
        duration_ms: 213000,
      },
    };
    sendLive(ws, JSON.stringify(msg));
  }, 2000);

  ws.on("message", (data) => {
    try {
      const msg = JSON.parse(data.toString());
      console.log("[mock-api] Received:", msg);
      if (msg.type === "Ping") {
        ws.send(JSON.stringify({ type: "Pong" }));
      }
    } catch {
      // ignore non-JSON messages
    }
  });

  ws.on("close", () => {
    clearInterval(interval);
    clearTimeout(badgeTimer);
    clearTimeout(replayTimer);
    for (const t of replayTimers) clearTimeout(t);
    wsClients.delete(ws);
    console.log("[mock-api] WebSocket client disconnected");
  });
});

const PORT = 8920;
server.listen(PORT, "127.0.0.1", () => {
  console.log(`[mock-api] Mock API server running on http://127.0.0.1:${PORT}`);
  console.log(`[mock-api] Serving dist from: ${distPath}`);
});
