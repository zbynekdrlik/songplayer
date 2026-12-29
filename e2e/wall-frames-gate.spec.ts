/**
 * Unit tests for the post-deploy wall frame gate's decision (#272 lane 2,
 * `wall-frames-gate.ts`). Runs in the ubuntu mock suite
 * (playwright.config.ts): no browser and no box; these `test()` blocks never
 * touch the `page` fixture.
 */

import { test, expect } from "@playwright/test";
import {
  landedLateFailures,
  EXIT_CAPTURE_FAILED,
  EXIT_CLEAN,
  EXIT_DEFECTS,
  EXIT_INCOMPLETE,
  EXIT_NOTHING_DECODED,
  EXIT_USAGE,
  MAX_CLOCK_MOVES,
  ArenaLayer,
  WallFramesReport,
  coveringLayers,
  inFrontNotes,
  arenaLostRefreshes,
  refreshRateFailures,
  wallFramesFailures,
} from "./wall-frames-gate";

/** A clean 40 s take of the 30 fps clip on a 60 Hz wall. */
function clean(): WallFramesReport {
  return {
    verdict: "clean",
    fps: 30,
    samples: 2400,
    decoded: 2398,
    boundaries: 1200,
    lost_frames: 0,
    lost_boundaries: 0,
    jumps_back: 0,
    cadence_errors: 0,
    frozen: false,
    weights: { mismatches: 0 },
    refreshes: { judged: 1196, uneven: 0, unresolved: 0 },
    unverified: { steps: 0 },
  };
}

test("a clean take passes", () => {
  expect(wallFramesFailures("wall-30", EXIT_CLEAN, clean())).toEqual([]);
});

test("judder fails and names the uneven boundaries", () => {
  const report = { ...clean(), verdict: "defects" as const };
  report.refreshes = { judged: 1196, uneven: 536, unresolved: 0 };
  expect(wallFramesFailures("wall-30", EXIT_DEFECTS, report)).toEqual([
    "wall-30: JUDDER: 536 of 1196 judged boundaries were held the wrong number of refreshes",
  ]);
});

/** Uneven boundaries held as a slip: long, then short, in turn. */
function held(...at: number[]) {
  return at.map((boundary, i) => ({ boundary, refreshes: i % 2 === 0 ? 3 : 1 }));
}

/** A take whose only defect is one slip at boundaries 708 and 709. */
function oneSlip(): WallFramesReport {
  return {
    ...clean(),
    verdict: "defects",
    refreshes: { judged: 1166, uneven: 2, unresolved: 0, uneven_boundaries: held(708, 709) },
  };
}

test("one slip per take passes (owner, #272, 30.10.2026)", () => {
  expect(wallFramesFailures("wall-30", EXIT_DEFECTS, oneSlip())).toEqual([]);
});

test("a lone uneven boundary is one slip and passes (#272, CI 41189187432)", () => {
  const report = oneSlip();
  report.refreshes!.uneven = 3;
  report.refreshes!.uneven_boundaries = held(8, 708, 709);
  expect(wallFramesFailures("wall-30", EXIT_DEFECTS, report)).toEqual([]);
});

test("a slip is one refresh over the clip's own longest hold, at 25 fps too (#272)", () => {
  const take = (refreshes: number): WallFramesReport => {
    const report = { ...oneSlip(), fps: 25 };
    report.refreshes = {
      ...report.refreshes!,
      uneven: 1,
      uneven_boundaries: [{ boundary: 708, refreshes }],
    };
    return report;
  };
  expect(wallFramesFailures("wall-25", EXIT_DEFECTS, take(4))).toEqual([]);
  expect(wallFramesFailures("wall-25", EXIT_DEFECTS, take(5))).not.toEqual([]);
});

test("a freeze is no slip, however few boundaries it touches (#272)", () => {
  const report = oneSlip();
  report.refreshes!.uneven = 1;
  report.refreshes!.uneven_boundaries = [{ boundary: 708, refreshes: 4 }];
  expect(wallFramesFailures("wall-30", EXIT_DEFECTS, report)).toHaveLength(1);
});

test("three slips per take pass (owner, #272, 31.10.2026)", () => {
  const report = oneSlip();
  report.refreshes!.uneven = 6;
  report.refreshes!.uneven_boundaries = held(8, 9, 708, 709, 900, 901);
  expect(wallFramesFailures("wall-30", EXIT_DEFECTS, report)).toEqual([]);
});

