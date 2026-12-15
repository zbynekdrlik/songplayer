import { test, expect } from "@playwright/test";
// @ts-ignore: the page's own module, no types.
import { ClockMap, SendPolicy, ShareCapture, SocketQueue, SoundTimeline, VideoOutbox } from "../sp-ui/screen_share.js";

// #360: what the page sends for a sound track that is quiet, late or broken
// off (`screen_share.js` SoundTimeline), node-side with a made-up clock.
// 48 kHz, 10 ms chunks: 480 frames.

const CHUNK = 480;

/** Beats every 50 ms over (from, to]; the silence they fill in. */
function beats(t: any, from: number, to: number): number {
  let sum = 0;
  for (let at = from + 50; at <= to; at += 50) sum += t.tick(at);
  return sum;
}

test("running sound gets no silence, nor does sound whose stamps jitter", () => {
  const t = new SoundTimeline(48000, 0);
  for (let k = 1; k <= 300; k++) {
    const jitterUs = k % 2 ? 15_000 : -15_000;
    expect(t.data(k * 10_000 + jitterUs, CHUNK, k * 10)).toEqual({});
    if (k % 5 === 0) expect(t.tick(k * 10)).toBe(0);
  }
});

test("a track quiet from the start is filled in real time, its first sound follows", () => {
  const t = new SoundTimeline(48000, 1000);
  expect(beats(t, 1000, 1150)).toBe(0);
  expect(t.tick(1200)).toBe(200 * 48);
  expect(beats(t, 1200, 6000)).toBe(4800 * 48);
  expect(t.data(777, CHUNK, 6005)).toEqual({});
});

test("a quiet pause is filled to the length its stamps name", () => {
  const t = new SoundTimeline(48000, 0);
  t.data(0, CHUNK, 10); // ends at 10 ms on its stamps
  expect(beats(t, 10, 3010)).toBe(3000 * 48);
  // The stamps say 3.05 s passed: 50 ms more.
  expect(t.data(3_060_000, CHUNK, 3062)).toEqual({ silence: 50 * 48 });
  // A hole the beats never saw (a pause under 200 ms).
  expect(t.data(3_220_000, CHUNK, 3222)).toEqual({ silence: 150 * 48 });
});

test("late sound takes the fill back and nothing stays inside it", () => {
  const t = new SoundTimeline(48000, 0);
  t.data(0, CHUNK, 10);
  const filled = beats(t, 10, 310);
  expect(filled).toBe(300 * 48);
  expect(t.data(10_000, CHUNK, 320)).toEqual({ takeBack: filled });
  expect(t.data(20_000, CHUNK, 320)).toEqual({});
});

test("a page that stood still fills nothing before the sound that waited", () => {
  const t = new SoundTimeline(48000, 0);
  t.data(0, CHUNK, 10);
  // 400 ms later all eight beats are handled at once, then the sound Chrome
  // kept for the page (`maxBufferSize`, checked in screen-share.spec.ts).
  for (let k = 0; k < 8; k++) expect(t.tick(410 + k * 0.1)).toBe(0);
  expect(t.data(10_000, CHUNK, 411)).toEqual({});
});

test("stamps that do not count a long quiet keep the fill and start over", () => {
  const t = new SoundTimeline(48000, 0);
  t.data(0, CHUNK, 10);
  beats(t, 10, 5010);
  expect(t.data(10_000, CHUNK, 5012)).toEqual({ anchor: true });
  expect(t.data(20_000, CHUNK, 5022)).toEqual({});
});

test("a suspended computer is made up for by one second at most", () => {
  const t = new SoundTimeline(48000, 0);
  t.data(0, CHUNK, 10);
  beats(t, 10, 210);
  expect(t.tick(3_600_000)).toBe(48000);
  expect(t.tick(3_600_050)).toBe(50 * 48);
});

