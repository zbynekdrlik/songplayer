import { test, expect } from "@playwright/test";
import {
  MIN_FPS,
  READ_MS,
  assertOffProgram,
  offProgram,
  shareFailures,
  type ShareFigures,
} from "./share-gate";

// #360: the post-deploy share gate's verdict (`share-gate.ts`), node-side.

const start: ShareFigures = {
  state: "playing",
  connected: true,
  has_audio: true,
  audio_rate: 48000,
  underruns: 2,
  skips: 4,
  sound_breaks: 8,
  overflow_frames: 5,
  sound_frames: 1000,
  filled_frames: 600,
  resyncs: 1,
  decode_errors: 3,
  pictures: 100,
  shown: 90,
  boundaries: 300,
  video_size: "1280x720",
};

const clean = (s: number): ShareFigures => ({
  ...start,
  sound_frames: start.sound_frames + 48000 * s * 0.98,
  pictures: start.pictures + MIN_FPS * s,
  shown: start.shown + MIN_FPS * s,
  boundaries: start.boundaries + 30 * s,
});

test("a clean window passes", () => {
  expect(shareFailures(start, clean(60), 60)).toEqual([]);
});

test("every failure is named", () => {
  const end: ShareFigures = {
    ...clean(60),
    state: "refilling",
    connected: false,
    has_audio: false,
    underruns: 3,
    skips: 5,
    sound_breaks: 10,
    overflow_frames: 7,
    sound_frames: 1000,
    filled_frames: 5400,
    resyncs: 2,
    decode_errors: 5,
    video_size: null,
  };
  expect(shareFailures(start, end, 60)).toEqual([
    "the sharer is no longer connected",
    "state refilling, not playing",
    "the share carries no sound",
    "1 underruns (each an audible gap)",
    "1 skips of a backlog",
    "2 breaks of the sound by the page (its link too slow)",
    "2 frames dropped by a full buffer",
    "4800 frames of filled silence inside a running sound",
    "0 frames of sound received, under 2822400",
    "1 resyncs of the input's grid",
    "2 units the decoder refused",
    "no decoded picture size",
  ]);
});

test("too few pictures fail, exactly the minimum passes", () => {
  const few = { ...clean(60), pictures: start.pictures + MIN_FPS * 60 - 1 };
  expect(shareFailures(start, few, 60)).toEqual([
    `${MIN_FPS * 60 - 1} pictures decoded, under ${MIN_FPS * 60}`,
  ]);
  const unshown = { ...clean(60), shown: start.shown + 5 };
  expect(shareFailures(start, unshown, 60)).toEqual([
    `5 pictures shown, under ${MIN_FPS * 60}`,
  ]);
});

test("the gate never starts while the program is on the share, or unknown", () => {
  for (const source of [-3, undefined, null, "-3"]) expect(() => assertOffProgram(source)).toThrow(/hall/);
  for (const source of [-2, -1, 7]) assertOffProgram(source);
});

const never = () => new Promise<number>(() => {});

test("the share is closed the moment the program is on it, or cannot be read", async () => {
  for (const last of [async () => -3, async () => Promise.reject(new Error("no answer")), never]) {
    let reads = 0;
    let closed = () => {};
    let closes = 0;
    const measure = () => new Promise<void>((_, bad) => (closed = () => bad(new Error("the page is gone"))));
    const from = Date.now();
    const run = offProgram(
      async () => (++reads < 4 ? 7 : last()),
      async () => {
        closes += 1;
        closed();
      },
      measure,
      1,
      200,
    );
    await expect(run).rejects.toThrow(/hall|no answer|not read in 200 ms/);
    expect(reads).toBe(4);
    expect(closes).toBeGreaterThan(0);
    expect(Date.now() - from, "a hung read holds nothing up").toBeLessThan(2000);
  }
  expect(READ_MS).toBe(1000);
});

test("nothing starts while the first read says the share, or nothing", async () => {
  for (const source of [async () => -3, never]) {
    let started = false;
    const measure = async () => (started = true);
    await expect(offProgram(source, async () => {}, measure, 1, 50)).rejects.toThrow(/hall|not read/);
    expect(started).toBe(false);
  }
});

test("a failed measurement closes the share before the watch ends (review 3, finding 3)", async () => {
  const seen: string[] = [];
  const run = offProgram(
    async () => {
      seen.push("read");
      return 7;
    },
    async () => {
      seen.push("close");
      await new Promise((go) => setTimeout(go, 50));
      seen.push("closed");
    },
    async () => {
      throw new Error("no picture came");
    },
    5,
  );
  await expect(run).rejects.toThrow("no picture came");
  const close = seen.indexOf("close");
  expect(close).toBeGreaterThan(0);
  expect(seen.slice(close, seen.indexOf("closed")), "still watched while it closes").toContain("read");
});

test("a good measurement is handed on, its page left alone", async () => {
  let closes = 0;
  const measure = () => new Promise((go) => setTimeout(() => go("fine"), 30));
  expect(await offProgram(async () => 7, async () => (closes += 1), measure, 1)).toBe("fine");
  expect(closes).toBe(0);
});

test("a read that loses its race and fails later is no unhandled rejection (review 4: it never was)", async () => {
  const unhandled: unknown[] = [];
  const note = (e: unknown) => unhandled.push(e);
  process.on("unhandledRejection", note);
  try {
    const slow = () => new Promise((_, bad) => setTimeout(() => bad(new Error("late")), 60));
    await expect(offProgram(slow, async () => {}, async () => 1, 1, 20)).rejects.toThrow(/not read/);
    await new Promise((go) => setTimeout(go, 150));
    expect(unhandled).toEqual([]);
  } finally {
    process.off("unhandledRejection", note);
  }
});

test("a close that fails too keeps the real reason", async () => {
  const close = async () => {
    throw new Error("the page was gone already");
  };
  const failing = async () => {
    throw new Error("no picture came");
  };
  await expect(offProgram(async () => 7, close, failing, 1)).rejects.toThrow("no picture came");
  let reads = 0;
  const cut = async () => (++reads < 3 ? 7 : -3);
  // The page is closed for real: its measurement fails too.
  const gone = () => new Promise<void>((_, bad) => setTimeout(() => bad(new Error("gone")), 50));
  await expect(offProgram(cut, close, gone, 1)).rejects.toThrow(/hall/);
});