test("four slips fail", () => {
  const report = oneSlip();
  report.refreshes!.uneven = 8;
  report.refreshes!.uneven_boundaries = held(8, 9, 708, 709, 900, 901, 1000, 1001);
  expect(wallFramesFailures("wall-30", EXIT_DEFECTS, report)).toEqual([
    "wall-30: JUDDER: 8 of 1166 judged boundaries were held the wrong number of refreshes",
  ]);
});

test("four lone uneven boundaries are four slips and fail", () => {
  const report = oneSlip();
  report.refreshes!.uneven = 4;
  report.refreshes!.uneven_boundaries = held(8, 208, 708, 900);
  expect(wallFramesFailures("wall-30", EXIT_DEFECTS, report)).toHaveLength(1);
});

test("a run of seven neighbours is four slips and fails", () => {
  const report = oneSlip();
  report.refreshes!.uneven = 7;
  report.refreshes!.uneven_boundaries = held(700, 701, 702, 703, 704, 705, 706);
  expect(wallFramesFailures("wall-30", EXIT_DEFECTS, report)).toHaveLength(1);
});

test("a run of six neighbours is three slips and passes", () => {
  const report = oneSlip();
  report.refreshes!.uneven = 6;
  report.refreshes!.uneven_boundaries = held(700, 701, 702, 703, 704, 705);
  expect(wallFramesFailures("wall-30", EXIT_DEFECTS, report)).toEqual([]);
});

test("fewer listed boundaries than uneven ones fail", () => {
  const report = oneSlip();
  report.refreshes!.uneven = 4;
  expect(wallFramesFailures("wall-30", EXIT_DEFECTS, report)).toHaveLength(1);
});

test("a slip with no listed boundaries fails", () => {
  const report = oneSlip();
  delete report.refreshes!.uneven_boundaries;
  expect(wallFramesFailures("wall-30", EXIT_DEFECTS, report)).toHaveLength(1);
});

test("an unresolved boundary counts as a slip (#272, CI 41227214102)", () => {
  const incomplete = { ...clean(), verdict: "incomplete" as const };
  incomplete.refreshes = { judged: 1197, uneven: 0, unresolved: 2 };
  expect(wallFramesFailures("wall-30", EXIT_INCOMPLETE, incomplete)).toEqual([]);
  const report = oneSlip();
  report.refreshes!.unresolved = 2;
  expect(wallFramesFailures("wall-25", EXIT_DEFECTS, report)).toEqual([]);
  report.refreshes!.unresolved = 3;
  expect(wallFramesFailures("wall-25", EXIT_DEFECTS, report)).toHaveLength(1);
});

test("where the sender's own clock is read, it decides what the reader left open (#272, PP run 52426102752)", () => {
  // resolume-pp, 29.12.2026: 33 and 24 open, the read-back waits up to 22 ms on its GPU.
  const take = { ...clean(), verdict: "incomplete" as const };
  take.refreshes = { judged: 1175, uneven: 0, unresolved: 24 };
  expect(wallFramesFailures("wall-25", EXIT_INCOMPLETE, take)).toHaveLength(1);
  expect(wallFramesFailures("wall-25", EXIT_INCOMPLETE, take, null, 0)).toEqual([]);
  expect(wallFramesFailures("wall-25", EXIT_INCOMPLETE, take, null, 3)).toEqual([]);
  expect(wallFramesFailures("wall-25", EXIT_INCOMPLETE, take, null, 4)).toEqual([
    "wall-25: 4 late step(s) on SongPlayer's own clock beside 0 slip(s) read (at most 3 in all), 24 boundary(ies) unresolved",
  ]);
  const slip = oneSlip();
  slip.refreshes!.unresolved = 33;
  expect(wallFramesFailures("wall-30", EXIT_DEFECTS, slip)).toHaveLength(1);
  expect(wallFramesFailures("wall-30", EXIT_DEFECTS, slip, null, 2)).toEqual([]);
  expect(wallFramesFailures("wall-30", EXIT_DEFECTS, slip, null, 3)).not.toEqual([]);
});