test("two clocks of their own land on the page's one", () => {
  const video = new ClockMap();
  const audio = new ClockMap();
  // Both captured 5 ms before they arrive; the least delayed arrival rules.
  video.map(1_580_000_000_000, 1005);
  audio.map(300_000, 1005);
  expect(video.map(1_580_000_100_000, 1140)).toBe(1_105_000);
  expect(audio.map(400_000, 1105)).toBe(1_105_000);
  // 10 s later the old offset is forgotten (a drift of the clocks).
  expect(audio.map(11_400_000, 12_200)).toBe(12_200_000);
});

/**
 * 180 s of 30 fps pictures and 10 ms sound through one socket on a link of
 * `mbps`, the socket sending in order. `keyKb` = the size of a key frame:
 * 700 kB is a 1080p screen full of text at any bitrate (measured in Chrome).
 */
function overLink(mbps: number, keyKb: number) {
  const policy = new SendPolicy(0);
  const outbox = new VideoOutbox();
  const perMs = (mbps * 1e6) / 8000;
  let buffered = 0;
  let set = 0;
  let count = 0;
  let pictures = 0;
  let worst = 0; // the longest a chunk of sound waits behind the pictures, ms
  const flush = () => {
    for (let p; (p = outbox.next(buffered)); ) buffered += p.data.length + 9;
  };
  for (let ms = 0; ms < 180_000; ms++) {
    buffered = Math.max(0, buffered - perMs);
    if (ms % 33 === 0 && policy.allow(outbox.ageMs(ms), outbox.hasKey(), ms)) {
      if (policy.bitrate !== set) {
        set = policy.bitrate;
        count = 0;
      }
      const key = count++ === 0;
      const bytes = key ? keyKb * 1000 : policy.bitrate / 8 / 30;
      outbox.push(key ? 1 : 2, ms * 1000, new ArrayBuffer(Math.round(bytes)), ms);
      pictures += 1;
      flush();
    }
    if (ms % 10 === 0) {
      buffered += 1929;
      worst = Math.max(worst, buffered / perMs);
      flush();
    }
  }
  return { worst, bitrate: policy.bitrate, fps: pictures / 180 };
}

test("a fast link keeps the full bitrate, whatever its key frames weigh", () => {
  for (const [mbps, keyKb] of [
    [20, 100],
    [20, 700],
    [10, 100],
    [10, 700],
  ]) {
    const r = overLink(mbps, keyKb);
    expect(r.bitrate, `${mbps} Mb/s`).toBe(6_000_000);
    expect(r.fps, `${mbps} Mb/s`).toBeGreaterThan(27);
    expect(r.worst, `${mbps} Mb/s`).toBeLessThan(60);
  }
});

test("on a slow link the pictures give way, the sound never waits the buffer out", () => {
  for (const mbps of [7, 5, 4, 3]) {
    for (const keyKb of [100, 700]) {
      const r = overLink(mbps, keyKb);
      expect(r.worst, `${mbps} Mb/s, ${keyKb} kB`).toBeLessThan(200);
      expect(r.fps, `${mbps} Mb/s, ${keyKb} kB`).toBeGreaterThan(15);
    }
  }
});

test("a picture goes out in pieces that make it up again, in order", () => {
  const box = new VideoOutbox();
  const data = Uint8Array.from({ length: 20_000 }, (_, k) => k % 251);
  box.push(1, 5, data.buffer, 100);
  box.push(2, 6, new ArrayBuffer(3), 120);
  expect([box.ageMs(150), box.hasKey()]).toEqual([50, true]);
  expect(box.next(48 * 1024)).toBeNull();
  const got = [box.next(0), box.next(0), box.next(48 * 1024 - 1)];
  expect(got.map((p) => [p.kind, p.tsUs, p.data.length])).toEqual([
    [6, 5, 8192],
    [6, 5, 8192],
    [1, 5, 3616],
  ]);
  expect(got.flatMap((p) => [...p.data])).toEqual([...data]);
  expect([box.ageMs(150), box.hasKey()]).toEqual([30, false]);
  expect(box.next(0).kind).toBe(2);
  expect([box.next(0), box.ageMs(999)]).toEqual([null, 0]);
});

