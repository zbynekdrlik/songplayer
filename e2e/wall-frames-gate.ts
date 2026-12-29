/**
 * The post-deploy wall frame gate's decision (#272 lane 2). The owner
 * (16.10.2026): no CI run may pass while the LED wall judders.
 *
 * `scripts/wall_frames.py` reads SongPlayer's frame-ID wall clips back from
 * the wall output as Windows composes it (dxcam), and `wall_analysis.py`
 * judges every boundary: lost, out of order, held the wrong number of
 * refreshes (judder), blended at the wrong weight, frozen. This module
 * turns its exit code and JSON report into the gate's failures. A gate
 * never passes without positive evidence: only exit 0 with the verdict
 * `clean` passes, or a take whose ONE defect is slips (the owner, #272,
 * 31.10.2026: at most `MAX_SLIPS` per 40 s take; a slip is one picture held a
 * refresh long, the next a refresh short), beside the refreshes Arena lost
 * (`arenaLostRefreshes`, 26.12.2026). An incomplete or failed capture
 * fails too, named as what it is, never as judder.
 *
 * #272, 18.12.2026: Arena's own output is judged from wall-bridge's engine
 * windows (`wall-bridge-gate.ts`), never read here: SongPlayer's reader made
 * it about 3× more uneven. This module judges SongPlayer's sender
 * `SP-program-MAX` (and any manual take).
 */

/** The reader's report fields the gate reads (`wall_analysis.analyse`). */
export interface WallFramesReport {
  verdict: "clean" | "defects" | "incomplete";
  fps: number;
  samples: number;
  decoded: number;
  boundaries: number;
  lost_frames: number;
  lost_boundaries: number;
  /** #272: where each loss is; a Spout / dxcam take adds the picture's UTC. */
  lost_boundary_list?: { boundary: number; sample: number; lost: number; utc_ms?: number | null }[];
  jumps_back: number;
  cadence_errors: number;
  frozen: boolean;
  weights: { mismatches: number };
  refreshes: {
    judged: number;
    uneven: number;
    unresolved: number;
    /** Boundaries whose timing contradicts itself: the capture's fault. */
    inconsistent?: number;
    /** #272: steps of the clock the pictures are sent on (`--moving-clock`),
     *  each over a boundary held the right number of refreshes, and the
     *  boundaries beside a late poll that were held it to the nearest one. */
    clock_moves?: number;
    /** The capture samples the uneven boundaries start at. */
    uneven_samples?: number[];
    /** Each uneven boundary's number and the fewest refreshes it surely
     *  held; absent = none listed. */
    uneven_boundaries?: { boundary: number; refreshes: number; sample?: number; utc_ms?: number | null }[];
  } | null;
  unverified: { steps: number };
  /** #272 v2: the copies of the clip's strip the reader found, their cell
   *  width (px) and the dxcam region it grabbed; null when it found none. */
  located?: { copies: number; cell_px: number; region: number[] | null } | null;
}

/** What the reader's exit codes mean (`wall_frames.py`'s module doc). */
export const EXIT_CLEAN = 0;
export const EXIT_DEFECTS = 1;
export const EXIT_USAGE = 2;
export const EXIT_INCOMPLETE = 3;
export const EXIT_NOTHING_DECODED = 4;
export const EXIT_CAPTURE_FAILED = 5;
/** The reader's own floors for a clean take (`MIN_COVERAGE`, `MIN_BOUNDARIES`). */
const MIN_COVERAGE = 0.95;
const MIN_JUDGED = 300;
/** SongPlayer's own slips a take may hold (the owner, #272, 31.10.2026). */
const MAX_SLIPS = 3;
/** #272: the steps of Arena's clock a take may show in the sends that follow
 *  it: twice the most seen in 40 s (2; resolume-snv, 23.12.2026, 9 takes). */
export const MAX_CLOCK_MOVES = 4;
/** A slip holds a picture one refresh over the clip's longest even hold on a
 *  60 Hz wall (the capture's rate on resolume-snv): wall-30 3, wall-25 and
 *  wall-24 4. More is a stall, which never passes as a slip. */
