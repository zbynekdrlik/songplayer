// #360: share this computer's screen / tab / window with its sound as the
// program source "Zdieľanie NB" (design: #360 comment 7487172530,
// ROZHODNUTÉ 7562879215).
//
// getDisplayMedia → the picture through WebCodecs' H.264 encoder (Annex B,
// realtime; a key frame only at the start, for a new size or bitrate, and
// when the server dropped or refused a picture: TCP loses nothing, and a
// periodic one, half a megabyte for a screen of text, would stop the picture
// each time), the sound through a MediaStreamTrackProcessor as interleaved
// stereo s16 PCM, the stamps of both put on the page's clock (ClockMap), both over one WebSocket to
// /api/v1/share/ws. The wire is sp_core::screen_share's:
//   text  {type:"hello", name, video:{codec,width,height}, audio:{rate,channels}|null}
//   bin   [kind u8][capture ts µs, i64 LE][payload]  kind 1 key AU, 2 delta AU,
//         3 PCM, 4 silence filled in (u32 frames), 5 silence taken back (u32 frames),
//         6 a piece of the next AU (its last piece comes as kind 1 or 2)
//   text  {type:"audio", rate} a new sound rate, {type:"beat"} every 2 s
// The server answers its status as text JSON every second (on_status).
//
// sp-ui has no js-sys: the page passes two JS functions, on_status(text) and
// on_error(text), each called with a string.

const CODEC = "avc1.42E028"; // constrained baseline, level 4.0 (1080p30)
const BITRATE = 6_000_000;
const MIN_BITRATE = 800_000;
// A picture's pieces, and how much may wait in the socket before the next
// one: what a chunk of sound waits behind (48 kB: 77 ms at 5 Mb/s).
const PIECE_BYTES = 8 * 1024;
const WINDOW_BYTES = 48 * 1024;
// No new picture while one has waited this long.
const HOLD_MS = 150;
// The deepest server buffer that reads as a link behind: half the LAN's
// 400 ms target (a deeper target keeps this floor, #360 review).
const LOW_MS = 200;
// The stretch of pictures the bitrate is judged by, and the clean time
// before it goes up (doubled after a raise that failed).
const JUDGE_MS = 2000;
const RAISE_MS = 30_000;
const RAISE_MAX_MS = 600_000;
// A resized surface must keep its size this long before the encoder is set
// for it (a window's edge being dragged gives a new size every picture).
const SETTLE_MS = 200;
// Sound Chrome keeps for a page that stands still, in 10 ms chunks (its own
// default keeps 100 ms and drops the rest).
const SOUND_CHUNKS_KEPT = 300;
// A picture that stands still is sent again this often, one that was held
// back (or not sent at all) after RETRY_MS.
const STILL_MS = 1000;
const RETRY_MS = 100;
const FPS = 30;
const MAX_W = 1920;
const MAX_H = 1080;
const KIND_KEY = 1;
const KIND_DELTA = 2;
const KIND_AUDIO = 3;
const KIND_SILENCE = 4;
const KIND_TAKE_BACK = 5;
const KIND_PART = 6;
const DEFAULT_RATE = 48000;
// The metronome's period and the heartbeat's, ms.
const TICK_MS = 50;
const BEAT_MS = 2000;
// No sound for this long (and this many ticks) = the capture is quiet: well
// inside the server's 400 ms buffer.
const QUIET_MS = 200;
const QUIET_TICKS = 4;
// Sound that comes after a longer fill is no late sound: its time was played.
const LATE_MAX_MS = 1000;
// Stamps that go back this far are a capture's that started over.
const RESTART_MS = 100;
// The sound the socket may hold, and where it is sent again: a link that
// carries less than the sound would otherwise fall behind without end. Over
// the deepest the server's buffer stands (its largest target 1.5 s + 1 s
// before it skips), so a stall that buffer bridges never breaks the sound
// off, and under the 4 s it holds at most: a Rust test reads this line
// (`the_pages_sound_limit_fits_the_buffer`). A break lasts long enough to be
// filled with silence, so its edges fade.
const SOUND_HELD_MS = 3000;
const SOUND_RESUME_MS = 250;
const SOUND_BREAK_MS = 250;