test("a fifth of the pictures held back is borne, more lowers the bitrate", () => {
  for (const [every, bitrate] of [
    [5, 6_000_000],
    [4, 4_200_000],
  ]) {
    const p = new SendPolicy(0);
    for (let k = 0; k <= 100; k++) p.allow(k % every === 1 ? 151 : 0, false, k * 20);
    expect(p.bitrate, `one in ${every}`).toBe(bitrate);
  }
});

/** Pictures every 33 ms over [from, to), all of them behind or none. */
function ask(p: any, from: number, to: number, ageMs: number, key = false) {
  for (let ms = from; ms < to; ms += 33) p.allow(ageMs, key, ms);
}

test("the bitrate follows 2 s of ordinary pictures, never a key frame", () => {
  const p = new SendPolicy(0);
  expect(p.allow(150, false, 0)).toBe(true);
  expect(p.allow(151, false, 1)).toBe(false);
  ask(p, 2, 60_000, 900, true);
  expect(p.bitrate).toBe(6_000_000);
  ask(p, 60_000, 61_950, 900);
  expect(p.bitrate).toBe(6_000_000);
  ask(p, 61_950, 62_050, 900);
  expect(p.bitrate).toBe(4_200_000);
  ask(p, 62_050, 91_000, 0);
  expect(p.bitrate).toBe(4_200_000);
  ask(p, 91_000, 95_000, 0);
  expect(p.bitrate).toBe(5_880_000);
  // That raise failed: the next one waits a minute.
  ask(p, 95_000, 97_100, 900);
  const low = p.bitrate;
  ask(p, 97_100, 150_000, 0);
  expect(p.bitrate).toBe(low);
  ask(p, 150_000, 162_000, 0);
  expect(p.bitrate).toBeGreaterThan(low);
  for (let k = 0; k < 20; k++) p.lower(200_000);
  expect(p.bitrate).toBe(800_000);
});

test("a server buffer falling under half its target holds the pictures back", () => {
  const st = (o: object) => ({ has_audio: true, state: "playing", buffer_ms: 199, target_ms: 400, ...o });
  const p = new SendPolicy(0);
  for (const fine of [{ has_audio: false }, { state: "buffering" }, { buffer_ms: 400 }, { buffer_ms: 200 }]) {
    p.status(st(fine), 0, 5000);
    expect(p.allow(0, false, 5001)).toBe(true);
  }
  p.status(st({}), 0, 6000);
  expect(p.bitrate).toBe(4_200_000);
  expect(p.allow(0, false, 6499)).toBe(false);
  expect(p.allow(0, false, 6500)).toBe(true);
  p.status(st({ state: "refilling", buffer_ms: 400 }), 0, 7000);
  expect(p.bitrate, "at most every 2 s").toBe(4_200_000);
  expect(p.allow(0, false, 7100)).toBe(false);
});

test("a server buffer that stands low is no sign of a slow link (review, finding 2)", () => {
  // An earlier trouble left 120 of 400 ms; the server refills 0.3 ms a second,
  // and each reading falls somewhere else between a chunk and a block.
  const p = new SendPolicy(0);
  const st = (buffer_ms: number) => ({ has_audio: true, state: "playing", buffer_ms, target_ms: 400 });
  p.status(st(400), 0, 0);
  p.status(st(120), 0, 2000);
  expect(p.bitrate, "the fall itself counts").toBe(4_200_000);
  let sent = 0;
  for (let ms = 3000; ms < 243_000; ms += 1) {
    const saw = ((ms * 7) % 43) - 21;
    if (ms % 1000 === 0) p.status(st(120 + (ms - 3000) * 0.0003 + saw), 0, ms);
    if (ms % 33 === 0 && p.allow(0, false, ms)) sent += 1;
  }
  expect(sent / 240).toBeGreaterThan(29.5);
  expect(p.bitrate).toBe(6_000_000);
  // Falling on, or low with ordinary pictures waiting here too: behind.
  p.status(st(100), 0, 244_000);
  expect(p.bitrate).toBe(4_200_000);
  p.status(st(95), 150, 247_000);
  expect(p.bitrate).toBe(4_200_000);
  p.status(st(95), 151, 248_000);
  expect(p.bitrate).toBe(2_940_000);
});

