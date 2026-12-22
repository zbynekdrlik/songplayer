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
  detail: string;
}

const EXPECTED_EXIT: Record<string, number> = { clean: 0, faults: 1, failed: 2 };
const COUNTS = ["missing", "short", "doubled", "out_of_order", "off_grid"] as const;

type Side = Partial<Record<(typeof COUNTS)[number], number>>;

function counts(name: string, side: Side | undefined): string {
  const found = COUNTS.filter((c) => (side?.[c] ?? 0) > 0).map((c) => `${side![c]} ${c}`);
  return found.length > 0 ? `${name}: ${found.join(", ")}` : "";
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
    receiver?: { video_dropped?: number; audio_dropped?: number };
    faults?: Array<{ t_s: number; side: string; kind: string }>;
  };
  try {
    report = JSON.parse(stdout);
  } catch {
    return { status: "failed", detail: `the recorder printed no report (exit ${code})` };
  }
  const status = report.status ?? "";
  if (!Object.prototype.hasOwnProperty.call(EXPECTED_EXIT, status) || EXPECTED_EXIT[status] !== code) {
    return { status: "failed", detail: `the recorder's status "${status}" disagrees with exit ${code}` };
  }
  if (status === "failed") {
    return { status: "failed", detail: `the recorder failed: ${report.reason}` };
  }
  if (report.off_subnet !== DANTE_SUBNET || !(report.endpoint_reads! > 0)) {
    return { status: "failed", detail: `the recorder did not watch ${DANTE_SUBNET} for NDI` };
  }
  if (status === "clean") return { status: "clean", detail: "every stamp in place" };
  const sides = [counts("picture", report.picture), counts("sound", report.sound)];
  const { video_dropped = 0, audio_dropped = 0 } = report.receiver ?? {};
  const first = report.faults?.[0];
  return {
    status: "faults",
    detail:
      `SP-program's stamps: ${sides.filter((s) => s !== "").join("; ")}` +
      (first ? `; first ${first.side} ${first.kind} at ${first.t_s.toFixed(3)} s` : "") +
      `; the recorder's own receiver dropped ${video_dropped} pictures, ${audio_dropped} sound blocks`,
  };
}

/**
 * The take's verdict. A stamp fault fails it whatever the analysis says, and
 * is never retaken: it is a fault of the output, as a dropout is.
 * `analysis` is null when the song changed, so there was nothing to compare.
 */
export function takeVerdict(recorder: RecorderRun, analysis: AvSyncRun | null): AvSyncRun | null {
  if (recorder.status === "clean") return analysis;
  return {
    status: "fail",
    detail: `FAIL: ${recorder.detail}` + (analysis ? ` (analysis: ${analysis.detail})` : ""),
    retakeable: false,
  };
}