export function share_supported() {
  return !!(
    window.isSecureContext &&
    navigator.mediaDevices &&
    navigator.mediaDevices.getDisplayMedia &&
    window.VideoEncoder &&
    window.MediaStreamTrackProcessor
  );
}

export function share_secure() {
  return !!window.isSecureContext;
}

// Chrome stamps a capture's VideoFrames and AudioData on clocks of their
// own (branded Chrome: the sound from its own start, the picture on the
// system's), so each kind is put on ONE clock, the page's
// performance.now(): its stamp plus the smallest (arrival − stamp) of the
// last 10 s (the least delayed arrivals; a drift of either clock goes
// through the window). Both kinds then share the capture clock the server
// places pictures by.
export class ClockMap {
  constructor(windowMs = 10_000) {
    this.windowMs = windowMs;
    this.points = []; // [arrival ms, offset µs], offsets increasing
    this.tsUs = -Infinity;
  }

  map(tsUs, nowMs) {
    if (tsUs < this.tsUs - RESTART_MS * 1000) this.points = [];
    this.tsUs = tsUs;
    const offset = nowMs * 1000 - tsUs;
    while (this.points.length && this.points[this.points.length - 1][1] >= offset) this.points.pop();
    this.points.push([nowMs, offset]);
    while (nowMs - this.points[0][0] > this.windowMs) this.points.shift();
    return tsUs + this.points[0][1];
  }
}

// The encoded pictures on their way into the socket, in pieces. One key
// frame of a screen full of text is 450-780 kB at any bitrate: sent whole,
// the sound behind it waits longer than the server's 400 ms buffer. So a
// picture goes out piece by piece while little waits in the socket, and the
// sound, sent at once, goes between the pieces. Pure: runs in node.
export class VideoOutbox {
  constructor() {
    this.units = [];
  }

  push(kind, tsUs, data, nowMs) {
    this.units.push({ kind, tsUs, data: new Uint8Array(data), at: 0, nowMs });
  }

  // The next piece with `buffered` bytes waiting in the socket, or null.
  next(buffered) {
    const u = this.units[0];
    if (!u || buffered >= WINDOW_BYTES) return null;
    const piece = u.data.subarray(u.at, u.at + PIECE_BYTES);
    u.at += piece.length;
    const last = u.at >= u.data.length;
    if (last) this.units.shift();
    const of = { key: u.kind === KIND_KEY, pictureMs: u.nowMs };
    return { kind: last ? u.kind : KIND_PART, tsUs: u.tsUs, data: piece, of };
  }

  // How long the oldest picture has been waiting.
  ageMs(nowMs) {
    return this.units.length ? nowMs - this.units[0].nowMs : 0;
  }

  hasKey() {
    return this.units.some((u) => u.kind === KIND_KEY);
  }
}

// What of the sent messages still waits in the socket, which says only how
// many bytes do: it sends in order, so those are the last ones. Pure.
export class SocketQueue {
  constructor() {
    this.waiting = []; // {end: bytes sent up to its last one, …what it is}
    this.sent = 0;
    this.heldMs = 0; // the sound among them
  }

  // A message of `bytes`: `soundMs` of sound, or (a piece of) the picture
  // that came at `pictureMs`.
  push(bytes, { soundMs = 0, pictureMs = null, key = false }) {
    this.sent += bytes;
    this.heldMs += soundMs;
    this.waiting.push({ end: this.sent, soundMs, pictureMs, key });
  }

  settle(buffered) {
    let gone = 0;
    while (gone < this.waiting.length && this.waiting[gone].end <= this.sent - buffered) {
      this.heldMs -= this.waiting[gone].soundMs;
      gone += 1;
    }
    this.waiting.splice(0, gone);
    if (!this.waiting.length) this.heldMs = 0; // no rounding left over
    return this;
  }

