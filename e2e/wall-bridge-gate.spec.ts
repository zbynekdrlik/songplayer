/**
 * Unit tests for the wall gate's verdict from wall-bridge's engine windows
 * (#272, `wall-bridge-gate.ts`). Runs in the ubuntu mock suite: no browser,
 * no box; these `test()` blocks never touch the `page` fixture.
 */

import { test, expect } from "@playwright/test";
import {
  ARENA_MAX_SLIPS,
  EngineWindow,
  ENGINE_TAKE_S,
  MIN_WINDOWS,
  coversTake,
  engineFailures,
  parseWindows,
  slips,
  takeCounts,
} from "./wall-bridge-gate";

/** A clean 10 s window of a 30 fps picture on a 60 Hz wall from `start`. */
function window(start: number, extra: Partial<EngineWindow> = {}): EngineWindow {
  return {
    start_ms: start,
    end_ms: start + 10_003,
    new: 300,
    runs: [0, 300, 0, 0, 0, 0, 0, 0, 0],
    drops: 0,
    missed_vblanks: 0,
    ...extra,
  };
}

const T0 = 1_766_072_512_000;

test("only the windows wholly inside the take count", () => {
  const ws = [
    window(T0 - 5_000), // starts before the take
    window(T0 + 5_000),
    window(T0 + 15_004),
    window(T0 + 25_008),
    window(T0 + 35_012), // ends after the take
  ];
  const c = takeCounts(ws, T0, T0 + 40_000);
  expect(c.windows).toBe(3);
  expect(c.pictures).toBe(900);
  expect(c.uneven).toBe(0);
  // A window that ends exactly at the take's end counts.
  expect(takeCounts([window(T0)], T0, T0 + 10_003).windows).toBe(1);
  expect(takeCounts([window(T0)], T0 + 1, T0 + 10_003).windows).toBe(0);
  expect(takeCounts([window(T0)], T0, T0 + 10_002).windows).toBe(0);
});

test("uneven pictures are those held 1 or 3 refreshes, stalls 4 or more", () => {
  const ws = [
    window(T0, { runs: [3, 290, 4, 1, 0, 0, 0, 0, 2] }),
    window(T0 + 10_003, { runs: [1, 296, 2, 0, 1], drops: 2, missed_vblanks: 5 }),
  ];
  const c = takeCounts(ws, T0, T0 + 30_000);
  expect(c).toEqual({
    windows: 2,
    pictures: 600,
    uneven: 3 + 4 + 1 + 2,
    stalls: 1 + 2 + 1,
    drops: 2,
    missed_vblanks: 5,
  });
});

test("a slip is two uneven pictures, a lone one counts as one", () => {
  expect([0, 1, 2, 3, 4, 41].map(slips)).toEqual([0, 1, 1, 2, 2, 21]);
});

test("a clean take passes, the slip budget is the Arena output's", () => {
  const ws = [0, 1, 2, 3].map((i) => window(T0 + i * 10_003));
  expect(engineFailures("wall-30", takeCounts(ws, T0, T0 + 40_012))).toEqual([]);
  const atBudget = { ...takeCounts(ws, T0, T0 + 40_012), uneven: 2 * ARENA_MAX_SLIPS };
  expect(engineFailures("wall-30", atBudget)).toEqual([]);
  const over = { ...atBudget, uneven: 2 * ARENA_MAX_SLIPS + 1 };
  expect(engineFailures("wall-30", over)).toEqual([
    `wall-30 (Arena's output, wall-bridge's engine): JUDDER: ${2 * ARENA_MAX_SLIPS + 1} of 1200 pictures held 1 or 3 refreshes (${ARENA_MAX_SLIPS + 1} slips, at most ${ARENA_MAX_SLIPS})`,
  ]);
});

test("a stall, a drop and a missed refresh each fail by name", () => {
  const base = takeCounts([0, 1, 2].map((i) => window(T0 + i * 10_003)), T0, T0 + 40_000);
  expect(engineFailures("wall-25", { ...base, stalls: 2, drops: 1, missed_vblanks: 3 })).toEqual([
    "wall-25 (Arena's output, wall-bridge's engine): 2 picture(s) held 4 or more refreshes: a stall",
    "wall-25 (Arena's output, wall-bridge's engine): 1 picture(s) never reached the wall",
    "wall-25 (Arena's output, wall-bridge's engine): wall-bridge's present missed 3 refresh(es): the wall stalled (wall-bridge's engine)",
  ]);
});

test("fewer than three whole windows is incomplete, never clean", () => {
  const two = takeCounts([0, 1].map((i) => window(T0 + i * 10_003)), T0, T0 + 40_000);
  expect(MIN_WINDOWS).toBe(3);
  expect(engineFailures("wall-30", two)).toEqual([
    "wall-30 (Arena's output, wall-bridge's engine): the measurement is INCOMPLETE: 2 whole window(s) in the take, 3 needed",
  ]);
  expect(engineFailures("wall-30", takeCounts([], T0, T0 + 40_000))).toHaveLength(1);
});

test("Arena's output keeps its budget of 20 slips (owner, #272, 5.11.2026)", () => {
  expect(ARENA_MAX_SLIPS).toBe(20);
});

test("the take is covered once a window reaches its end", () => {
  const ws = [window(T0), window(T0 + 10_003)];
  expect(coversTake(ws, T0 + 20_006)).toBe(true);
  expect(coversTake(ws, T0 + 20_007)).toBe(false);
  expect(coversTake([], T0)).toBe(false);
});

test("an answer that is not wall-bridge's window list is named", () => {
  expect(parseWindows({ windows: [window(T0)] })).toEqual([window(T0)]);
  expect(parseWindows({})).toBe("wall-bridge's answer has no `windows` list");
  expect(parseWindows(null)).toBe("wall-bridge's answer has no `windows` list");
  const { drops: _drops, ...noDrops } = window(T0);
  expect(parseWindows({ windows: [noDrops] })).toBe(
    "a wall-bridge window lacks a field the gate reads",
  );
  expect(parseWindows({ windows: [{ ...window(T0), runs: [1, "x"] }] })).toBe(
    "a wall-bridge window lacks a field the gate reads",
  );
});

// CI 51164630546 (22.12.2026): a 40 s take that began just after a window's
// start held two whole windows, because the engine's windows last
// 10.002-10.024 s, not 10 s.
test("a take holds three whole windows wherever it begins", () => {
  const windowMs = 10_030;
  const windows = Array.from({ length: 12 }, (_, i) => ({
    start_ms: i * windowMs,
    end_ms: (i + 1) * windowMs,
    new: 300,
    runs: [0, 300, 0, 0, 0, 0, 0, 0, 0],
    drops: 0,
    missed_vblanks: 0,
  }));
  for (let from = 0; from < windowMs; from += 10) {
    const counts = takeCounts(windows as never, from, from + ENGINE_TAKE_S * 1000);
    expect(counts.windows, `from ${from} ms`).toBeGreaterThanOrEqual(MIN_WINDOWS);
  }
});