function maxSlipRefreshes(fps: number): number {
  return Math.ceil(60 / fps) + 1;
}

/** The slips the uneven boundaries make: two neighbours are one, one picture
 *  long and the next short; a lone boundary is one too, so a run counts one
 *  per two boundaries, rounded up. */
function slipCount(at: number[]): number {
  let slips = 0;
  let run = 0;
  at.forEach((n, i) => {
    run = i > 0 && n === at[i - 1] + 1 ? run + 1 : 1;
    if (run % 2 === 1) {
      slips += 1;
    }
  });
  return slips;
}

/** The refreshes a picture of the clips is held on the 60 Hz wall. */
const EVEN_HOLD = 2;
/** The most refreshes taken off: what Arena's own output may hold in a take
 *  (`ARENA_MAX_SLIPS`), its rate at `ARENA_SLOWEST`. */
const MAX_LOST = 20;
/** SongPlayer fits Arena's period over this long (`FIT_SPAN_NS`,
 *  `program_max_arena_grid.rs`), the 40 s take in it. */
const ARENA_FIT_S = 120;

/**
 * The refreshes Arena lost in a sender take (#272, the owner, 26.12.2026: taken
 * off, SongPlayer keeps `MAX_SLIPS`). The sends follow Arena's own frames and
 * the pictures come at 30 a second, so what the holds lack in all is what Arena
 * lost: each lost refresh leaves one picture a refresh short, with no long one
 * to match (an unresolved boundary may be that long one). A long and a short are SongPlayer's (CI 51855372808: wall-25 held 5
 * short, all Arena's; wall-30 held 3 long and 3 short, none Arena's). At most
 * the lone short holds: neighbours are a slip's two halves.
 */
export function arenaLostRefreshes(report: WallFramesReport): number {
  const uneven = report.refreshes?.uneven_boundaries ?? [];
  const lacking =
    uneven.reduce((sum, b) => sum + EVEN_HOLD - b.refreshes, 0) -
    (report.refreshes?.unresolved ?? 0);
  const at = new Set(uneven.map((b) => b.boundary));
  const lone = uneven.filter(
    (b) => b.refreshes === EVEN_HOLD - 1 && !at.has(b.boundary - 1) && !at.has(b.boundary + 1),
  );
  return Math.max(0, Math.min(lacking, lone.length));
}

/** What is taken off a take: `arenaLostRefreshes`, as far as Arena's own rate
 *  bears it out. `periodNs` = `max.arena.period_ns` read right after the take,
 *  from wall-bridge's record of Arena's pictures: over the fit's 120 s Arena
 *  lost at least what it lost in the take (and one for the rounding). */
function takenOff(report: WallFramesReport, periodNs: number | null): number {
  if (!periodNs) {
    return 0;
  }
  const inTheFit = Math.floor(Math.max(0, ARENA_FIT_S * (60 - 1e9 / periodNs)) + 1e-6);
  return Math.min(arenaLostRefreshes(report), inTheFit + 1, MAX_LOST);
}

/** Whether the take's only defect is at most `limit` slips, with
 *  everything a clean verdict needs besides. A boundary the capture left
 *  unresolved may be a slip, so it counts as one, unless the sender's own
 *  clock was read: then its late steps count (`lateSteps`). */
function slipsOnly(report: WallFramesReport, limit: number, lateSteps: number | null): boolean {
  const r = report.refreshes;
  const uneven = r?.uneven_boundaries ?? [];
  return (
    r !== null &&
    r.uneven + r.unresolved > 0 &&
    uneven.length === r.uneven &&
    uneven.every((b) => b.refreshes <= maxSlipRefreshes(report.fps)) &&
    slipCount(uneven.map((b) => b.boundary)) + (lateSteps ?? r.unresolved) <= limit &&
    (r.inconsistent ?? 0) === 0 &&
    r.judged >= MIN_JUDGED &&
    report.unverified.steps === 0 &&
    report.decoded >= MIN_COVERAGE * report.samples &&
    defects("", { ...report, refreshes: { ...r, uneven: 0 } }).length === 0
  );
}