  // How long the oldest picture has been waiting.
  ageMs(nowMs) {
    const first = this.waiting.find((m) => m.pictureMs !== null);
    return first ? nowMs - first.pictureMs : 0;
  }

  hasKey() {
    return this.waiting.some((m) => m.key);
  }
}

// Which pictures are encoded, and at what bitrate. A picture is held back
// BEFORE it is encoded while an earlier one still waits: no later one refers
// to it. The bitrate is judged over JUDGE_MS of ordinary pictures, never by a
// key frame (its size says little about the link): over a fifth of them held
// back = the link carries less. A new bitrate starts with a key frame, so it
// changes rarely, and a raise that failed is tried again ever later. Pure.
export class SendPolicy {
  constructor(nowMs) {
    this.bitrate = BITRATE;
    this.holdUntilMs = 0;
    this.changedMs = nowMs; // the last change, or the last sign of trouble
    this.raiseMs = RAISE_MS;
    this.raised = false;
    this.window = null;
    this.depthMs = 0; // the server's deepest sound buffer since the last sign
  }

  // May a picture be encoded now?
  allow(ageMs, keyWaits, nowMs) {
    const free = ageMs <= HOLD_MS && nowMs >= this.holdUntilMs;
    if (keyWaits) {
      this.window = null;
      return free;
    }
    this.window ??= { fromMs: nowMs, asked: 0, held: 0 };
    this.window.asked += 1;
    if (!free) this.window.held += 1;
    if (nowMs - this.window.fromMs >= JUDGE_MS) {
      const behind = this.window.held > this.window.asked / 5;
      this.window = null;
      if (behind) this.lower(nowMs);
      else if (this.bitrate < BITRATE && nowMs - this.changedMs >= this.raiseMs) {
        this.bitrate = Math.min(BITRATE, Math.round(this.bitrate * 1.4));
        this.changedMs = nowMs;
        this.raised = true;
      }
    }
    return free;
  }

  lower(nowMs) {
    if (this.raised) this.raiseMs = Math.min(RAISE_MAX_MS, this.raiseMs * 2);
    this.raised = false;
    this.changedMs = nowMs;
    this.window = null;
    this.bitrate = Math.max(MIN_BITRATE, Math.round(this.bitrate * 0.7));
  }

  // The server's status (once a second): its sound buffer under half its
  // target and FALLING (by a fifth of the target) means the network is behind
  // even when this socket looks empty (the system's and the tunnel's own
  // queues do not show here). One that only stands low is the mark of an
  // earlier trouble, which the server refills by a fraction of a ms a second:
  // it counts only while ordinary pictures wait here too (`ageMs`). The
  // pictures then wait half a second, the bitrate falls at most every
  // JUDGE_MS.
  //
  // "Low" is under half the target, never above LOW_MS (#360 review): a
  // tunnel share holds 1.5 s, and a stall that deep buffer absorbed is jitter,
  // not a slow link; one that really carries less drains it on past LOW_MS.
  status(s, ageMs, nowMs) {
    if (!s.has_audio) return;
    this.depthMs = Math.max(this.depthMs, s.buffer_ms);
    const behind = this.depthMs - s.buffer_ms >= s.target_ms / 5 || ageMs > HOLD_MS;
    const lowMs = Math.min(s.target_ms / 2, LOW_MS);
    const low = s.state === "playing" && s.buffer_ms < lowMs && behind;
    if (!low && s.state !== "refilling") return;
    this.depthMs = s.buffer_ms;
    this.holdUntilMs = nowMs + 500;
    if (nowMs - this.changedMs >= JUDGE_MS) this.lower(nowMs);
  }
}

