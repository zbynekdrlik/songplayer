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
  VideoDecode,
  VideoRow,
  describeStall,
  gateVerdict,
  heldFailures,
  isUhdSong,
  mayPlayOn,
  newLateEvents,
  pickUhdSong,
  residentFailures,
  roundFailures,
  roundStalls,
  shouldPause,
} from "./gpu-clocks-gate";

const HELD: GpuClocks = {
  enabled: true,
  state: "held",
  graphics_mhz: 1785,
  memory_mhz: 9501,
  running_graphics_mhz: 1785,
  running_memory_mhz: 9501,
  since_ms: 1,
  error: null,
};

/** The pause of a round, ms (19.12.2026 13:40:00 UTC). */
const PAUSED = Date.UTC(2026, 11, 19, 13, 40, 0);

function late(utc_ms: number, late_us: number, kind = "compose"): LateEvent {
  return { utc_ms, kind, late_us };
}

function max(submitted: number, late_events: LateEvent[] = []): MaxRead {
  return { state: "running", submitted, late_events };
}

const DECODE: VideoDecode = {
  hw_decode: true,
  hw_requested: 4,
  open_fallbacks: 0,
  mid_stream_fallbacks: 2,
  mf_software: 1,
};

/** A round on a PC that holds its clocks. */
function round(over: Partial<Round> = {}): Round {
  return {
    decodeBefore: DECODE,
    decodePlaying: { ...DECODE, hw_requested: 5 },
    clocks: HELD,
    maxBefore: max(1000),
    maxAfter: max(1150),
    pausedAtMs: PAUSED,
    ...over,
  };
}

/** A round whose MAX stood still 128 ms, 2.6 s after the pause. */
function stalled(): Round {
  return round({ maxAfter: max(1150, [late(PAUSED + 2_600, 128_000)]) });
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
  for (const state of ["idle", "held_partly", "throttled", "moved", "refused", "no_nvidia"]) {
    expect(heldFailures({ ...HELD, state, error: "why" })).toEqual([
      `the GPU's clocks are ${state}, not held: why`,
    ]);
  }
  expect(heldFailures({ ...HELD, state: "idle" })[0]).toContain("no reason given");
  expect(heldFailures(undefined)).toHaveLength(1);
});

/** The switch is OFF unless "true": a PC where it is off fails by its name. */
test("a PC whose switch is not on fails naming the setting (#317)", () => {
  expect(heldFailures({ ...HELD, enabled: false, state: "off" })).toEqual([
    'gpu_clocks_hold is not "true" on this PC: the clocks are not held and the wall ' +
      "stops at every 4K song's end",
  ]);
});

test("a round with no stall passes, a small lateness included (#317)", () => {
  expect(roundFailures(round())).toEqual([]);
  expect(roundStalls(round())).toEqual([]);
  const small = round({ maxAfter: max(1150, [late(10, STALL_US - 1)]) });
  expect(roundStalls(small)).toEqual([]);
  expect(gateVerdict([round(), small, round()])).toEqual({ failures: [], notes: [] });
});

test("a step 20 ms late after the pause is a stall, said with its time (#317)", () => {
  const r = round({
    maxBefore: max(1000, [late(5, 90_000)]),
    maxAfter: max(1150, [late(5, 90_000), late(10, STALL_US), late(PAUSED + 2_600, 128_000, "send")]),
  });
  expect(roundStalls(r)).toEqual([late(10, STALL_US), late(PAUSED + 2_600, 128_000, "send")]);
  expect(describeStall(2, stalled(), roundStalls(stalled()))).toBe(
    "round 2: the GPU stood still after the 4K song's end: compose 128.0 ms late at " +
      "2026-12-19T13:40:02.600Z (+2.6 s after the pause)",
  );
  expect(roundFailures(r), "a stall is no failure of the round itself").toEqual([]);
});

/** One stalled round of three is logged; two fail the gate. */
test("the gate fails at two stalled rounds of three and logs a single one (#317)", () => {
  const one = gateVerdict([round(), stalled(), round()]);
  expect(one.failures).toEqual([]);
  expect(one.notes).toEqual([describeStall(2, stalled(), roundStalls(stalled()))]);
  const two = gateVerdict([stalled(), round(), stalled()]);
  expect(two.failures).toEqual([
    describeStall(1, stalled(), roundStalls(stalled())),
    describeStall(3, stalled(), roundStalls(stalled())),
  ]);
  expect(two.notes).toEqual([]);
});