test("the sender's own clock excuses nothing else (#272)", () => {
  const take = { ...clean(), verdict: "defects" as const };
  take.refreshes = { judged: 1175, uneven: 0, unresolved: 24 };
  expect(wallFramesFailures("wall-25", EXIT_DEFECTS, { ...take, lost_frames: 1 }, null, 0)).toHaveLength(1);
  // Four slips the reader is sure of fail, whatever the clock says.
  take.refreshes = { judged: 1000, uneven: 8, unresolved: 200, uneven_boundaries: held(8, 9, 708, 709, 900, 901, 1000, 1001) };
  expect(wallFramesFailures("wall-25", EXIT_DEFECTS, take, null, 0)).not.toEqual([]);
});

test("a busy GPU leaves many boundaries to the sender's own clock (#272, PP run 52454545993)", () => {
  // resolume-pp, 29.12.2026, beside 0, 1 and 2 more readers: 10-28, 66-79 and 346-356 of 1201 open.
  const take = { ...clean(), verdict: "incomplete" as const };
  take.refreshes = { judged: 843, uneven: 0, unresolved: 356 };
  expect(wallFramesFailures("wall-30", EXIT_INCOMPLETE, take, null, 0)).toEqual([]);
  expect(wallFramesFailures("wall-30", EXIT_INCOMPLETE, take, null, 4)).toHaveLength(1);
  expect(wallFramesFailures("wall-30", EXIT_INCOMPLETE, take)).toHaveLength(1);
  // Under the reader's own floor it says too little.
  take.refreshes = { judged: 299, uneven: 0, unresolved: 900 };
  expect(wallFramesFailures("wall-30", EXIT_INCOMPLETE, take, null, 0)).toHaveLength(1);
});

test("pictures the GPU finished a refresh late fail the sender's own clock (#272)", () => {
  // resolume-pp, run 52454545993: 19.4 ms after the offer, 23.6 at the 99th percentile.
  expect(landedLateFailures("wall-30", 60, { send_at_us_p50: 19_411, send_at_us_p99: 23_575 })).toEqual([]);
  expect(landedLateFailures("wall-30", 60, { send_at_us_p50: 19_411, send_at_us_p99: 36_077 })).toEqual([]);
  expect(landedLateFailures("wall-30", 60, { send_at_us_p50: 19_411, send_at_us_p99: 36_078 })).toEqual([
    "wall-30: a hundredth of the pictures reached Spout 16.7 ms after the usual moment, a refresh or more",
  ]);
});

test("an incomplete take with a contradiction or a short decode still fails", () => {
  const incomplete = { ...clean(), verdict: "incomplete" as const };
  incomplete.refreshes = { judged: 1197, uneven: 0, unresolved: 1, inconsistent: 1 };
  expect(wallFramesFailures("wall-30", EXIT_INCOMPLETE, incomplete)).toHaveLength(1);
  const short = { ...clean(), verdict: "incomplete" as const, decoded: 2000 };
  short.refreshes = { judged: 1197, uneven: 0, unresolved: 1 };
  expect(wallFramesFailures("wall-30", EXIT_INCOMPLETE, short)).toHaveLength(1);
  const quiet = { ...clean(), verdict: "incomplete" as const, decoded: 2000 };
  expect(wallFramesFailures("wall-30", EXIT_INCOMPLETE, quiet)).toHaveLength(1);
});

test("a slip beside any other defect fails, and the slip is named", () => {
  for (const other of [
    { jumps_back: 1 },
    { lost_frames: 1 },
    { lost_boundaries: 1 },
    { cadence_errors: 1 },
    { frozen: true },
    { weights: { mismatches: 1 } },
  ]) {
    const failures = wallFramesFailures("wall-30", EXIT_DEFECTS, { ...oneSlip(), ...other });
    expect(failures).toHaveLength(2);
    expect(failures[0]).toContain("JUDDER");
  }
});

test("a slip in a take a clean verdict could not hold fails", () => {
  for (const weak of [
    { refreshes: { judged: 1166, uneven: 2, unresolved: 0, inconsistent: 1, uneven_boundaries: held(8, 9) } },
    { unverified: { steps: 1 } },
    { decoded: 2000 },
    { refreshes: { judged: 299, uneven: 2, unresolved: 0, uneven_boundaries: held(8, 9) } },
    { refreshes: { judged: 1166, uneven: 2, unresolved: 3, uneven_boundaries: held(8, 9) } },
  ]) {
    expect(wallFramesFailures("wall-30", EXIT_DEFECTS, { ...oneSlip(), ...weak })).not.toEqual([]);
  }
});