// Keeps the sent sound as long as the time it stands for. A capture that
// delivers nothing while the computer is quiet would otherwise leave the
// server without a sound track: the operator shares first and presses play
// later. tick() says how much silence to fill in, data() what to do before
// a chunk of sound:
//   {silence: n}  the capture was quiet longer than was filled: fill n more
//   {takeBack: n} n frames too many were filled: the sound was late, not
//                 quiet (its stamp continues the sound before the fill)
//   {anchor: true} the stamps did not count the quiet time (a fill of over a
//                 second, yet the stamps go on where they stopped), or they
//                 started over: keep the silence, and start the stamps' clock
//                 over
// Pure: the caller passes the time, so it runs in node.
export class SoundTimeline {
  constructor(rate, nowMs) {
    this.reset(rate, nowMs);
  }

  reset(rate, nowMs) {
    this.rate = rate;
    this.heardMs = nowMs; // the last sound's arrival (or the start)
    this.endUs = null; // the last sound's end on its own stamps
    this.filled = 0; // frames filled in since the last sound
    this.ticks = 0;
    this.tickMs = nowMs;
  }

  // A metronome beat: the frames of silence to fill in now. A page that
  // stood still gets its beats all at once, before the sound that waited
  // with them: beats closer than half a period count once.
  tick(nowMs) {
    if (nowMs - this.tickMs < TICK_MS / 2) return 0;
    this.tickMs = nowMs;
    this.ticks += 1;
    const quietMs = nowMs - this.heardMs;
    if (this.ticks < QUIET_TICKS || quietMs < QUIET_MS) return 0;
    const due = Math.floor((quietMs * this.rate) / 1000) - this.filled;
    // A long stand-still (a suspended computer) is no sound to make up for.
    const frames = Math.max(0, Math.min(due, this.rate));
    this.filled += due > frames ? due : frames;
    return frames;
  }

  // A chunk of sound stamped tsUs arrived.
  data(tsUs, frames, nowMs) {
    let action = {};
    const gap =
      this.endUs === null ? this.filled : Math.round(((tsUs - this.endUs) * this.rate) / 1e6);
    const owed = gap - this.filled;
    // Stamps jitter. Inside running sound only a hole of 100 ms is one (never
    // silence put into sound that merely came late); after a fill 10 ms.
    const tolerance = this.filled > 0 ? this.rate / 100 : this.rate / 10;
    if (owed > tolerance) {
      action = { silence: Math.min(owed, this.rate) };
    } else if (this.filled > 0 && owed < 0) {
      action =
        -owed * 1000 <= LATE_MAX_MS * this.rate && gap * 1000 >= -RESTART_MS * this.rate
          ? { takeBack: Math.min(-owed, this.filled) }
          : { anchor: true };
    }
    this.heardMs = nowMs;
    this.endUs = tsUs + (frames * 1e6) / this.rate;
    this.filled = 0;
    this.ticks = 0;
    return action;
  }
}

// A metronome in a worker: the sharing tab is in the background in normal
// use, where Chrome slows a page's own timers down to one a second or a
// minute; a worker's are not slowed, and its messages are handled at once.
function metronome(onTick) {
  const url = URL.createObjectURL(
    new Blob([`setInterval(() => postMessage(0), ${TICK_MS});`], { type: "text/javascript" }),
  );
  const worker = new Worker(url);
  URL.revokeObjectURL(url);
  worker.onmessage = onTick;
  return worker;
}

const utf8 = new TextEncoder();

function count(n) {
  const out = new ArrayBuffer(4);
  new DataView(out).setUint32(0, n, true);
  return out;
}

function frame(kind, tsUs, payload) {
  const out = new Uint8Array(9 + payload.byteLength);
  const view = new DataView(out.buffer);
  view.setUint8(0, kind);
  view.setBigInt64(1, BigInt(Math.round(tsUs)), true);
  out.set(new Uint8Array(payload), 9);
  return out;
}

// The encoded size: the picture scaled down into 1920×1080, even sides.
function encodedSize(w, h) {
  const scale = Math.min(1, MAX_W / w, MAX_H / h);
  const even = (x) => Math.max(2, Math.floor((x * scale) / 2) * 2);
  return [even(w), even(h)];
}