/**
 * The page's own sender with a socket that only records, on a made-up clock:
 * `run(ms)` passes time (a beat every 50 ms, a chunk of sound every 10 ms
 * while `sound`), `stall(ms)` lets the page stand still.
 */
function sender() {
  const w = globalThis as any;
  let now = 1000;
  const realNow = performance.now;
  performance.now = () => now;
  const socket = w.WebSocket;
  w.WebSocket = { OPEN: 1 };
  const errors: string[] = [];
  const c = new ShareCapture(() => {}, (e: string) => errors.push(e));
  const texts: string[] = [];
  const sent: { at: number; kind: number; tsMs: number; bytes: number; frames: number }[] = [];
  const self = {
    c,
    sent,
    texts,
    errors,
    pictures: false,
    keyBytes: 300_000,
    motion: 1, // the pictures' share of the bitrate
    sound: false,
    each: (_now: number) => {},
    stampUs: 90e6, // the capture's own clock
    linkBytesPerMs: Infinity,
    get now() {
      return now;
    },
    /** How far the sent sound ends behind the page's clock, ms. */
    behind: () => now - c.soundEndUs / 1000,
    run(ms: number) {
      for (const end = now + ms; now < end; ) {
        now += 10;
        self.stampUs += 10_000;
        c.ws.bufferedAmount = Math.max(0, c.ws.bufferedAmount - self.linkBytesPerMs * 10);
        if (self.sound) {
          const data = { sampleRate: 48000, numberOfFrames: CHUNK, numberOfChannels: 1 };
          c.sendAudio({ ...data, timestamp: self.stampUs, copyTo() {}, close() {} });
        }
        if (self.pictures && now % 30 === 0)
          c.capture({ displayWidth: 1920, displayHeight: 1080, timestamp: now * 1000, close() {} });
        if (now % 50 === 0) c.tick(now);
        self.each(now);
      }
    },
    stall(ms: number) {
      now += ms;
      self.stampUs += ms * 1000;
    },
    done() {
      performance.now = realNow;
      w.WebSocket = socket;
    },
  };
  c.ws = {
    readyState: 1,
    bufferedAmount: 0,
    send(m: any) {
      this.bufferedAmount += m.length;
      if (typeof m === "string") {
        texts.push(JSON.parse(m).type);
        return;
      }
      const v = new DataView(m.buffer);
      // A fill's or a take-back's count, a chunk's length, no sound otherwise.
      if (![3, 4, 5].includes(m[0])) {
        sent.push({ at: now, kind: m[0], tsMs: 0, bytes: m.length, frames: 0 });
        return;
      }
      const frames = m[0] === 3 ? (m.length - 9) / 4 : v.getUint32(9, true);
      sent.push({ at: now, kind: m[0], tsMs: Number(v.getBigInt64(1, true)) / 1000, bytes: m.length, frames });
    },
  };
  c.sound = new SoundTimeline(48000, now);
  c.soundEndUs = now * 1000;
  c.beatMs = now;
  c.policy = new SendPolicy(now);
  let bitrate = 0;
  c.encoder = {
    encodeQueueSize: 0,
    state: "configured",
    configure: (x: any) => (bitrate = x.bitrate),
    encode(f: any, { keyFrame }: any) {
      const byteLength = Math.round(keyFrame ? self.keyBytes : (bitrate / 240) * self.motion);
      c.sendVideo({ type: keyFrame ? "key" : "delta", byteLength, timestamp: f.timestamp, copyTo() {} });
    },
  };
  return self;
}