test("every defect counter is named, in one failure each", () => {
  const report: WallFramesReport = {
    ...clean(),
    verdict: "defects",
    lost_frames: 3,
    lost_boundaries: 4,
    jumps_back: 5,
    cadence_errors: 6,
    frozen: true,
    weights: { mismatches: 7 },
    refreshes: { judged: 900, uneven: 8, unresolved: 0 },
  };
  expect(wallFramesFailures("wall-25", EXIT_DEFECTS, report)).toEqual([
    "wall-25: JUDDER: 8 of 900 judged boundaries were held the wrong number of refreshes",
    "wall-25: 5 jump(s) back: an older frame shown after a newer one",
    "wall-25: 3 frame(s) of the clip never shown",
    "wall-25: 4 boundary(ies) lost",
    "wall-25: 6 cadence error(s): a step off the 30 fps grid",
    "wall-25: 7 blend weight(s) off the pacer's rule",
    "wall-25: the wall froze: fewer new pictures than half the grid's boundaries",
  ]);
});

test("a defects verdict with no boundary read still fails", () => {
  const report: WallFramesReport = {
    ...clean(),
    verdict: "defects",
    boundaries: 0,
    refreshes: null,
  };
  expect(wallFramesFailures("wall-30", EXIT_DEFECTS, report)).toEqual([
    "wall-30: no boundary of the clip was read",
  ]);
});

test("an exit 1 whose counters read zero still fails", () => {
  const report = { ...clean(), verdict: "defects" as const };
  expect(wallFramesFailures("wall-30", EXIT_DEFECTS, report)).toEqual([
    "wall-30: the reader reported defects (exit 1) that no counter names",
  ]);
});

test("an incomplete take fails as incomplete, never as judder or clean", () => {
  const report: WallFramesReport = {
    ...clean(),
    verdict: "incomplete",
    decoded: 2000,
    unverified: { steps: 12 },
    refreshes: { judged: 250, uneven: 0, unresolved: 3 },
  };
  expect(wallFramesFailures("wall-30", EXIT_INCOMPLETE, report)).toEqual([
    "wall-30: the measurement is INCOMPLETE (not judder, not clean): 12 step(s) the capture did not see, 2000 of 2400 pictures decoded, 3 boundary(ies) unresolved, 250 boundaries judged",
  ]);
});

test("an incomplete take with no refresh check says so", () => {
  const report: WallFramesReport = {
    ...clean(),
    verdict: "incomplete",
    samples: 0,
    refreshes: null,
  };
  expect(wallFramesFailures("wall-30", EXIT_INCOMPLETE, report)).toEqual([
    "wall-30: the measurement is INCOMPLETE (not judder, not clean): no refresh check",
  ]);
});

test("nothing decoded = the wall does not show SongPlayer's program", () => {
  const failures = wallFramesFailures("wall-30", EXIT_NOTHING_DECODED, null);
  expect(failures).toHaveLength(1);
  expect(failures[0]).toContain("does not show SongPlayer's program");
  // #272 v2: the reader also exits 4 when it finds no copy of the clip.
  expect(failures[0]).toContain("no whole copy of the clip's strip and its ruler is in view");
  const report = { ...clean(), decoded: 0, located: null };
  expect(wallFramesFailures("wall-30", EXIT_NOTHING_DECODED, report)).toEqual(failures);
});

test("a failed capture fails with no verdict", () => {
  const failures = wallFramesFailures("wall-30", EXIT_CAPTURE_FAILED, null);
  expect(failures).toHaveLength(1);
  expect(failures[0]).toContain("capture of the wall output failed");
});

test("a usage error fails", () => {
  expect(wallFramesFailures("wall-30", EXIT_USAGE, null)).toEqual([
    "wall-30: the reader refused its arguments (exit 2)",
  ]);
});

test("no report fails, whatever the exit", () => {
  expect(wallFramesFailures("wall-30", EXIT_CLEAN, null)).toEqual([
    "wall-30: the reader exited 0 with no report",
  ]);
  expect(wallFramesFailures("wall-30", null, null)).toEqual([
    "wall-30: the reader exited null with no report",
  ]);
});

