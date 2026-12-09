import { test, expect } from "@playwright/test";
// @ts-ignore: the page's own module, no types.
import { ClockMap, SendPolicy, SoundTimeline, VideoOutbox } from "../sp-ui/screen_share.js";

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

test("a server buffer at half its target holds the pictures back", () => {
  const st = (o: object) => ({ has_audio: true, state: "playing", buffer_ms: 199, target_ms: 400, ...o });
  const p = new SendPolicy(0);
  for (const fine of [{ has_audio: false }, { state: "buffering" }, { buffer_ms: 200 }]) {
    p.status(st(fine), 5000);
    expect(p.allow(0, false, 5001)).toBe(true);
  }
  p.status(st({}), 6000);
  expect(p.bitrate).toBe(4_200_000);
  expect(p.allow(0, false, 6499)).toBe(false);
  expect(p.allow(0, false, 6500)).toBe(true);
  p.status(st({ state: "refilling", buffer_ms: 400 }), 7000);
  expect(p.bitrate, "at most every 2 s").toBe(4_200_000);
  expect(p.allow(0, false, 7100)).toBe(false);
});
