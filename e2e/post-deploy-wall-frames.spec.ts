/**
 * #272 lane 2: the post-deploy WALL FRAME gate (SNV). The owner
 * (16.10.2026): "hlavne zlepsuj svoj e2e ci test ktory zlyha ked je tento
 * problem … nemalo by to prejst cez ziaden ci beh".
 *
 * Every other gate reads SongPlayer's own counters. None looked at the
 * picture Arena puts on the LED wall, so deploys went green while the wall
 * juddered. This spec plays SongPlayer's frame-ID wall clips on program
 * (the test item's `wall-30`, then `wall-25`), reads them back from Arena's
 * Spout output, the picture wall-bridge takes for the wall
 * (`scripts/wall_frames.py --spout`), and fails on ANY lost frame,
 * jump back, judder (a boundary held the wrong number of refreshes), blend
 * weight off the pacer's rule or frozen wall (`wall-frames-gate.ts`,
 * unit-tested in the mock suite). An incomplete or failed capture fails
 * too, named as such: the gate never passes without positive evidence.
 *
 * What it sees is Arena's output BEFORE wall-bridge, NVIDIA Surround and the
 * LED processor (owner, 30.10.2026, #272: the wall is off the Windows desktop
 * since 29.10., desktop duplication no longer sees it). A clean take covers
 * only its span (the judder comes in waves): it is a regression check, never
 * proof of a frame-exact path (`test-item-burn.md`).
 *
 * It needs Arena's wall clip on SongPlayer's program (`SP-program-MAX`, or
 * NDI `SP-program`): a wall showing another source fails by name. It
 * restores the program source it found, then leaves camera-box's clip as the
 * test item's remembered clip (`/start` + `/stop`, no body).
 *
 * #272, 18.12.2026: two takes per clip, never at the same time.
 * - Take 1, Arena's output: NO Spout reader. SongPlayer's own reader of
 *   Arena's sender made Arena's output about 3× more uneven (A/B/A/B/A, #272).
 *   The verdict is wall-bridge's engine: its 10 s windows of how many
 *   refreshes each Arena picture stayed (`GET <wall-bridge>/api/windows`,
 *   `wall-bridge-gate.ts`), with the budget of closed software (`ARENA_MAX_SLIPS`,
 *   the owner, #285).
 * - Take 2, the sender: `SP-program-MAX`, the picture Arena takes, read
 *   frame-exact with SongPlayer's reader, the strict gate, on the clip
 *   started again. Each take runs from 3–15 s of the 60 s clip, so neither
 *   crosses its loop seam (the new play's open hold reads as a stall).
 */

import { test, expect, APIRequestContext } from "@playwright/test";
import { spawn } from "child_process";
import * as path from "path";
import {
  ArenaLayer,
  WallFramesReport,
  arenaSlipsDue,
  coveringLayers,
  refreshRateFailures,
  wallFramesFailures,
} from "./wall-frames-gate";
import { ENGINE_TAKE_S, coversTake, engineFailures, parseWindows, takeCounts } from "./wall-bridge-gate";

/** The e2e venv's Python (numpy + SpoutGL, ci.yml "Prepare the A/V gate's own Python"). */
const PYTHON =
  process.env.SP_WALL_PYTHON ||
  process.env.SP_AVSYNC_PYTHON ||
  "C:\\ProgramData\\SongPlayer\\e2e\\avsync_venv\\Scripts\\python.exe";
/** The runner's checkout of the reader. */
const READER = path.resolve(__dirname, "..", "scripts", "wall_frames.py");
/** wall-bridge's engine on the box (#272: wall-bridge#36). */
const WALL_BRIDGE = process.env.SP_WALL_BRIDGE_URL || "http://127.0.0.1:8930";
/** SongPlayer's own sender, the picture Arena reads. */
const INPUT_SENDER = "SP-program-MAX";
/** Arena renders on the primary display's 60.000 Hz (`gpu-max.md`). */
const REFRESH_HZ = "60";
/** Seconds captured per clip: ~1200 boundaries, 4× the reader's floor. */
const TAKE_S = 40;
/** The clips, in order: one picture per boundary, then the #251 blend. */
const CLIPS: Array<{ name: string; fps: number; row: string }> = [
  { name: "wall-30", fps: 30, row: "wallclip-30" },
  { name: "wall-25", fps: 25, row: "wallclip-25" },
];

interface OnAirItem {
  playlist_id: number;
  youtube_id: string;
  position_ms: number;
}

interface ProgramRead {
  max?: { vblank_period_ns?: number | null; arena?: { grid: string; period_ns: number } };
  source: number | null;
  on_air_item: OnAirItem | null;
}

