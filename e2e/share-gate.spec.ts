import { test, expect } from "@playwright/test";
import {
  MIN_FPS,
  assertOffProgram,
  shareFailures,
  watchOffProgram,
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

test("the share is stopped the moment the program is on it, or cannot be read", async () => {
  for (const last of [async () => -3, async () => Promise.reject(new Error("no answer"))]) {
    let reads = 0;
    let stops = 0;
    const watch = watchOffProgram(
      async () => (++reads < 4 ? 7 : last()),
      async () => (stops += 1),
      () => false,
      1,
    );
    await expect(watch).rejects.toThrow(/hall|no answer/);
    expect([reads, stops]).toEqual([4, 1]);
  }
  let left = 3;
  let stops = 0;
  await watchOffProgram(async () => 7, async () => (stops += 1), () => left-- === 0, 1);
  expect(stops).toBe(0);
});