test("after a page stall the silence is stamped with the time it stands for (review, finding 3)", () => {
  const s = sender();
  try {
    s.run(10_000);
    expect(s.behind()).toBe(0);
    for (const stall of [5000, 14_000, 1500]) {
      s.stall(stall);
      s.run(1000);
      expect(Math.abs(s.behind()), `after ${stall} ms`).toBeLessThanOrEqual(50);
    }
    // Each stamp goes on from the end of the silence before it, or later.
    s.sent.slice(1).forEach((m, k) => {
      const end = s.sent[k].tsMs + s.sent[k].frames / 48;
      expect(m.tsMs).toBeGreaterThanOrEqual(end - 0.01);
    });
    // A hole the sound's own stamps name, longer than its fill.
    s.sound = true;
    s.run(1000);
    s.stampUs += 5_000_000;
    s.run(10);
    const [fill, sound] = s.sent.slice(-2);
    expect([fill.kind, fill.frames, sound.kind]).toEqual([4, 48000, 3]);
    expect(fill.tsMs + 1000).toBeCloseTo(sound.tsMs, 2);
  } finally {
    s.done();
  }
});

test("sound stamps that start over are on the page's clock at once (review, finding 4)", () => {
  for (const quietMs of [0, 100, 400]) {
    for (const fromUs of [0, 89.5e6]) {
      const s = sender();
      try {
        s.sound = true;
        s.run(2000);
        s.sound = false;
        s.run(quietMs);
        s.sound = true;
        s.stampUs = fromUs;
        for (let k = 0; k < 20; k++) {
          s.run(500);
          expect(Math.abs(s.behind()), `${quietMs} ms, from ${fromUs}`).toBeLessThanOrEqual(10);
        }
        expect(s.sent.filter((m) => m.kind === 5), "no silence is taken back").toEqual([]);
      } finally {
        s.done();
      }
    }
  }
});

/**
 * The server's side of the pictures: each unit is decoded `delayMs` after the
 * page sent it (the server's buffer, 0.4 to 1.5 s), `refuse(nth key or 0)`
 * refuses one, and the status goes back
 * every second, 20 ms late (`needs_key` / `keys_done`, as in `video.rs`).
 */
function decoder(
  s: ReturnType<typeof sender>,
  delayMs: number,
  refuse: (key: number, at: number) => boolean,
) {
  const way: { at: number; key: number }[] = [];
  const back: { at: number; st: object }[] = [];
  let seen = 0;
  let keys = 0;
  let refused = false;
  let done = 0;
  s.each = (now) => {
    for (; seen < s.sent.length; seen++) {
      const kind = s.sent[seen].kind;
      if (kind === 1 || kind === 2) way.push({ at: now + delayMs, key: kind === 1 ? ++keys : 0 });
    }
    while (way.length && way[0].at <= now) {
      const u = way.shift()!;
      if (u.key) [done, refused] = [done + 1, false];
      if (refuse(u.key, now)) refused = true;
    }
    if (now % 1000 === 0)
      back.push({ at: now + 20, st: { has_audio: false, needs_key: refused, keys_done: done } });
    while (back.length && back[0].at <= now) s.c.serverStatus(back.shift()!.st);
  };
  return { keys: () => keys };
}

test("one refusal costs one key frame, at any moment (review 3, finding 2)", () => {
  for (const delayMs of [400, 1500]) {
    for (let phase = 0; phase < 1000; phase += 70) {
      const s = sender();
      try {
        s.c.sound = null;
        s.pictures = true;
        s.linkBytesPerMs = 2500;
        let hit = false;
        const d = decoder(s, delayMs, (key, at) => {
          if (hit || key || at < 6000 + phase) return false;
          return (hit = true);
        });
        s.run(15_000);
        expect([hit, d.keys()], `${delayMs} ms, refused at ${phase}`).toEqual([true, 2]);
      } finally {
        s.done();
      }
    }
  }
});

test("a key frame that is itself refused is asked for again, until one decodes", () => {
  const s = sender();
  try {
    s.c.sound = null;
    s.pictures = true;
    const d = decoder(s, 400, (key) => key >= 1 && key <= 3);
    s.run(15_000);
    expect(d.keys()).toBe(4);
  } finally {
    s.done();
  }
});

