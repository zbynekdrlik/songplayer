/**
 * #272: one take of SongPlayer's own sender, `SP-program-MAX`, read frame by
 * frame while a wall clip plays on program. Shared by the wall frame gates of
 * SNV (`post-deploy-wall-frames.spec.ts`, its take 2) and PP
 * (`post-deploy-pp-wall.spec.ts`).
 */

import { expect, APIRequestContext } from "@playwright/test";
import { spawn } from "child_process";
import * as path from "path";
import { WallFramesReport, landedLateFailures, wallFramesFailures } from "./wall-frames-gate";

/** The e2e venv's Python (numpy + SpoutGL, ci.yml "Prepare the A/V gate's own Python"). */
export const PYTHON =
  process.env.SP_WALL_PYTHON ||
  process.env.SP_AVSYNC_PYTHON ||
  "C:\\ProgramData\\SongPlayer\\e2e\\avsync_venv\\Scripts\\python.exe";
/** The runner's checkout of the reader. */
const READER = path.resolve(__dirname, "..", "scripts", "wall_frames.py");
/** SongPlayer's own sender, the picture Arena reads. */
const INPUT_SENDER = "SP-program-MAX";
/** The primary display's 60.000 Hz, Arena's own rate too when it loses no
 *  refresh (`gpu-max.md`). */
export const REFRESH_HZ = "60";
/** Seconds captured per clip: ~1200 boundaries, 4× the reader's floor. */
export const TAKE_S = 40;
/** The clips, in order: one picture per boundary, then the #251 blend. */
export const CLIPS: Array<{ name: string; fps: number; row: string }> = [
  { name: "wall-30", fps: 30, row: "wallclip-30" },
  { name: "wall-25", fps: 25, row: "wallclip-25" },
];

export interface OnAirItem {
  playlist_id: number;
  youtube_id: string;
  position_ms: number;
}

export interface ProgramRead {
  max?: {
    vblank_period_ns?: number | null;
    arena?: { grid: string; period_ns: number };
    send_late: number;
    coalesced: number;
    send_at_us_p50: number;
    send_at_us_p99: number;
  };
  source: number | null;
  on_air_item: OnAirItem | null;
}

interface TestItemRead {
  imported: boolean;
  item: { playlist_id: number } | null;
  clips: Array<{ name: string; imported: boolean }>;
}

export async function program(request: APIRequestContext): Promise<ProgramRead> {
  const resp = await request.get("/api/v1/program");
  expect(resp.status(), "GET /api/v1/program").toBe(200);
  return (await resp.json()) as ProgramRead;
}

export async function cut(request: APIRequestContext, source: number): Promise<void> {
  const resp = await request.post("/api/v1/program/cut", { data: { source } });
  expect(resp.status(), `POST /api/v1/program/cut ${source}: ${await resp.text()}`).toBe(200);
}

/** A take starts once its clip has played this long (its open settled)... */
const TAKE_FROM_MS = 3_000;
/** ...and no later than this: a 40 s take from 15 s ends before the 60 s
 *  clip's loop seam, whose open hold would read as a stall (#272). */
const TAKE_UNTIL_MS = 15_000;

/** Wait until `row` is on program at a position in [TAKE_FROM_MS,
 *  TAKE_UNTIL_MS), so the take that follows never crosses the loop seam;
 *  bounded. */
export async function waitOnAir(request: APIRequestContext, row: string): Promise<void> {
  const deadline = Date.now() + 25_000;
  let last = "";
  while (Date.now() < deadline) {
    const item = (await program(request)).on_air_item;
    last = item ? `${item.youtube_id} at ${item.position_ms} ms` : "nothing";
    if (
      item &&
      item.youtube_id === row &&
      item.position_ms >= TAKE_FROM_MS &&
      item.position_ms < TAKE_UNTIL_MS
    ) {
      return;
    }
    await new Promise((r) => setTimeout(r, 500));
  }
  throw new Error(`the clip ${row} did not play on program within 25 s (on air: ${last})`);
}

interface Take {
  code: number | null;
  report: WallFramesReport | null;
  stderr: string;
}

/** One Spout take of `sender` on `fps`'s clip, so two can read the same span. */
function take(sender: string, fps: number, onArenasClock: boolean): Promise<Take> {
  const args = [
    READER,
    "--fps",
    String(fps),
    "--spout",
    sender,
    "--refresh-hz",
    REFRESH_HZ,
    "--seconds",
    String(TAKE_S),
    ...(onArenasClock ? ["--moving-clock"] : []),
  ];
  return new Promise((resolve) => {
    const child = spawn(PYTHON, args, {
      cwd: path.dirname(READER),
      timeout: (TAKE_S + 90) * 1000,
      windowsHide: true,
    });
    let stdout = "";
    let stderr = "";
    child.stdout.on("data", (d) => (stdout += d));
    child.stderr.on("data", (d) => (stderr += d));
    child.on("error", (err) => (stderr += `${err}`));
    child.on("close", (code) => {
      let report: WallFramesReport | null = null;
      try {
        report = JSON.parse(stdout) as WallFramesReport;
      } catch {
        report = null;
      }
      resolve({ code, report, stderr });
    });
  });
}