function sharerName() {
  const ua = navigator.userAgent;
  const os = /Mac OS X/.test(ua) ? "macOS" : /Windows/.test(ua) ? "Windows" : "PC";
  return `Chrome ${os}`;
}

// AudioData → interleaved stereo s16 (mono doubled, more channels: the first two).
function pcm(data) {
  const n = data.numberOfFrames;
  const chans = data.numberOfChannels;
  const planes = [];
  for (let c = 0; c < Math.min(chans, 2); c++) {
    const plane = new Float32Array(n);
    data.copyTo(plane, { planeIndex: c, format: "f32-planar" });
    planes.push(plane);
  }
  if (planes.length === 1) planes.push(planes[0]);
  const out = new Int16Array(n * 2);
  for (let i = 0; i < n; i++) {
    for (let c = 0; c < 2; c++) {
      const s = Math.max(-1, Math.min(1, planes[c][i]));
      out[i * 2 + c] = s < 0 ? Math.round(s * 32768) : Math.round(s * 32767);
    }
  }
  return out.buffer;
}

export class ShareCapture {
  constructor(on_status, on_error) {
    this.on_status = on_status;
    this.on_error = on_error;
    this.stopped = false;
    this.videoClock = new ClockMap();
    this.audioClock = new ClockMap();
    this.frameStamps = new Map();
    this.sound = null; // the SoundTimeline once the hello announced a sound
    this.soundEndUs = 0; // where the sent sound ends, on the page's clock
    this.rate = 0; // the rate of the last sound heard
    this.last = null; // the newest captured picture, kept to send again
    this.owed = false; // it was held back: not sent yet
    this.source = [0, 0]; // the shared surface's size the encoder is set for
    this.outbox = new VideoOutbox();
    this.queue = new SocketQueue();
    this.needKey = true; // the next picture must stand on its own
    this.keyAskedUs = null; // the key frame the encoder still owes
    this.keys = 0; // key frames given to the socket's queue
    this.breakMs = null; // since when the sound is not sent: the link is behind
  }

  start() {
    this.run().catch((e) => this.fail(String((e && e.message) || e)));
  }

  fail(text) {
    if (this.stopped) return;
    this.on_error(text);
    this.stop();
  }