test("an exit 0 whose verdict is not clean fails", () => {
  const report = { ...clean(), verdict: "incomplete" as const };
  expect(wallFramesFailures("wall-30", EXIT_CLEAN, report)[0]).toContain("INCOMPLETE");
});

test("an unknown exit with a clean report fails", () => {
  expect(wallFramesFailures("wall-30", 9, clean())).toEqual([
    "wall-30: the reader exited 9 with the verdict clean",
  ]);
});

/** One Arena layer with `clips` as [name, connected, description]. */
function layer(clips: Array<[string, boolean, string]>, bypassed = false): ArenaLayer {
  return {
    bypassed: { value: bypassed },
    clips: clips.map(([name, on, description]) => ({
      name: { value: name },
      connected: { value: on ? "Connected" : "Disconnected" },
      video: { description },
    })),
  };
}

test("the layers drawn above the MAX clip are named, bypassed ones left out (#272)", () => {
  const layers = [
    layer([["Botanical", false, "Botanical.mov"]]),
    layer([["Yt music", true, "SP-program-MAX"]]),
    layer([["Yt music", true, "SP-program-MAX"]]),
    layer([["Text Block", true, "Text Block"], ["vers", false, "Text Block"]]),
    layer([["holubica_B", true, "holubica_B.png"]], true),
    layer([["SNV BG", true, "NDI Source"]]),
    layer([]),
  ];
  expect(coveringLayers(layers)).toEqual(["L4 'Text Block'", "L6 'SNV BG'"]);
});

test("nothing above the MAX clip, or no MAX clip at all, is said as such (#272)", () => {
  expect(coveringLayers([layer([["Blank", true, "Blank"]]), layer([["Yt music", true, "SP-program-MAX"]])])).toEqual([]);
  expect(coveringLayers([layer([["Yt music", false, "SP-program-MAX"]]), layer([["Text", true, "Text Block"]])])).toEqual([
    "no connected Arena clip receives SP-program-MAX",
  ]);
  expect(coveringLayers([])).toEqual(["no connected Arena clip receives SP-program-MAX"]);
});

test("Arena's Blank generator draws nothing, so a Blank clip above the MAX clip is not named (#272)", () => {
  // SNV, 20.10.2026: L17-19 hold Arena's Blank generator, connected, and the
  // gate named them as covering the clip ("L17 'Blank', L18 'Blank', ...").
  const layers = [
    layer([["Yt music", true, "SP-program-MAX"]]),
    layer([["Blank", true, "Blank"]]),
    layer([["Blank", true, "Blank\nGenerator"]]),
    layer([["SNV BG", true, "NDI Source"]]),
  ];
  expect(coveringLayers(layers)).toEqual(["L4 'SNV BG'"]);
});

/** A take with `slips` slips + `inconsistent` contradictory boundaries. */
function slipTake(slips: number, inconsistent: number): WallFramesReport {
  const report = oneSlip();
  const uneven = unevenSlips(slips);
  report.refreshes = { ...report.refreshes!, uneven: uneven.length, uneven_boundaries: uneven, inconsistent };
  return report;
}

function unevenSlips(slips: number): { boundary: number; refreshes: number }[] {
  return Array.from({ length: slips }, (_, i) => [
    { boundary: 100 * (i + 1), refreshes: 3 },
    { boundary: 100 * (i + 1) + 1, refreshes: 1 },
  ]).flat();
}

test("four slips, or one beside a contradictory boundary, fail the sender (#285)", () => {
  expect(wallFramesFailures("wall-25", EXIT_DEFECTS, slipTake(4, 0))).not.toEqual([]);
  expect(wallFramesFailures("wall-25", EXIT_DEFECTS, slipTake(1, 1))).not.toEqual([]);
});


