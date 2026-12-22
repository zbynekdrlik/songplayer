/**
 * The A/V gate's recorder of NDI `SP-program` (#415): `sp_program_recorder`
 * (`crates/sp-recorder`), started once a take. Pure decisions, unit-tested in
 * the ubuntu mock suite (`av-sync-recorder.spec.ts`); the gate
 * (`post-deploy-av-sync.spec.ts`) spawns the process.
 */

import type { AvSyncRun } from "./av-sync-gate";
import { discoverableProblem, discoverableState } from "./ndi-health-gate";

/** The Dante network at SNV. NDI must never appear on it: the recorder
 *  refuses to connect there and reads its own endpoints while it runs. */
export const DANTE_SUBNET = "10.77.7.0/24";

/** What the gate reads of `GET /api/v1/program`. */
export interface ProgramView {
  source: number | null;
  health: { connections: number };
  ndi?: {
    discoverable?: { state: string; expected?: string | null; address?: string | null } | null;
  } | null;
}

export interface RecorderTarget {
  /** `"RESOLUME-SNV (SP-program)"`. */
  source: string;
  /** `"10.77.9.201:5961"`. */
  url: string;
}

/** Where SongPlayer's own check lists `SP-program`; throws naming why it is
 *  not listed. The recorder never searches the network itself. */
export function recorderTarget(program: ProgramView): RecorderTarget {
  const problem = discoverableProblem(discoverableState(program));
  if (problem !== null) throw new Error(`A/V gate: no address to record from — ${problem}`);
  const { expected, address } = program.ndi!.discoverable!;
  if (!expected || !address) {
    throw new Error("A/V gate: SP-program is discoverable, but its name or address is missing");
  }
  return { source: expected, url: address };
}

export function recorderArgs(
  target: RecorderTarget,
  out: string,
  seconds: number,
  maxSeconds: number,
): string[] {
  return [
    ["--source", target.source],
    ["--url", target.url],
    ["--seconds", String(seconds)],
    ["--max-seconds", String(maxSeconds)],
    ["--off-subnet", DANTE_SUBNET],
    ["--out", out],
  ].flat();
}

export interface RecorderRun {
  /** `clean`: every slot whole. `faults`: recorded, but a stamp is missing,
   *  short, doubled, out of order or off the grid. `failed`: no recording. */
  status: "clean" | "faults" | "failed";
  /** Of `faults`: what explains every one of them without a fault of the
   *  output. Null when any is left unexplained. */
  excuse: string | null;
  detail: string;
}

const EXPECTED_EXIT: Record<string, number> = { clean: 0, faults: 1, failed: 2 };
const COUNTS = ["missing", "short", "doubled", "out_of_order", "off_grid"] as const;

type Side = Partial<Record<(typeof COUNTS)[number], number>>;

function counts(name: string, side: Side | undefined): string {
  const found = COUNTS.filter((c) => (side?.[c] ?? 0) > 0).map((c) => `${side![c]} ${c}`);
  return found.length > 0 ? `${name}: ${found.join(", ")}` : "";
}

interface Receiver {
  video_dropped?: number;
  audio_dropped?: number;
  queue_dropped?: number;
}

/**
 * Two things leave stamp faults in a take that the output did not make:
 * - the recorder lost frames itself (its NDI receiver, or its downscale's
 *   queue). They can only be missing, and on one side at most as many as were
 *   lost there;
 * - the fleet's clock stepped, so both sides' stamps jumped alike. The
 *   recorder tells that from boundaries that were never sent by the arrivals
 *   (`crates/sp-recorder/src/clock.rs`) and counts what the step leaves.
 */
function excuseOf(
  steps: Array<{ t_s: number; ms: number }>,
  left: { picture_missing: number; sound_missing: number; other: number } | undefined,
  { video_dropped = 0, audio_dropped = 0, queue_dropped = 0 }: Receiver,
): string | null {
  if (left === undefined || left.other > 0) return null;
  if (left.picture_missing > video_dropped + queue_dropped) return null;
  if (left.sound_missing > audio_dropped) return null;
  const causes = steps.map(
    ({ t_s, ms }) =>
      `the fleet's clock stepped by ${ms > 0 ? "+" : ""}${ms.toFixed(1)} ms at ${t_s.toFixed(3)} s ` +
      "(picture and sound jumped alike)",
  );
  if (left.picture_missing + left.sound_missing > 0) causes.push("the recorder lost frames itself");
  return causes.length > 0 ? causes.join("; ") : null;
}

/**
 * One recorder run from its stdout JSON AND its exit code, which must agree.
 * A recording that does not say it watched the Dante subnet is refused too:
 * the proof is part of the take.
 */
export function classifyRecorderRun(code: number | null, stdout: string): RecorderRun {
  let report: {
    status?: string;
    reason?: string | null;
    off_subnet?: string | null;
    endpoint_reads?: number;
    picture?: Side;
    sound?: Side;
    receiver?: Receiver;
    clock_steps?: Array<{ t_s: number; ms: number }>;
    left?: { picture_missing: number; sound_missing: number; other: number };
    faults?: Array<{ t_s: number; side: string; kind: string }>;
  };
  const failed = (detail: string): RecorderRun => ({ status: "failed", excuse: null, detail });
  try {
    report = JSON.parse(stdout);
  } catch {
    return failed(`the recorder printed no report (exit ${code})`);
  }
  const status = report.status ?? "";
  if (!Object.prototype.hasOwnProperty.call(EXPECTED_EXIT, status) || EXPECTED_EXIT[status] !== code) {
    return failed(`the recorder's status "${status}" disagrees with exit ${code}`);
  }
  if (status === "failed") {
    return failed(`the recorder failed: ${report.reason}`);
  }
  if (report.off_subnet !== DANTE_SUBNET || !(report.endpoint_reads! > 0)) {
    return failed(`the recorder did not watch ${DANTE_SUBNET} for NDI`);
  }
  if (status === "clean") return { status: "clean", excuse: null, detail: "every stamp in place" };
  const sides = [counts("picture", report.picture), counts("sound", report.sound)];
  const receiver = report.receiver ?? {};
  const { video_dropped = 0, audio_dropped = 0, queue_dropped = 0 } = receiver;
  const first = report.faults?.[0];
  return {
    status: "faults",
    excuse: excuseOf(report.clock_steps ?? [], report.left, receiver),
    detail:
      `SP-program's stamps: ${sides.filter((s) => s !== "").join("; ")}` +
      (first ? `; first ${first.side} ${first.kind} at ${first.t_s.toFixed(3)} s` : "") +
      `; the recorder's own receiver dropped ${video_dropped} pictures, ${audio_dropped} sound blocks, its downscale lost ${queue_dropped} pictures`,
  };
}

/**
 * The take's verdict. A stamp fault fails it whatever the analysis says, and
 * is never retaken: it is a fault of the output, as a dropout is. When every
 * one of them has an `excuse`, the take measured nothing: it is taken again,
 * and the last one still fails the gate.
 * `analysis` is null when the song changed, so there was nothing to compare.
 */
export function takeVerdict(recorder: RecorderRun, analysis: AvSyncRun | null): AvSyncRun | null {
  if (recorder.status === "clean") return analysis;
  if (recorder.excuse !== null) {
    return {
      status: "cannot_measure",
      detail:
        `CANNOT MEASURE (a gate failure, never a skip): ${recorder.excuse}; ${recorder.detail}`,
      retakeable: true,
    };
  }
  return {
    status: "fail",
    detail: `FAIL: ${recorder.detail}` + (analysis ? ` (analysis: ${analysis.detail})` : ""),
    retakeable: false,
  };
}