test("a key frame the encoder dropped is asked for again", () => {
  const s = sender();
  try {
    const asked: boolean[] = [];
    s.c.encoder.encode = (f: any, { keyFrame }: any) => {
      asked.push(keyFrame);
      if (asked.length === 1) return; // dropped
      s.c.sendVideo({ type: keyFrame ? "key" : "delta", byteLength: 9, timestamp: f.timestamp, copyTo() {} });
    };
    s.pictures = true;
    s.run(150);
    expect(asked).toEqual([true, false, true, false, false]);
    // Pictures given to the encoder before the key frame say nothing of it.
    s.c.keyAskedUs = 5000;
    s.c.sendVideo({ type: "delta", byteLength: 9, timestamp: 4999, copyTo() {} });
    expect([s.c.needKey, s.c.keyAskedUs]).toEqual([false, 5000]);
    // One still owed by the encoder is on its way too.
    s.c.serverStatus({ has_audio: false, needs_key: true, keys_done: 99 });
    expect(s.c.needKey).toBe(false);
  } finally {
    s.done();
  }
});

test("a refusal before the first status asks for a key frame (review, finding 5)", () => {
  for (const [needs_key, keys_done, key] of [
    [true, 1, true],
    [true, 0, false], // the first one is still on its way
    [false, 1, false],
  ]) {
    const s = sender();
    try {
      s.pictures = true;
      s.run(100);
      expect([s.c.keys, s.c.needKey]).toEqual([1, false]);
      s.c.serverStatus({ has_audio: false, needs_key, keys_done });
      expect(s.c.needKey).toBe(key);
    } finally {
      s.done();
    }
  }
});

/** Frames of sound in the socket's queue and beyond: what was sent, ms. */
const soundMs = (s: ReturnType<typeof sender>) =>
  s.sent.reduce((n, m) => n + (m.kind === 3 ? m.frames / 48 : 0), 0);

test("a stall the server's grown buffer bridges loses no sound (review 3, finding 1)", () => {
  for (const pictures of [false, true]) {
    for (const stall of [900, 1000, 1200, 1400, 2400, 2800]) {
      const s = sender();
      try {
        s.sound = true;
        s.pictures = pictures;
        s.linkBytesPerMs = 2500; // 20 Mb/s
        s.run(5000);
        s.linkBytesPerMs = 0;
        s.run(stall);
        s.linkBytesPerMs = 2500;
        s.run(5000);
        const what = `${stall} ms, pictures ${pictures}`;
        expect(s.sent.filter((m) => m.kind === 4 || m.kind === 5), what).toEqual([]);
        expect(soundMs(s), what).toBeCloseTo(10_000 + stall, 3);
        expect(s.texts, what).not.toContain("sound_break");
      } finally {
        s.done();
      }
    }
  }
});

test("a page stall on a quick link breaks nothing off either", () => {
  const s = sender();
  try {
    s.sound = true;
    s.linkBytesPerMs = 2500;
    s.run(1000);
    // 1.4 s of sound Chrome kept, all handled before a byte of it leaves.
    const from = s.stampUs;
    s.stall(1400);
    for (let k = 1; k <= 140; k++) {
      const data = { sampleRate: 48000, numberOfFrames: CHUNK, numberOfChannels: 1 };
      s.c.sendAudio({ ...data, timestamp: from + k * 10_000, copyTo() {}, close() {} });
    }
    s.run(1000);
    expect(s.texts).not.toContain("sound_break");
    expect(soundMs(s)).toBeCloseTo(3400, 3);
  } finally {
    s.done();
  }
});

