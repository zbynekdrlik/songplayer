// #410: the controller-socket gate's pure verdict (no browser, no box).
import { test, expect } from "@playwright/test";
import { CUT_FRAME_BUDGET_MS, cutFailures, shapeFailures, type Arrived } from "./control-ws-gate";

const frame = (over: Record<string, unknown> = {}) =>
  JSON.stringify({
    type: "program",
    v: 1,
    source: 4,
    sound_source: 4,
    sound_held: false,
    fading: false,
    cut_refused: [{ source: 9, reason: "playlist_inactive" }],
    on_air: { playlist_id: 4, video_id: 879, title: "O Come All Ye Faithful" },
    ...over,
  });

test.describe("control socket gate (#410)", () => {
  test("the contract's frame passes, nulls included", () => {
    expect(shapeFailures(frame())).toEqual([]);
    expect(
      shapeFailures(frame({ source: null, cut_refused: null, on_air: null })),
    ).toEqual([]);
    expect(shapeFailures(frame({ on_air: { playlist_id: 4, video_id: 879, title: null } }))).toEqual([]);
    expect(shapeFailures(frame({ source: -2 }))).toEqual([]);
  });

  test("a frame off the contract is named field by field", () => {
    expect(shapeFailures("{")).toEqual(["not JSON: {"]);
    expect(shapeFailures("[]")).toEqual(["not an object"]);
    expect(shapeFailures(frame({ type: "status" }))).toEqual(['type "status", not "program"']);
    expect(shapeFailures(frame({ v: 2 }))).toEqual(["v 2, not 1"]);
    expect(shapeFailures(frame({ source: "4" }))).toEqual(['source "4"']);
    expect(shapeFailures(frame({ source: 4.5 }))).toEqual(["source 4.5"]);
    expect(shapeFailures(frame({ sound_source: "4" }))).toEqual(['sound_source "4"']);
    expect(shapeFailures(frame({ sound_held: null }))).toEqual(["sound_held null"]);
    expect(shapeFailures(frame({ fading: undefined }))).toEqual(["fading undefined"]);
    // A field the contract does not name (the retired `previous`, #410).
    expect(shapeFailures(frame({ previous: 7 }))).toEqual(["a field the contract does not name: previous"]);
    expect(shapeFailures(frame({ fading: 0 }))).toEqual(["fading 0"]);
    expect(shapeFailures(frame({ cut_refused: [{ source: 9 }] }))).toEqual(['cut_refused [{"source":9}]']);
    expect(shapeFailures(frame({ cut_refused: {} }))).toEqual(["cut_refused {}"]);
    expect(shapeFailures(frame({ on_air: { playlist_id: 4, title: "x" } }))).toEqual([
      'on_air {"playlist_id":4,"title":"x"}',
    ]);
  });

  test("a cut seen in time passes", () => {
    const frames: Arrived[] = [
      { at_ms: 1_000, text: frame({ source: 7 }) },
      { at_ms: 5_040, text: frame({ source: 4, fading: true }) },
      { at_ms: 5_400, text: frame({ source: 4, fading: false }) },
    ];
    expect(cutFailures(frames, { from: 7, to: 4, sent_ms: 5_000 })).toEqual([]);
  });

  test("a frame from before the cut does not count as the cut's", () => {
    // Source 4 was on program earlier; only a frame after the send counts.
    const frames: Arrived[] = [{ at_ms: 1_000, text: frame({ source: 4 }) }];
    expect(cutFailures(frames, { from: 7, to: 4, sent_ms: 5_000 })).toEqual([
      "no frame named source 4 after the cut 7 → 4",
    ]);
  });

  test("a cut that reaches the socket late fails with its delay", () => {
    const sent = 5_000;
    const ok: Arrived[] = [{ at_ms: sent + CUT_FRAME_BUDGET_MS, text: frame() }];
    expect(cutFailures(ok, { from: 7, to: 4, sent_ms: sent })).toEqual([]);
    const late: Arrived[] = [{ at_ms: sent + CUT_FRAME_BUDGET_MS + 1, text: frame() }];
    expect(cutFailures(late, { from: 7, to: 4, sent_ms: sent })).toEqual([
      `the cut 7 → 4 reached the socket ${CUT_FRAME_BUDGET_MS + 1} ms after it was sent (budget ${CUT_FRAME_BUDGET_MS} ms)`,
    ]);
  });

  test("a malformed frame anywhere fails the cut, named", () => {
    const frames: Arrived[] = [
      { at_ms: 1_000, text: frame({ v: 0 }) },
      { at_ms: 5_100, text: frame() },
    ];
    expect(cutFailures(frames, { from: 7, to: 4, sent_ms: 5_000 })).toEqual([
      "a frame off the contract: v 0, not 1",
    ]);
  });
});