interface TestItemRead {
  imported: boolean;
  item: { playlist_id: number } | null;
  clips: Array<{ name: string; imported: boolean }>;
}

async function program(request: APIRequestContext): Promise<ProgramRead> {
  const resp = await request.get("/api/v1/program");
  expect(resp.status(), "GET /api/v1/program").toBe(200);
  return (await resp.json()) as ProgramRead;
}

async function cut(request: APIRequestContext, source: number): Promise<void> {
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
async function waitOnAir(request: APIRequestContext, row: string): Promise<void> {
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

/** How often Arena's rate is read during a sender take. */
const RATE_EVERY_MS = 5_000;

/** `running`'s result, and Arena's period read all along it (null: the sends
 *  were not on Arena's grid, it was not measured, or the read failed). */
async function withArenasPeriods(
  request: APIRequestContext,
  running: Promise<Take>,
): Promise<{ input: Take; periods: Array<number | null> }> {
  const periods: Array<number | null> = [];
  let done = false;
  const ended = running.then((input) => {
    done = true;
    return input;
  });
  while (!done) {
    try {
      const arena = (await program(request)).max?.arena;
      periods.push(arena?.grid === "arena" ? arena.period_ns : null);
    } catch (err) {
      console.log(`wall frames: Arena's rate was not read: ${err}`);
      periods.push(null);
    }
    await Promise.race([ended, new Promise((resolve) => setTimeout(resolve, RATE_EVERY_MS))]);
  }
  return { input: await ended, periods };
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

/** wall-bridge's engine windows since `since` (ms), or why there are none. */
async function engineWindows(since: number): Promise<ReturnType<typeof parseWindows>> {
  try {
    const resp = await fetch(`${WALL_BRIDGE}/api/windows?since_ms=${since}`, {
      signal: AbortSignal.timeout(5000),
    });
    if (!resp.ok) {
      return `wall-bridge answered ${resp.status}`;
    }
    return parseWindows(await resp.json());
  } catch (err) {
    return `wall-bridge did not answer at ${WALL_BRIDGE}: ${err}`;
  }
}

/** The engine windows of a take that ended at `to`, read once the window
 *  holding `to` is published (~10 s later at most), bounded at 25 s. The
 *  runner and wall-bridge share the box's clock. */
async function takeWindows(from: number, to: number): Promise<ReturnType<typeof parseWindows>> {
  const deadline = Date.now() + 25_000;
  for (;;) {
    const windows = await engineWindows(from);
    if (typeof windows !== "string" && coversTake(windows, to)) {
      return windows;
    }
    if (Date.now() >= deadline) {
      return typeof windows === "string"
        ? windows
        : `wall-bridge published no window reaching the take's end within 25 s`;
    }
    await new Promise((resolve) => setTimeout(resolve, 1000));
  }
}

/** SongPlayer's own wall report: whether a SongPlayer clip runs in Arena. */
async function songplayerClip(request: APIRequestContext): Promise<string> {
  const resp = await request.get("/api/v1/wall");
  expect(resp.status(), "GET /api/v1/wall").toBe(200);
  const wall = (await resp.json()) as { songplayer_clip?: { state?: string } };
  return wall.songplayer_clip?.state ?? "unknown";
}

/** Arena's REST (read only), the URL `post-deploy.spec.ts` reads. */
const ARENA_COMPOSITION =
  process.env.RESOLUME_REST_URL || "http://127.0.0.1:8090/api/v1/composition";

/** #272 (19.10.2026): what covers the clip when nothing was decoded, from
 *  Arena's composition (`coveringLayers`); never changes it. */
async function whatCovers(): Promise<string> {
  let failed = "";
  // One retry (CI 39345213643: the second clip's read failed with "TypeError:
  // fetch failed" a minute after the first one answered).
  for (let attempt = 1; attempt <= 2; attempt++) {
    try {
      const resp = await fetch(ARENA_COMPOSITION, { signal: AbortSignal.timeout(5000) });
      const composition = (await resp.json()) as { layers?: ArenaLayer[] };
      const above = coveringLayers(composition.layers ?? []);
      return above.length > 0 ? above.join(", ") : "none";
    } catch (err) {
      failed = `${err}`;
      await new Promise((resolve) => setTimeout(resolve, 1000));
    }
  }
  return `Arena's composition could not be read (${failed})`;
}

test.describe.configure({ mode: "serial" });

test.describe("the LED wall shows every frame, in order, on its cadence (#272)", () => {
  let startSource: number | null = null;
  let testPlaylist: number | null = null;
  let started = false;

  test.afterAll(async ({ request }) => {
    test.setTimeout(60_000);
    if (startSource !== null && testPlaylist !== null && startSource !== testPlaylist) {
      await cut(request, startSource);
    }
    if (started) {
      // Leave camera-box's clip as the one a bare `sp-test` press plays.
      await request.post("/api/v1/test-item/start", { data: {} });
      await request.post("/api/v1/test-item/stop");
    }
  });

  test("wall-30 and wall-25 read back frame-exact from Arena's wall output", async ({ request }) => {
    test.setTimeout(CLIPS.length * (2 * TAKE_S + 150) * 1000);
    const item = await request.get("/api/v1/test-item");
    expect(item.status(), "GET /api/v1/test-item").toBe(200);
    const state = (await item.json()) as TestItemRead;
    expect(state.item, "the test item playlist exists").not.toBeNull();
    testPlaylist = state.item!.playlist_id;
    for (const clip of CLIPS) {
      const listed = state.clips.find((c) => c.name === clip.name);
      expect(listed?.imported, `the wall clip ${clip.name} is imported on the box`).toBe(true);
    }
    const on = await program(request);
    startSource = on.source;

    const failures: string[] = refreshRateFailures(
      Number(REFRESH_HZ),
      on.max?.vblank_period_ns,
      on.max?.arena,
    );
    for (const clip of CLIPS) {
      const start = await request.post("/api/v1/test-item/start", { data: { clip: clip.name } });
      // The route answers 204 No Content (`api/test_item.rs::post_start`).
      expect(start.status(), `POST /api/v1/test-item/start ${clip.name}`).toBe(204);
      started = true;
      if ((await program(request)).source !== testPlaylist) {
        await cut(request, testPlaylist);
      }
      await waitOnAir(request, clip.row);
      const running = await songplayerClip(request);
      if (running !== "running") {
        failures.push(
          `${clip.name}: no SongPlayer clip runs in Arena (wall report: ${running}); Arena layers above SongPlayer's clip: ${await whatCovers()}`,
        );
      }
      // Take 1: Arena's output with no reader of ours, wall-bridge's verdict.
      // It lies in the clip's first play (from 3-15 s, 40.5 s of 60 s): a loop
      // seam's open hold would read as a picture held 4+ refreshes, a stall.
      const from = Date.now();
      await new Promise((resolve) => setTimeout(resolve, ENGINE_TAKE_S * 1000));
      const to = Date.now();
      const windows = await takeWindows(from, to);
      if (typeof windows === "string") {
        failures.push(`${clip.name} (Arena's output): ${windows}`);
      } else {
        const counts = takeCounts(windows, from, to);
        console.log(`wall frames ${clip.name} (wall-bridge engine): ${JSON.stringify(counts)}`);
        failures.push(...engineFailures(clip.name, counts));
      }
      // Take 2: SongPlayer's own sender, frame-exact, after take 1, on the
      // clip started again so it crosses no loop seam either and its
      // logged engine windows compare with take 1's.
      const again = await request.post("/api/v1/test-item/start", { data: { clip: clip.name } });
      expect(again.status(), `POST /api/v1/test-item/start ${clip.name} (take 2)`).toBe(204);
      await waitOnAir(request, clip.row);
      const onArenasClock = (await program(request)).max?.arena?.grid === "arena";
      const senderFrom = Date.now();
      const { input, periods } = await withArenasPeriods(
        request,
        take(INPUT_SENDER, clip.fps, onArenasClock),
      );
      const arenaSlips = arenaSlipsDue(periods, Number(REFRESH_HZ), TAKE_S);
      console.log(
        `wall frames ${clip.name} sender: Arena's rate ${JSON.stringify(
          periods.map((ns) => (ns ? Number((1e9 / ns).toFixed(3)) : null)),
        )} Hz, slips it makes ${arenaSlips}`,
      );
      logTake(`${clip.name} sender`, input);
      failures.push(...
        ...wallFramesFailures(`${clip.name} sender`, input.code, input.report, arenaSlips),
      );
      const senderTo = Date.now();
      const during = await takeWindows(senderFrom, senderTo);
      if (typeof during !== "string") {
        const counts = takeCounts(during, senderFrom, senderTo);
        console.log(
          `wall frames ${clip.name} sender take, Arena's output meanwhile (logged, not judged): ${JSON.stringify(counts)}`,
        );
      }
    }
    expect(failures, "Arena's wall output must show every clip frame, in order, on its cadence").toEqual(
      [],
    );
  });
});