test("a link under the sound's own rate never falls behind without end (review, finding 7)", () => {
  for (const pictures of [false, true]) {
    for (const mbps of [1.2, 0.8, 0.3]) {
      const s = sender();
      try {
        s.sound = true;
        s.pictures = pictures;
        s.linkBytesPerMs = (mbps * 1e6) / 8000;
        const what = `${mbps} Mb/s, pictures ${pictures}`;
        let held = 0;
        let bytes = 0;
        for (let k = 0; k < 1200; k++) {
          s.run(100);
          held = Math.max(held, s.c.queue.settle(s.c.ws.bufferedAmount).heldMs);
          bytes = Math.max(bytes, s.c.ws.bufferedAmount);
        }
        expect(held, what).toBeLessThanOrEqual(3010);
        // 3 s of sound with its headers, and the pictures' own window.
        expect(bytes, what).toBeLessThan(301 * 1929 + 57_000 + 5000);
        // Every break is silence in real time, told once, and the sound comes
        // back.
        const total = s.sent.reduce((n, m) => n + (m.kind === 5 ? -m.frames : m.frames), 0);
        expect(Math.abs(total / 48 - 120_000), what).toBeLessThan(400);
        const told = s.texts.filter((t) => t === "sound_break").length;
        expect(told, what).toBeGreaterThan(2);
        const track = s.sent.filter((m) => m.kind === 3 || m.kind === 4);
        const back = track.filter((m, k) => k > 0 && m.kind === 3 && track[k - 1].kind === 4);
        expect(Math.abs(back.length - told), what).toBeLessThanOrEqual(1);
        expect(s.errors).toEqual([]);
      } finally {
        s.done();
      }
    }
  }
});

test("a jam over the limit breaks the sound off with silence at the break", () => {
  const s = sender();
  try {
    s.sound = true;
    s.linkBytesPerMs = 2500;
    s.run(1000);
    s.linkBytesPerMs = 0;
    s.run(3000);
    expect(s.c.breakMs, "3 s of sound wait: all of it is sent").toBeNull();
    s.run(150);
    expect(s.c.breakMs).not.toBeNull();
    s.linkBytesPerMs = 2500;
    s.run(1000);
    expect(s.c.breakMs).toBeNull();
    expect(s.texts.filter((t) => t === "sound_break").length).toBe(1);
    const sound = s.sent.filter((m) => m.kind === 3);
    const hole = sound.findIndex((m, k) => k > 0 && m.tsMs - sound[k - 1].tsMs > 11);
    expect(hole, "some was not sent").toBeGreaterThan(0);
    const between = s.sent.slice(s.sent.indexOf(sound[hole - 1]) + 1, s.sent.indexOf(sound[hole]));
    expect(between.length, "a hole is always filled: its edges fade").toBeGreaterThan(0);
    expect(between.every((m) => m.kind !== 3)).toBe(true);
  } finally {
    s.done();
  }
});

test("the socket's queue names what still waits in it, in order", () => {
  const q = new SocketQueue();
  q.push(100, { soundMs: 10 });
  q.push(50, { pictureMs: 7, key: true });
  q.push(50, {});
  q.push(100, { soundMs: 10 });
  expect([q.settle(300).heldMs, q.hasKey(), q.ageMs(10)]).toEqual([20, true, 3]);
  expect([q.settle(201).heldMs, q.hasKey()], "its last byte still waits").toEqual([20, true]);
  expect([q.settle(200).heldMs, q.hasKey()]).toEqual([10, true]);
  expect([q.settle(150).heldMs, q.hasKey(), q.ageMs(10)]).toEqual([10, false, 0]);
  expect([q.settle(0).heldMs, q.waiting.length]).toEqual([0, 0]);
});

/** How long a share's first key frame takes to leave at `mbps`, ms. */
function keyLeaves(mbps: number, sound: boolean): number {
  const s = sender();
  try {
    if (!sound) s.c.sound = null;
    s.sound = sound;
    s.pictures = true;
    s.keyBytes = 700_000;
    s.motion = 0; // a still page after it
    s.linkBytesPerMs = (mbps * 1e6) / 8000;
    const from = s.now;
    for (;;) {
      s.run(10);
      const all = s.sent.some((m) => m.kind === 1);
      if (all && !s.c.queue.settle(s.c.ws.bufferedAmount).hasKey()) return s.now - from;
    }
  } finally {
    s.done();
  }
}