/**
 * The gate's failures for one clip's take: `exitCode` and `report` (null
 * when stdout held no report). Empty = the take passed. `arenaPeriodNs`:
 * Arena's period where the sends followed its frames (null: they did not), so the
 * refreshes it lost are taken off (`takenOff`). `lateSteps`: what SongPlayer
 * counted late or dropped at its own sender in the take, for a box whose GPU
 * keeps the reader waiting (PP); null = the reader alone decides.
 */
export function wallFramesFailures(
  clip: string,
  exitCode: number | null,
  report: WallFramesReport | null,
  arenaPeriodNs: number | null = null,
  lateSteps: number | null = null,
): string[] {
  const where = `${clip}:`;
  if (exitCode === EXIT_NOTHING_DECODED) {
    return [
      `${where} no picture of the clip was read on the wall output: the wall does not show SongPlayer's program (Arena's clip on another source or disconnected, MAX off, or the clip not on program), or no whole copy of the clip's strip and its ruler is in view (the reader's stderr says which)`,
    ];
  }
  if (exitCode === EXIT_CAPTURE_FAILED) {
    return [
      `${where} the capture of the wall output failed (see the reader's stderr): no verdict, the gate cannot pass`,
    ];
  }
  if (exitCode === EXIT_USAGE) {
    return [`${where} the reader refused its arguments (exit 2)`];
  }
  if (report === null) {
    return [`${where} the reader exited ${exitCode} with no report`];
  }
  const arenaSlips = takenOff(report, arenaPeriodNs);
  const judged = exitCode === EXIT_DEFECTS && report.verdict === "defects";
  const unresolved = exitCode === EXIT_INCOMPLETE && report.verdict === "incomplete";
  if ((judged || unresolved) && slipsOnly(report, MAX_SLIPS + arenaSlips, lateSteps)) {
    return [];
  }
  const failures = defects(where, report, arenaSlips);
  if (exitCode === EXIT_DEFECTS || report.verdict === "defects") {
    if (failures.length === 0) {
      failures.push(`${where} the reader reported defects (exit 1) that no counter names`);
    }
    return failures;
  }
  if (exitCode === EXIT_INCOMPLETE || report.verdict === "incomplete") {
    const slips = slipCount((report.refreshes?.uneven_boundaries ?? []).map((b) => b.boundary));
    if (lateSteps !== null && lateSteps + slips > MAX_SLIPS) {
      return [
        `${where} ${lateSteps} late step(s) on SongPlayer's own clock beside ${slips} slip(s) read (at most ${MAX_SLIPS} in all), ${report.refreshes?.unresolved ?? 0} boundary(ies) unresolved`,
      ];
    }
    return [incomplete(where, report)];
  }
  if (exitCode !== EXIT_CLEAN || report.verdict !== "clean") {
    return [`${where} the reader exited ${exitCode} with the verdict ${report.verdict}`];
  }
  return failures;
}

/**
 * The half of SongPlayer's own clock that `lateSteps` does not count: a picture
 * whose copy the GPU finished late. `send_at_us` is when the copy was done after
 * the boundary's offer, over the last 30 s of the take. Its 99th percentile a
 * refresh or more over the median = Arena got pictures a refresh late.
 */
export function landedLateFailures(
  clip: string,
  refreshHz: number,
  max: { send_at_us_p50: number; send_at_us_p99: number },
): string[] {
  const over = max.send_at_us_p99 - max.send_at_us_p50;
  return over < 1e6 / refreshHz
    ? []
    : [
        `${clip}: a hundredth of the pictures reached Spout ${(over / 1000).toFixed(1)} ms after the usual moment, a refresh or more`,
      ];
}

