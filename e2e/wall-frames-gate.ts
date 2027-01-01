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
 * refresh long, the next a refresh short). An incomplete or failed capture
 * fails too, named as what it is, never as judder.
 *
 * It judges SongPlayer's sender `SP-program-MAX`, the picture Arena takes, and
 * any manual take. No reader of ours opens Arena's own output: it made that
 * output about 3x more uneven (#272, 18.12.2026).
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

/** Whether the take's only defect is at most `limit` slips, with
 *  everything a clean verdict needs besides. A boundary the capture left
 *  unresolved may be a slip, so it counts as one, unless the sender's own
 *  clock was read: then its late steps count (`lateSteps`), and a boundary the
 *  reader timed against itself counts as a slip (songs-snv, 1.1.2027: 1 of 1201
 *  with none late), so a few pass and more fail. */
function slipsOnly(report: WallFramesReport, limit: number, lateSteps: number | null): boolean {
  const r = report.refreshes;
  const uneven = r?.uneven_boundaries ?? [];
  return (
    r !== null &&
    r.uneven + r.unresolved > 0 &&
    uneven.length === r.uneven &&
    uneven.every((b) => b.refreshes <= maxSlipRefreshes(report.fps)) &&
    slipCount(uneven.map((b) => b.boundary)) +
      (lateSteps === null ? r.unresolved : lateSteps + (r.inconsistent ?? 0)) <=
      limit &&
    (lateSteps !== null || (r.inconsistent ?? 0) === 0) &&
    r.judged >= MIN_JUDGED &&
    report.unverified.steps === 0 &&
    report.decoded >= MIN_COVERAGE * report.samples &&
    defects("", { ...report, refreshes: { ...r, uneven: 0 } }).length === 0
  );
}

/**
 * The gate's failures for one clip's take: `exitCode` and `report` (null
 * when stdout held no report). Empty = the take passed. `lateSteps`: what SongPlayer
 * counted late or dropped at its own sender in the take, for a box whose GPU
 * keeps the reader waiting (PP); null = the reader alone decides.
 */
export function wallFramesFailures(
  clip: string,
  exitCode: number | null,
  report: WallFramesReport | null,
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
  const judged = exitCode === EXIT_DEFECTS && report.verdict === "defects";
  const unresolved = exitCode === EXIT_INCOMPLETE && report.verdict === "incomplete";
  if ((judged || unresolved) && slipsOnly(report, MAX_SLIPS, lateSteps)) {
    return [];
  }
  const failures = defects(where, report);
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
function defects(where: string, report: WallFramesReport): string[] {
  const out: string[] = [];
  const uneven = report.refreshes?.uneven ?? 0;
  if (uneven > 0) {
    const judged = report.refreshes?.judged ?? 0;
    out.push(
      `${where} JUDDER: ${uneven} of ${judged} judged boundaries were held the wrong number of refreshes`,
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