test.describe("refreshRateFailures", () => {
  test("the box's own measured refresh agrees with the rate the reader is told", () => {
    expect(refreshRateFailures(60, 16_666_941)).toEqual([]); // SNV, 7.11.2026
    expect(refreshRateFailures(60, 16_666_667)).toEqual([]);
  });

  test("a primary display at another rate fails by name", () => {
    expect(refreshRateFailures(60, 20_000_000)[0]).toContain("50.000 Hz");
    expect(refreshRateFailures(60, 16_806_723)[0]).toContain("59.500 Hz");
    expect(refreshRateFailures(60, 8_333_333)[0]).toContain("120.000 Hz");
  });

  test("on Arena's own frames the measured rate is judged, never the nominal one (#272)", () => {
    const nominal = 16_666_667;
    const on = (period_ns: number) => refreshRateFailures(60, nominal, { grid: "arena", period_ns });
    expect(on(16_668_611)).toEqual([]);
    expect(on(0)[0]).toContain("cannot be checked");
    expect(on(20_000_000)[0]).toContain("50.000 Hz");
    // Arena may lose refreshes, down to the rate that costs 20 a take.
    expect(on(16_707_321)).toEqual([]); // 59.854 Hz, CI 51855372808
    expect(on(16_806_000)).toEqual([]); // 59.503 Hz
    expect(on(16_807_500)[0]).toContain("59.497 Hz");
    expect(on(16_611_000)[0]).toContain("60.201 Hz"); // never faster
    const display = { grid: "display", period_ns: 0 };
    expect(refreshRateFailures(60, nominal, display)).toEqual([]);
  });

  test("a refresh SongPlayer does not measure fails too: an unchecked rate reads as judder", () => {
    for (const none of [null, undefined, 0]) {
      expect(refreshRateFailures(60, none)[0]).toContain("cannot be checked");
    }
  });
});

/** #272, 23.12.2026: the sends follow Arena's clock, which steps. */
function movedTake(clockMoves: number, slips = 0): WallFramesReport {
  const report = slips > 0 ? slipTake(slips, 0) : clean();
  report.refreshes = { ...report.refreshes!, clock_moves: clockMoves };
  return report;
}

test("a few steps of the clock the sends follow pass, alone or beside slips (#272)", () => {
  expect(MAX_CLOCK_MOVES).toBe(4);
  expect(wallFramesFailures("wall-25", EXIT_CLEAN, movedTake(4))).toEqual([]);
  expect(wallFramesFailures("wall-25", EXIT_DEFECTS, movedTake(4, 3))).toEqual([]);
});

test("sends that move again and again fail, clean verdict or not (#272)", () => {
  for (const [code, report] of [
    [EXIT_CLEAN, movedTake(5)],
    [EXIT_DEFECTS, movedTake(5, 1)],
  ] as const) {
    const failures = wallFramesFailures("wall-25", code, report);
    expect(failures.join()).toContain("moved 5 times");
  }
});

/** #272 (the owner, 26.12.2026): the slips Arena's lost refreshes make are taken
 *  off; SongPlayer keeps its three. */