/** One line per defect counter that is not zero. */
function defects(where: string, report: WallFramesReport, arenaSlips = 0): string[] {
  const out: string[] = [];
  const uneven = report.refreshes?.uneven ?? 0;
  if (uneven > 0) {
    const judged = report.refreshes?.judged ?? 0;
    const slips = slipCount((report.refreshes?.uneven_boundaries ?? []).map((b) => b.boundary));
    const limit =
      arenaSlips > 0
        ? ` (${slips} slips, ${arenaSlips} of them Arena's lost refreshes, at most ${MAX_SLIPS} of SongPlayer's)`
        : "";
    out.push(
      `${where} JUDDER: ${uneven} of ${judged} judged boundaries were held the wrong number of refreshes${limit}`,
    );
  }
  const moves = report.refreshes?.clock_moves ?? 0;
  if (moves > MAX_CLOCK_MOVES) {
    out.push(
      `${where} the sends' clock moved ${moves} times (at most ${MAX_CLOCK_MOVES}): they follow no steady clock`,
    );
  }
  if (report.jumps_back > 0) {
    out.push(`${where} ${report.jumps_back} jump(s) back: an older frame shown after a newer one`);
  }
  if (report.lost_frames > 0) {
    out.push(`${where} ${report.lost_frames} frame(s) of the clip never shown`);
  }
  if (report.lost_boundaries > 0) {
    out.push(`${where} ${report.lost_boundaries} boundary(ies) lost`);
  }
  if (report.cadence_errors > 0) {
    out.push(`${where} ${report.cadence_errors} cadence error(s): a step off the 30 fps grid`);
  }
  if (report.weights.mismatches > 0) {
    out.push(`${where} ${report.weights.mismatches} blend weight(s) off the pacer's rule`);
  }
  if (report.frozen) {
    out.push(`${where} the wall froze: fewer new pictures than half the grid's boundaries`);
  }
  if (report.boundaries === 0) {
    out.push(`${where} no boundary of the clip was read`);
  }
  return out;
}

/** Why a take could not be judged clean. */
function incomplete(where: string, report: WallFramesReport): string {
  const parts: string[] = [];
  if (report.unverified.steps > 0) {
    parts.push(`${report.unverified.steps} step(s) the capture did not see`);
  }
  if (report.samples > 0) {
    parts.push(`${report.decoded} of ${report.samples} pictures decoded`);
  }
  if (report.refreshes === null) {
    parts.push("no refresh check");
  } else {
    if (report.refreshes.unresolved > 0) {
      parts.push(`${report.refreshes.unresolved} boundary(ies) unresolved`);
    }
    if ((report.refreshes.inconsistent ?? 0) > 0) {
      parts.push(`${report.refreshes.inconsistent} boundary(ies) with contradictory timing`);
    }
    parts.push(`${report.refreshes.judged} boundaries judged`);
  }
  return `${where} the measurement is INCOMPLETE (not judder, not clean): ${parts.join(", ")}`;
}

/** A layer of Arena's composition as `GET /api/v1/composition` lists it
 *  (only the fields the gate reads; Arena's own REST, read only). */
export interface ArenaLayer {
  bypassed?: { value?: boolean };
  clips?: Array<{
    name?: { value?: string };
    connected?: { value?: string };
    video?: { description?: string } | null;
  }>;
}

/** The Spout sender Arena's wall clip receives (`SPOUT_SENDER_NAME`). */
export const MAX_SENDER = "SP-program-MAX";

/** A clip whose source is Arena's Blank generator (its description's first
 *  line), which draws nothing, so it covers nothing (#272, SNV 20.10.2026:
 *  L17-19). */
function drawsNothing(description: string | undefined): boolean {
  return (description ?? "").split("\n")[0].trim() === "Blank";
}

/**
 * Why a take decoded nothing, read from Arena's composition (#272, 19.10.2026:
 * the operator's layers left on after a service covered the clip): the
 * connected clips of every layer drawn ABOVE the highest layer whose
 * connected clip receives `SP-program-MAX` (Arena numbers layers from 1 at
 * the bottom; a higher one draws on top), as `L<n> '<clip>'`, a bypassed
 * layer left out. With no layer receiving it, that alone is the reason. The
 * gate only names them: the composition is the operator's, never cleared.
 */
