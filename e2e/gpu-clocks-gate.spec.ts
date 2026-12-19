/**
 * Unit tests of the GPU clocks gate's decisions (#317, `gpu-clocks-gate.ts`).
 * Runs in the mock suite: no browser, no box.
 */

import { test, expect } from "@playwright/test";
import {
  GpuClocks,
  LateEvent,
  MIN_WATCHED,
  MaxRead,
  ModePlaylist,
  Round,
  STALL_US,
  VideoRow,
  heldFailures,
  isUhdSong,
  mayPlayOn,
  newLateEvents,
  pickUhdSong,
  roundFailures,
} from "./gpu-clocks-gate";

const HELD: GpuClocks = {
  enabled: true,
  state: "held",
  graphics_mhz: 1785,
  memory_mhz: 9501,
  since_ms: 1,
  error: null,
};

function late(utc_ms: number, late_us: number, kind = "compose"): LateEvent {
  return { utc_ms, kind, late_us };
}

function max(submitted: number, late_events: LateEvent[] = []): MaxRead {
  return { state: "running", submitted, late_events };
}

/** A round on a PC that holds its clocks. */
function round(over: Partial<Round> = {}): Round {
  return {
    decodeBefore: { hw_decode: true, hw_requested: 4, open_fallbacks: 0 },
    decodePlaying: { hw_decode: true, hw_requested: 5, open_fallbacks: 0 },
    clocks: HELD,
    maxBefore: max(1000),
    maxAfter: max(1150),
    ...over,
  };
}

const playlist = (over: Partial<ModePlaylist> = {}): ModePlaylist => ({
  id: 3,
  name: "ytfast",
  ndi_output_name: "SP-fast",
  is_active: true,
  kind: "youtube",
  playback_mode: "continuous",
  ...over,
});

const uhd = (over: Partial<VideoRow> = {}): VideoRow => ({
  id: 70,
  title: "Song",
  normalized: true,
  duration_ms: 200_000,
  video_width: 3840,
  video_height: 2160,
  ...over,
});

test("held clocks pass; every other state fails by name (#317)", () => {
  expect(heldFailures(HELD)).toEqual([]);
  for (const state of ["idle", "held_partly", "refused", "no_nvidia"]) {
    expect(heldFailures({ ...HELD, state, error: "why" })).toEqual([
      `the GPU's clocks are ${state}, not held: why`,
    ]);
  }
  expect(heldFailures({ ...HELD, state: "idle" })[0]).toContain("no reason given");
  expect(heldFailures({ ...HELD, enabled: false, state: "off" })[0]).toContain(
    "gpu_clocks_hold is off",
  );
  expect(heldFailures(undefined)).toHaveLength(1);
});

test("a round with no stall passes, a small lateness included (#317)", () => {
  expect(roundFailures(round())).toEqual([]);
  const small = round({ maxAfter: max(1150, [late(10, STALL_US - 1)]) });
  expect(roundFailures(small)).toEqual([]);
});

test("a step 20 ms late after the pause fails with its lateness (#317)", () => {
  const stalled = round({
    maxBefore: max(1000, [late(5, 90_000)]),
    maxAfter: max(1150, [late(5, 90_000), late(10, STALL_US), late(10, 128_000, "send")]),
  });
  expect(roundFailures(stalled)).toEqual([
    "the GPU stood still after the 4K song's end: compose 20.0 ms, send 128.0 ms",
  ]);
});

test("only the steps after the pause are new, whatever the ring dropped (#317)", () => {
  const before = [late(1, 1), late(2, 2), late(2, 3, "send")];
  const after = [late(2, 3, "send"), late(3, 4)];
  expect(newLateEvents(before, after)).toEqual([late(3, 4)]);
  expect(newLateEvents([], after)).toEqual(after);
});

test("a round that proves nothing fails (#317)", () => {
  const decode = { hw_decode: true, hw_requested: 4, open_fallbacks: 0 };
  expect(roundFailures(round({ decodePlaying: decode }))[0]).toContain("no song was opened");
  expect(
    roundFailures(round({ decodePlaying: { ...decode, hw_requested: 5, open_fallbacks: 1 } }))[0],
  ).toContain("fell back to software");
  expect(
    roundFailures(round({ decodePlaying: { ...decode, hw_requested: 5, hw_decode: false } }))[0],
  ).toContain("video_hw_decode is off");
  expect(roundFailures(round({ maxAfter: max(1000 + MIN_WATCHED - 1) }))[0]).toContain(
    `only ${MIN_WATCHED - 1} MAX boundaries`,
  );
  expect(roundFailures(round({ maxAfter: max(1000 + MIN_WATCHED) }))).toEqual([]);
  const off = { ...max(1000), state: "off" };
  expect(roundFailures(round({ maxBefore: off }))[0]).toContain("off before the pause");
  expect(roundFailures(round({ maxAfter: { ...max(1150), state: "quiesced" } }))[0]).toContain(
    "quiesced after the pause",
  );
  expect(roundFailures(round({ clocks: { ...HELD, state: "refused" } }))[0]).toContain("refused");
});

test("the gate plays only on an active YouTube playlist that is free (#317)", () => {
  expect(mayPlayOn(playlist(), [7], new Set([8]))).toBe(true);
  expect(mayPlayOn(playlist(), [3], new Set())).toBe(false);
  expect(mayPlayOn(playlist(), [], new Set([3]))).toBe(false);
  expect(mayPlayOn(playlist({ is_active: false }), [], new Set())).toBe(false);
  expect(mayPlayOn(playlist({ playback_mode: "loop" }), [], new Set())).toBe(false);
  for (const kind of ["custom", "dabing", "presentation", "test"]) {
    expect(mayPlayOn(playlist({ kind }), [], new Set()), kind).toBe(false);
  }
});

test("only a cached 3840x2160 song long enough for a round is one (#317)", () => {
  expect(isUhdSong(uhd())).toBe(true);
  expect(isUhdSong(uhd({ duration_ms: null })), "an unknown length").toBe(true);
  expect(isUhdSong(uhd({ duration_ms: 29_999 }))).toBe(false);
  expect(isUhdSong(uhd({ normalized: false }))).toBe(false);
  expect(isUhdSong(uhd({ video_height: 2032 })), "3840x2032 never stalled").toBe(false);
  expect(isUhdSong(uhd({ video_width: 2560, video_height: 1440 }))).toBe(false);
  expect(isUhdSong(uhd({ video_width: null, video_height: null }))).toBe(false);
});

test("the first 4K song is picked; none is a failure that says where it looked (#317)", () => {
  const small = uhd({ id: 1, video_height: 1080, video_width: 1920 });
  const slow = playlist({ id: 4, name: "ytslow" });
  expect(
    pickUhdSong([
      { playlist: playlist(), videos: [small] },
      { playlist: slow, videos: [small, uhd(), uhd({ id: 71 })] },
    ]),
  ).toEqual({ playlist: slow, video: uhd() });
  const none = pickUhdSong([{ playlist: playlist(), videos: [small, uhd({ normalized: false })] }]);
  expect(none).toContain("no cached 3840x2160 song");
  expect(none).toContain("ytfast (1 songs)");
  expect(pickUhdSong([])).toContain("looked at none");
});