test.describe("the refreshes Arena lost in a take", () => {
  /** Arena's period at 59.854 Hz, CI 51855372808. */
  const SLOW = 16_707_321;
  /** Boundaries far apart, held as `refreshes` says. */
  const lone = (...refreshes: number[]): WallFramesReport => {
    const report = oneSlip();
    report.refreshes!.uneven = refreshes.length;
    report.refreshes!.uneven_boundaries = refreshes.map((r, i) => ({
      boundary: 100 + 50 * i,
      refreshes: r,
    }));
    return report;
  };
  const verdict = (report: WallFramesReport) =>
    wallFramesFailures("wall-30", EXIT_DEFECTS, report, SLOW);
  const short = (n: number): number[] => Array(n).fill(1);

  test("each makes one lone short hold, taken off beside SongPlayer's three", () => {
    expect(arenaLostRefreshes(lone(...short(5)))).toBe(5); // wall-25, CI 51855372808
    expect(verdict(lone(...short(5)))).toEqual([]);
    expect(verdict(lone(...short(16)))).toEqual([]);
  });

  test("a long hold for a short one is no lost refresh: wall-30 of CI 51855372808 fails", () => {
    const take = lone(3, 1, 3, 1, 3, 1);
    expect(arenaLostRefreshes(take)).toBe(0);
    expect(verdict(take)).toEqual([
      "wall-30: JUDDER: 6 of 1166 judged boundaries were held the wrong number of refreshes",
    ]);
  });

  test("SongPlayer's own slips still count beside Arena's", () => {
    // Five of Arena's and one long with one short of SongPlayer's: two slips.
    expect(verdict(lone(3, ...short(6)))).toEqual([]);
    // Two pairs: four slips, one too many.
    expect(verdict(lone(3, 3, ...short(7)))).toEqual([
      "wall-30: JUDDER: 9 of 1166 judged boundaries were held the wrong number of refreshes (9 slips, 5 of them Arena's lost refreshes, at most 3 of SongPlayer's)",
    ]);
  });

  test("pairs of neighbours are SongPlayer's, however slow Arena is", () => {
    const report = oneSlip();
    report.refreshes!.uneven = 13;
    report.refreshes!.uneven_boundaries = [
      ...held(700, 701, 750, 751, 800, 801, 850, 851),
      ...short(5).map((refreshes, i) => ({ boundary: 900 + 50 * i, refreshes })),
    ];
    expect(arenaLostRefreshes(report)).toBe(5);
    expect(verdict(report)).toHaveLength(1);
  });

  test("two short holds side by side are not taken off", () => {
    const report = oneSlip();
    report.refreshes!.uneven = 8;
    report.refreshes!.uneven_boundaries = [100, 101, 200, 201, 300, 301, 400, 401].map(
      (boundary) => ({ boundary, refreshes: 1 }),
    );
    expect(arenaLostRefreshes(report)).toBe(0);
    expect(verdict(report)).toHaveLength(1);
  });

  test("on the display's grid nothing is taken off", () => {
    expect(wallFramesFailures("wall-30", EXIT_DEFECTS, lone(...short(4)))).toHaveLength(1);
  });

  test("no more than Arena's own rate over two minutes can explain", () => {
    const at = (hz: number, n: number) =>
      wallFramesFailures("wall-30", EXIT_DEFECTS, lone(...short(n)), 1e9 / hz);
    // An Arena that loses nothing explains one at most (the rounding).
    expect(at(60, 4)).toEqual([]);
    expect(at(60, 5)).toHaveLength(1);
    // 59.98 Hz: 2.4 in the 120 s of the fit, so 3 in the take.
    expect(at(59.98, 6)).toEqual([]);
    expect(at(59.98, 7)).toHaveLength(1);
  });

  test("no more than Arena's own output may hold", () => {
    const at = (n: number) =>
      wallFramesFailures("wall-30", EXIT_DEFECTS, lone(...short(n)), 1e9 / 59.5);
    expect(at(23)).toEqual([]);
    expect(at(24)).toHaveLength(1);
  });

  test("a boundary nobody could resolve may be the long one to a short", () => {
    const report = lone(...short(3));
    report.refreshes!.unresolved = 3;
    expect(arenaLostRefreshes(report)).toBe(0);
    expect(verdict(report)).toHaveLength(1);
  });

  test("a picture replaced at once was never shown: SongPlayer's", () => {
    expect(arenaLostRefreshes(lone(0, 0, 0, 0))).toBe(0);
    expect(verdict(lone(0, 0, 0, 0))).toHaveLength(1);
  });

  test("lost refreshes excuse no stall", () => {
    expect(verdict(lone(4, ...short(5)))).toHaveLength(1);
  });
});

test.describe("the window in front of the PC (#272)", () => {
  const ARENA = "Arena.exe (JUCE_1a2aa454478)";
  const TASKBAR = "explorer.exe (Shell_TrayWnd)";

  test("a failure names another window than Arena's, once", () => {
    const notes = inFrontNotes(["a stall"], [TASKBAR, ARENA, TASKBAR]);
    expect(notes).toHaveLength(1);
    expect(notes[0].split(TASKBAR)).toHaveLength(2);
    expect(notes[0]).not.toContain(ARENA);
  });

  test("with Arena in front there is nothing to say", () => {
    expect(inFrontNotes(["a stall"], [ARENA, ARENA])).toEqual([]);
  });

  test("a window that could not be read is said too", () => {
    const notes = inFrontNotes(["a stall"], ["not read: exit 1", TASKBAR]);
    expect(notes).toHaveLength(2);
    expect(notes[0]).toContain(TASKBAR);
    expect(notes[0]).not.toContain("not read");
    expect(notes[1]).toBe("the window in front of the PC is not known (not read: exit 1)");
  });

  test("it never makes a clean gate fail", () => {
    expect(inFrontNotes([], [TASKBAR])).toEqual([]);
  });
});