  async run() {
    const stream = await navigator.mediaDevices.getDisplayMedia({
      video: { frameRate: FPS, width: { max: MAX_W }, height: { max: MAX_H } },
      // #360 owner trial #1: a shared TAB's sound no longer plays on the
      // notebook (the captured stream keeps its full level). A window /
      // whole screen shares Windows' system mix, which keeps playing
      // locally: the page says so (`SOUND_NOTE_SK`).
      audio: {
        echoCancellation: false,
        noiseSuppression: false,
        autoGainControl: false,
        suppressLocalAudioPlayback: true,
      },
      systemAudio: "include",
      selfBrowserSurface: "exclude",
      surfaceSwitching: "include",
    });
    if (this.stopped) {
      stream.getTracks().forEach((t) => t.stop());
      return;
    }
    this.stream = stream;
    const video = stream.getVideoTracks()[0];
    const audio = stream.getAudioTracks()[0] || null;
    // Chrome's own "Stop sharing" ends the track: the share ends.
    video.addEventListener("ended", () => this.stop());
    const proto = location.protocol === "https:" ? "wss" : "ws";
    const ws = new WebSocket(`${proto}://${location.host}/api/v1/share/ws`);
    ws.binaryType = "arraybuffer";
    this.ws = ws;
    ws.onmessage = (m) => {
      if (typeof m.data !== "string" || this.stopped) return;
      if (this.policy) this.serverStatus(JSON.parse(m.data));
      this.on_status(m.data);
    };
    ws.onclose = (e) => {
      if (!this.stopped) this.fail(e.reason || `spojenie ukončené (${e.code})`);
    };
    await new Promise((ok, bad) => {
      ws.onopen = ok;
      ws.onerror = () => bad(new Error("spojenie so SongPlayerom zlyhalo"));
    });
    if (audio) {
      const reader = new MediaStreamTrackProcessor({
        track: audio,
        maxBufferSize: SOUND_CHUNKS_KEPT,
      }).readable.getReader();
      this.pumpAudio(reader).catch((e) =>
        this.fail(`zachytávanie zvuku zlyhalo: ${(e && e.message) || e}`),
      );
    }
    const firstVideo = new MediaStreamTrackProcessor({ track: video }).readable.getReader();
    const first = await firstVideo.read();
    if (first.done) throw new Error("obraz sa nezačal");
    const [w, h] = encodedSize(first.value.displayWidth, first.value.displayHeight);
    const encoder = new VideoEncoder({
      output: (chunk) => this.sendVideo(chunk),
      error: (e) => this.fail(`kódovanie obrazu zlyhalo: ${e.message}`),
    });
    this.encoder = encoder;
    this.policy = new SendPolicy(performance.now());
    const support = await VideoEncoder.isConfigSupported(this.config(w, h));
    if (!support.supported) throw new Error("tento prehliadač nevie kódovať H.264");
    if (this.stopped) {
      first.value.close();
      return;
    }
    // A sound track is always announced, quiet or not: at the rate heard,
    // else the track's own, else Chrome's usual one (a first sound at
    // another rate corrects it).
    const rate = audio ? this.rate || audio.getSettings().sampleRate || DEFAULT_RATE : 0;
    this.send(
      JSON.stringify({
        type: "hello",
        name: sharerName(),
        video: { codec: CODEC, width: w, height: h },
        audio: rate ? { rate, channels: 2 } : null,
      }),
    );
    if (audio) {
      this.sound = new SoundTimeline(rate, performance.now());
      this.soundEndUs = performance.now() * 1000;
    }
    this.beatMs = performance.now();
    this.metronome = metronome(() => this.tick(performance.now()));
    this.metronome.onerror = () => this.fail("časovač zdieľania zlyhal");
    this.capture(first.value);
    for (;;) {
      const next = await firstVideo.read();
      if (next.done || this.stopped) {
        if (next.value) next.value.close();
        break;
      }
      this.capture(next.value);
    }
  }

  serverStatus(s) {
    const nowMs = performance.now();
    // A key frame's own wait says little about the link.
    const pictures = this.pictures();
    this.policy.status(s, pictures.hasKey() ? 0 : pictures.ageMs(nowMs), nowMs);
    // The server waits for a key frame. One still on its way answers that;
    // only when it was done with every one sent is another needed.
    if (s.needs_key && this.keyAskedUs === null && s.keys_done >= this.keys) this.needKey = true;
  }

  // The pictures still waiting to leave: in the outbox, or, with no sound to
  // let through between them, in the socket itself.
  pictures() {
    return this.sound ? this.outbox : this.queue.settle(this.ws.bufferedAmount);
  }

  // Every message goes out here (`of`: SocketQueue.push).
  // Its size as `bufferedAmount` counts it: a text in UTF-8 bytes. The queue
  // is settled at each one, so it holds only what still waits.
  send(message, of = {}) {
    this.ws.send(message);
    const bytes = typeof message === "string" ? utf8.encode(message).length : message.length;
    this.queue.push(bytes, of);
    this.queue.settle(this.ws.bufferedAmount);
  }

  config(width, height) {
    return {
      codec: CODEC,
      width,
      height,
      bitrate: this.policy.bitrate,
      bitrateMode: "constant",
      framerate: FPS,
      latencyMode: "realtime",
      avc: { format: "annexb" },
    };
  }

  // A picture came from the capture: the newest one is kept.
  capture(videoFrame) {
    if (this.stopped) {
      videoFrame.close();
      return;
    }
    if (this.last) this.last.close();
    this.last = videoFrame;
    this.lastMs = performance.now();
    this.owed = !this.encode(videoFrame, this.lastMs);
  }