/** A round that proves nothing fails whatever the stalls say. */
test("a round that is no round fails the gate on its own (#317)", () => {
  const refused = round({ clocks: { ...HELD, state: "refused", error: "why" } });
  expect(gateVerdict([round(), refused, round()]).failures).toEqual([
    "round 2: the GPU's clocks are refused, not held: why",
  ]);
});

test("only the steps after the pause are new, whatever the ring dropped (#317)", () => {
  const before = [late(1, 1), late(2, 2), late(2, 3, "send")];
  const after = [late(2, 3, "send"), late(3, 4)];
  expect(newLateEvents(before, after)).toEqual([late(3, 4)]);
  expect(newLateEvents([], after)).toEqual(after);
});

/** A song that ended up decoded in software proves nothing of a 4K
 *  hardware decode's end. */
test("a song that fell back to software fails the round (#317)", () => {
  for (const counter of ["open_fallbacks", "mid_stream_fallbacks", "mf_software"] as const) {
    const playing = { ...DECODE, hw_requested: 5, [counter]: DECODE[counter] + 1 };
    const failures = roundFailures(round({ decodePlaying: playing }));
    expect(failures, counter).toHaveLength(1);
    expect(failures[0], counter).toContain(`(${counter} rose)`);
  }
});

test("a round that proves nothing fails (#317)", () => {
  expect(roundFailures(round({ decodePlaying: DECODE }))[0]).toContain("no song was opened");
  expect(
    roundFailures(round({ decodePlaying: { ...DECODE, hw_requested: 5, hw_decode: false } }))[0],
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

/** The cleanup pauses the playlist unless a read says it is on air; a read
 *  that failed pauses it too. */
test("the cleanup pauses unless the playlist is on air (#317)", () => {
  expect(shouldPause(null, 3)).toBe(true);
  expect(shouldPause([], 3)).toBe(true);
  expect(shouldPause([7], 3)).toBe(true);
  expect(shouldPause([7, 3], 3)).toBe(false);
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

/** Any 4K song of every playlist the gate may play on, at random: the gate
 *  does not wear one file. */
test("a 4K song is picked at random; none is a failure that says where it looked (#317)", () => {
  const small = uhd({ id: 1, video_height: 1080, video_width: 1920 });
  const fast = playlist();
  const slow = playlist({ id: 4, name: "ytslow" });
  const candidates = [
    { playlist: fast, videos: [small, uhd({ id: 60 })] },
    { playlist: slow, videos: [small, uhd(), uhd({ id: 71 })] },
  ];
  const at = (r: number) => {
    const pick = pickUhdSong(candidates, () => r);
    return typeof pick === "string" ? pick : `${pick.playlist.name}/${pick.video.id}`;
  };
  expect(at(0)).toBe("ytfast/60");
  expect(at(0.34)).toBe("ytslow/70");
  expect(at(0.67)).toBe("ytslow/71");
  expect(at(0.999_999)).toBe("ytslow/71");
  const none = pickUhdSong([{ playlist: fast, videos: [small, uhd({ normalized: false })] }]);
  expect(none).toContain("no cached 3840x2160 song");
  expect(none).toContain("ytfast (1 songs)");
  expect(pickUhdSong([])).toContain("looked at none");
});

test("while video_decode is gpu, the round's song must stay on the card (#279)", () => {
  const before = { ...DECODE, video_decode: "gpu", gpu_resident_opens: 3, vram_refusals: 1 };
  const failures = (playing: object) => residentFailures(before, { ...before, ...playing });
  expect(failures({ gpu_resident_opens: 4 })).toEqual([]);
  expect(failures({})).toHaveLength(1);
  expect(failures({ gpu_resident_opens: 4, vram_refusals: 2 })[0]).toContain("no memory");
  expect(failures({ gpu_resident_opens: 4, gpu_resident_blocked: "ndi_source_cpu" })[0]).toContain(
    "ndi_source_cpu",
  );
  expect(failures({ video_decode: "software" })).toEqual([]);
  const playing = { ...before, hw_requested: DECODE.hw_requested + 1 };
  expect(roundFailures(round({ decodeBefore: before, decodePlaying: playing }))).toHaveLength(1);
});