test("a share with no sound uses the whole link (review 3, finding 5)", () => {
  for (const [mbps, ms] of [[50, 112], [20, 280], [10, 560]]) {
    expect(keyLeaves(mbps, false), `${mbps} Mb/s`).toBeLessThanOrEqual(ms + 50);
  }
});

test("with sound no picture fills the socket ahead of it", () => {
  for (const sound of [true, false]) {
    const s = sender();
    try {
      if (!sound) s.c.sound = null;
      s.sound = sound;
      s.pictures = true;
      s.keyBytes = 700_000;
      s.linkBytesPerMs = 1250;
      let worst = 0;
      s.each = () => (worst = Math.max(worst, s.c.ws.bufferedAmount));
      s.run(3000);
      if (sound) expect(worst).toBeLessThan(48 * 1024 + 8 * 1024 + 2 * 1929);
      else expect(worst).toBeGreaterThan(600_000);
    } finally {
      s.done();
    }
  }
});

test("on a slow link the pictures of a share with no sound give way too", () => {
  for (const mbps of [4, 2]) {
    const s = sender();
    try {
      s.c.sound = null;
      s.pictures = true;
      s.linkBytesPerMs = (mbps * 1e6) / 8000;
      s.run(30_000);
      const ages: number[] = [];
      s.each = () => ages.push(s.c.queue.settle(s.c.ws.bufferedAmount).ageMs(s.now));
      s.run(60_000);
      ages.sort((a, b) => a - b);
      // A raise's key frame may take longer, ordinary pictures not.
      expect(ages[ages.length * 0.95], `${mbps} Mb/s`).toBeLessThan(250);
      expect(s.c.policy.bitrate, `${mbps} Mb/s`).toBeLessThan(mbps * 1.05e6);
    } finally {
      s.done();
    }
  }
});

test("a key frame the encoder dropped before the capture started over is asked for again", () => {
  const s = sender();
  try {
    s.pictures = true;
    s.run(100);
    s.c.needKey = false;
    s.c.keyAskedUs = 5_000_000; // owed, and dropped
    for (const [ts, owed, ask] of [
      [4_950_000, 5_000_000, false], // in flight before it
      [4_800_000, null, true], // the stamps went back over 100 ms
    ] as const) {
      s.c.sendVideo({ type: "delta", byteLength: 9, timestamp: ts, copyTo() {} });
      expect([s.c.keyAskedUs, s.c.needKey], `${ts}`).toEqual([owed, ask]);
    }
  } finally {
    s.done();
  }
});

test("a quiet capture's socket queue keeps only what still waits", () => {
  const s = sender();
  try {
    s.pictures = true;
    s.linkBytesPerMs = 2500;
    s.run(60_000); // no sound at all, a sound track announced
    expect(s.c.queue.waiting.length).toBeLessThan(10);
  } finally {
    s.done();
  }
});

test("a text is counted in the bytes the socket counts", () => {
  const s = sender();
  try {
    const before = s.c.queue.sent;
    s.c.send(JSON.stringify({ type: "hello", name: "Chrome žltý kôň" }));
    expect(s.c.queue.sent - before).toBe(
      new TextEncoder().encode('{"type":"hello","name":"Chrome žltý kôň"}').length,
    );
  } finally {
    s.done();
  }
});

test("a stall a tunnel share's deep buffer absorbed is no sign of a slow link (#360 review)", () => {
  // A tunnel share holds 1500 ms; a 0.9 s stall leaves about 600 ms, then the
  // buffer refills. That is jitter, not bandwidth: no held pictures, no cut.
  const st = (buffer_ms: number, state = "playing") => ({ has_audio: true, state, buffer_ms, target_ms: 1500 });
  const p = new SendPolicy(0);
  p.status(st(1500), 0, 0);
  p.status(st(600), 0, 5000);
  expect(p.bitrate).toBe(6_000_000);
  expect(p.allow(0, false, 5001)).toBe(true);
  // A link that really carries less drains it on: under 200 ms it reacts.
  p.status(st(199), 0, 9000);
  expect(p.bitrate).toBe(4_200_000);
  expect(p.allow(0, false, 9001)).toBe(false);
});