  // Send the kept picture again: the last change before the surface stood
  // still may have been held back, and a still surface gives no next one.
  again(nowMs) {
    if (!this.last || nowMs - this.sentMs < (this.owed ? RETRY_MS : STILL_MS)) return;
    if (nowMs - this.lastMs < RETRY_MS) return; // the capture runs
    // Its time goes on, staying before the next capture's own stamp.
    const passedUs = Math.max(1, Math.round((nowMs - this.lastMs) * 1000) - 20_000);
    const copy = new VideoFrame(this.last, { timestamp: this.last.timestamp + passedUs });
    if (this.encode(copy, nowMs)) this.owed = false;
    copy.close();
  }

  // Encode one picture, unless the encoder or the link is behind (false).
  encode(videoFrame, nowMs) {
    if (this.encoder.encodeQueueSize > 2) return false;
    const pictures = this.pictures();
    const allowed = this.policy.allow(pictures.ageMs(nowMs), pictures.hasKey(), nowMs);
    const size = [videoFrame.displayWidth, videoFrame.displayHeight];
    if (!this.settled(size, nowMs) || !allowed) return false;
    // Another tab, a resized window, or another bitrate: set the encoder for
    // it (a picture squeezed into the old size would be distorted).
    if (size[0] !== this.source[0] || size[1] !== this.source[1] || this.set !== this.policy.bitrate) {
      this.encoder.configure(this.config(...encodedSize(...size)));
      this.source = size;
      this.set = this.policy.bitrate;
      this.needKey = true;
    }
    const key = this.needKey;
    this.needKey = false;
    if (key) this.keyAskedUs = videoFrame.timestamp;
    this.sentMs = nowMs;
    // The encoded chunk keeps the frame's stamp: map it at capture.
    this.frameStamps.set(videoFrame.timestamp, this.videoClock.map(videoFrame.timestamp, performance.now()));
    if (this.frameStamps.size > 64) this.frameStamps.delete(this.frameStamps.keys().next().value);
    this.encoder.encode(videoFrame, { keyFrame: key });
    return true;
  }

  // Whether the surface's size is the encoder's, or a new one that stays.
  settled(size, nowMs) {
    const same = (a) => a[0] === size[0] && a[1] === size[1];
    if (this.source[0] === 0 || same(this.source)) {
      this.next = null;
      return true;
    }
    if (!this.next || !same(this.next.size)) this.next = { size, sinceMs: nowMs };
    return nowMs - this.next.sinceMs >= SETTLE_MS;
  }

  sendVideo(chunk) {
    if (this.stopped) return;
    const key = chunk.type === "key";
    if (key) this.keys += 1;
    // A realtime encoder may drop a picture, the key frame too: a later one
    // out of it asks again. So does one whose stamp went back over
    // RESTART_MS: the capture started over (another surface), and the stamp
    // asked for may never come again.
    const restarted = chunk.timestamp < this.keyAskedUs - RESTART_MS * 1000;
    if (this.keyAskedUs !== null && (chunk.timestamp >= this.keyAskedUs || restarted)) {
      if (!key) this.needKey = true;
      this.keyAskedUs = null;
    }
    const data = new ArrayBuffer(chunk.byteLength);
    chunk.copyTo(data);
    const ts = this.frameStamps.get(chunk.timestamp) ?? this.videoClock.map(chunk.timestamp, performance.now());
    this.frameStamps.delete(chunk.timestamp);
    this.outbox.push(key ? KIND_KEY : KIND_DELTA, ts, data, performance.now());
    this.flush();
  }

  // Pieces of pictures into the socket while little waits in it: after every
  // chunk of sound, every beat and every encoded picture. With no sound at
  // once: between two beats a window of 48 kB would be all that leaves.
  flush() {
    const ws = this.ws;
    if (ws.readyState !== WebSocket.OPEN) return;
    for (;;) {
      const piece = this.outbox.next(this.sound ? ws.bufferedAmount : 0);
      if (!piece) return;
      this.send(frame(piece.kind, piece.tsUs, piece.data), piece.of);
    }
  }