/** The one log line of a take. */
function logTake(label: string, result: Take): void {
  const r = result.report;
  console.log(
    `wall frames ${label}: exit ${result.code}, verdict ${r?.verdict ?? "-"}, ` +
      `boundaries ${r?.boundaries ?? "-"}, judged ${r?.refreshes?.judged ?? "-"}, ` +
      `uneven ${r?.refreshes?.uneven ?? "-"} ${JSON.stringify(r?.refreshes?.uneven_boundaries ?? [])}, ` +
      `unresolved ${r?.refreshes?.unresolved ?? "-"}, inconsistent ${r?.refreshes?.inconsistent ?? "-"}, ` +
      `clock moves ${r?.refreshes?.clock_moves ?? "-"}, ` +
      `unverified steps ${r?.unverified?.steps ?? "-"}, ` +
      `jumps back ${r?.jumps_back ?? "-"}, ` +
      `lost ${r?.lost_frames ?? "-"}, lost boundaries ${r?.lost_boundaries ?? "-"} ` +
      `${JSON.stringify(r?.lost_boundary_list ?? [])}, decoded ${r?.decoded ?? "-"}/${r?.samples ?? "-"}, ` +
      `located ${JSON.stringify(r?.located ?? null)}`,
  );
  if (result.stderr.trim()) {
    console.log(`wall frames ${label} stderr: ${result.stderr.trim().slice(0, 2000)}`);
  }
}

/** The test item's playlist, once every clip of `CLIPS` is imported. */
export async function wallClipPlaylist(request: APIRequestContext): Promise<number> {
  const item = await request.get("/api/v1/test-item");
  expect(item.status(), "GET /api/v1/test-item").toBe(200);
  const state = (await item.json()) as TestItemRead;
  expect(state.item, "the test item playlist exists").not.toBeNull();
  for (const clip of CLIPS) {
    const listed = state.clips.find((c) => c.name === clip.name);
    expect(listed?.imported, `the wall clip ${clip.name} is imported on the box`).toBe(true);
  }
  return state.item!.playlist_id;
}

/** Start `clip` from its beginning and put it on program. */
export async function startClip(
  request: APIRequestContext,
  clip: { name: string; row: string },
  playlist: number,
): Promise<void> {
  const start = await request.post("/api/v1/test-item/start", { data: { clip: clip.name } });
  // The route answers 204 No Content (`api/test_item.rs::post_start`).
  expect(start.status(), `POST /api/v1/test-item/start ${clip.name}`).toBe(204);
  if ((await program(request)).source !== playlist) {
    await cut(request, playlist);
  }
  await waitOnAir(request, clip.row);
}

/** Put the program back to `source`, and leave camera-box's clip as the one a
 *  bare `sp-test` press plays. */
export async function restoreProgram(
  request: APIRequestContext,
  source: number | null,
  playlist: number | null,
): Promise<void> {
  if (source !== null && playlist !== null && source !== playlist) {
    await cut(request, source);
  }
  await request.post("/api/v1/test-item/start", { data: {} });
  await request.post("/api/v1/test-item/stop");
}

/** SongPlayer's own count of pictures it sent late or not at all. */
function lateSteps(read: ProgramRead): number {
  expect(read.max, "GET /api/v1/program reports max").toBeTruthy();
  return read.max!.send_late + read.max!.coalesced;
}

/** One frame-exact take of SongPlayer's sender on the clip now playing:
 *  its failures, and its span in ms. `ownClock`: SongPlayer's own count of late
 *  sends decides the boundaries the reader leaves open, however many (PP: its
 *  GPU keeps the reader's read-back waiting up to 22 ms, #272, 29.12.2026). */
export async function senderTake(
  request: APIRequestContext,
  clip: { name: string; fps: number },
  ownClock = false,
): Promise<{ failures: string[]; from: number; to: number }> {
  const before = await program(request);
  const onArenasClock = before.max?.arena?.grid === "arena";
  const from = Date.now();
  const input = await take(INPUT_SENDER, clip.fps, onArenasClock);
  const after = await program(request);
  const arena = after.max?.arena;
  const late = ownClock ? lateSteps(after) - lateSteps(before) : null;
  const arenaPeriodNs = onArenasClock && arena?.grid === "arena" ? arena.period_ns : null;
  console.log(`wall frames ${clip.name} sender: Arena's period ${arenaPeriodNs} ns, late or dropped at the sender ${late}`);
  logTake(`${clip.name} sender`, input);
  const failures = wallFramesFailures(
    `${clip.name} sender`,
    input.code,
    input.report,
    arenaPeriodNs,
    late,
  );
  if (ownClock) {
    failures.push(...landedLateFailures(`${clip.name} sender`, Number(REFRESH_HZ), after.max!));
  }
  return { failures, from, to: Date.now() };
}