export function coveringLayers(layers: ArenaLayer[]): string[] {
  const connected = (layer: ArenaLayer) =>
    (layer.clips ?? []).filter((clip) => clip.connected?.value === "Connected");
  let wall = -1;
  layers.forEach((layer, i) => {
    if (connected(layer).some((clip) => (clip.video?.description ?? "").includes(MAX_SENDER))) {
      wall = i;
    }
  });
  if (wall < 0) {
    return [`no connected Arena clip receives ${MAX_SENDER}`];
  }
  const above: string[] = [];
  layers.forEach((layer, i) => {
    if (i <= wall || layer.bypassed?.value === true) {
      return;
    }
    for (const clip of connected(layer)) {
      if (!drawsNothing(clip.video?.description)) {
        above.push(`L${i + 1} '${clip.name?.value ?? ""}'`);
      }
    }
  });
  return above;
}

/** How far the reader's rate may be from the measured one (the reader's `RATE_TOLERANCE`). */
const REFRESH_TOLERANCE = 0.0015;
/** The slowest Arena a sender take is judged on, as a share of the reader's
 *  rate: 59.5 of 60 Hz costs 20 refreshes in a 40 s take, what Arena's own
 *  output may hold (`ARENA_MAX_SLIPS`). The reader has the same floor
 *  (`MOVING_CLOCK_SLOWEST`, `scripts/wall_analysis.py`). */
const ARENA_SLOWEST = 59.5 / 60;

/**
 * The reader cannot prove its `--refresh-hz` under Spout's jitter (`rate_noise`,
 * measured), so the gate compares it with the primary display's refresh SongPlayer
 * measures (`max.vblank_period_ns` on `GET /api/v1/program`; #272: Arena's own period
 * while the sends follow its frames). A wrong rate would read as slips, inside the
 * gate's allowance. Arena itself may be slower, down to `ARENA_SLOWEST`: it loses
 * refreshes under load, and `arenaLostRefreshes` takes off what that costs.
 */
export function refreshRateFailures(
  refreshHz: number,
  vblankPeriodNs: number | null | undefined,
  arena?: { grid: string; period_ns: number },
): string[] {
  // #272: on Arena's grid `vblank_period_ns` is the grid's period, nominal
  // until it is measured: only the measured one says anything.
  const onArena = arena?.grid === "arena";
  const periodNs = onArena ? arena.period_ns : vblankPeriodNs;
  if (onArena && !periodNs) {
    return [
      `Arena's refresh is not measured (max.arena.period_ns ${periodNs}): the reader's ${refreshHz} Hz cannot be checked`,
    ];
  }
  if (!periodNs) {
    return [
      `the primary display's refresh is not measured (max.vblank_period_ns ${periodNs}): the reader's ${refreshHz} Hz cannot be checked`,
    ];
  }
  const measured = 1e9 / periodNs;
  const off = measured / refreshHz - 1;
  const slowest = onArena ? ARENA_SLOWEST - 1 : -REFRESH_TOLERANCE;
  return off > REFRESH_TOLERANCE || off < slowest
    ? [`${onArena ? "Arena" : "the primary display"} refreshes at ${measured.toFixed(3)} Hz, the reader is told ${refreshHz} Hz`]
    : [];
}

/** What a failed gate says about the window in front of the PC (#272,
 *  26.12.2026, measured twice each way: Arena lost 2-8 refreshes a minute with
 *  its own window in front, 37-49 with the taskbar). `inFront` is the line of
 *  `scripts/window_in_front.py`, one per clip. It adds to a failure and never
 *  makes one. */
export function inFrontNotes(failures: string[], inFront: string[]): string[] {
  if (failures.length === 0) {
    return [];
  }
  const seen = [...new Set(inFront.filter((w) => !/^Arena\.exe \(/i.test(w)))];
  const unread = seen.filter((w) => w.startsWith("not read"));
  const others = seen.filter((w) => !w.startsWith("not read"));
  const unknown = unread.map((w) => `the window in front of the PC is not known (${w})`);
  if (others.length === 0) {
    return unknown;
  }
  return [
    `the window in front of the PC was not Arena's but: ${others.join(", ")}; Arena loses about ten times more refreshes then: bring Arena to the front, wait a minute, run again`,
    ...unknown,
  ];
}