  // One metronome beat: the silence of a quiet capture, and the heartbeat
  // that tells the server this computer is still there (a still window with
  // no sound sends nothing else).
  tick(nowMs) {
    const ws = this.ws;
    if (this.stopped || ws.readyState !== WebSocket.OPEN) return;
    if (this.sound) this.fillQuiet(this.sound.tick(nowMs), nowMs);
    this.again(nowMs);
    this.flush();
    if (nowMs - this.beatMs >= BEAT_MS) {
      this.beatMs = nowMs;
      this.send(JSON.stringify({ type: "beat" }));
    }
  }

  // A beat's silence continues the sound before it. After a stand-still it is
  // shorter than the time that passed: then it ends now, for the server
  // places the pictures by these stamps.
  fillQuiet(frames, nowMs) {
    if (!frames) return;
    const endUs = this.soundEndUs + (frames * 1e6) / this.sound.rate;
    this.sendSilence(frames, nowMs * 1000 - endUs > QUIET_MS * 1000 ? nowMs * 1000 : endUs);
  }

  sendSilence(frames, endUs) {
    this.send(frame(KIND_SILENCE, endUs - (frames * 1e6) / this.sound.rate, count(frames)));
    this.soundEndUs = endUs;
  }

  // Whether the link is too far behind for more sound. What is not sent is a
  // quiet capture to the SoundTimeline: the beats fill it with silence. The
  // server is told of each break: it counts them.
  soundBreak(nowMs) {
    const { heldMs } = this.queue.settle(this.ws.bufferedAmount);
    if (this.breakMs === null) {
      if (heldMs > SOUND_HELD_MS) {
        this.breakMs = nowMs;
        this.send(JSON.stringify({ type: "sound_break" }));
      }
    } else if (heldMs < SOUND_RESUME_MS && nowMs - this.breakMs >= SOUND_BREAK_MS) {
      this.breakMs = null;
    }
    return this.breakMs !== null;
  }

  sendAudio(data) {
    this.rate = data.sampleRate;
    const ws = this.ws;
    // Before the hello nothing is sent: the rate is all that is read.
    const nowMs = performance.now();
    if (this.sound && ws.readyState === WebSocket.OPEN && !this.soundBreak(nowMs)) {
      if (data.sampleRate !== this.sound.rate) {
        this.send(JSON.stringify({ type: "audio", rate: data.sampleRate }));
        this.sound.reset(data.sampleRate, nowMs);
        this.audioClock = new ClockMap();
      }
      const action = this.sound.data(data.timestamp, data.numberOfFrames, nowMs);
      if (action.anchor) this.audioClock = new ClockMap();
      if (action.takeBack) this.send(frame(KIND_TAKE_BACK, 0, count(action.takeBack)));
      const ts = this.audioClock.map(data.timestamp, nowMs);
      if (action.silence) this.sendSilence(action.silence, ts);
      const soundMs = (data.numberOfFrames * 1000) / data.sampleRate;
      this.send(frame(KIND_AUDIO, ts, pcm(data)), { soundMs });
      this.soundEndUs = ts + (data.numberOfFrames * 1e6) / data.sampleRate;
      this.flush();
    }
    data.close();
  }

  async pumpAudio(reader) {
    for (;;) {
      const next = await reader.read();
      if (next.done || this.stopped) {
        if (next.value) next.value.close();
        break;
      }
      this.sendAudio(next.value);
    }
  }

  stop() {
    if (this.stopped) return;
    this.stopped = true;
    if (this.metronome) this.metronome.terminate();
    if (this.last) this.last.close();
    this.last = null;
    if (this.stream) this.stream.getTracks().forEach((t) => t.stop());
    if (this.encoder && this.encoder.state !== "closed") {
      try {
        this.encoder.close();
      } catch (_) {
        // already closed
      }
    }
    if (this.ws && this.ws.readyState <= WebSocket.OPEN) this.ws.close(1000, "stop");
    this.on_status("");
  }
}
