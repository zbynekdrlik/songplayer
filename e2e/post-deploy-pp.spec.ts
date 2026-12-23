/**
 * #229: the post-deploy subset at the PP site (resolume-pp), run by
 * .github/workflows/deploy-pp.yml after every main release
 * (post-deploy-pp.config.ts):
 *  - the dashboard shows the deployed version, with a clean console;
 *  - PP calls no paid AI (#229 item C, the owner's ruling): `paid_ai_enabled`
 *    is off on the status (in PP's DB, which no deploy writes: the main
 *    session set it), and the health bar says "Platené AI: vypnuté" next to
 *    the node's name;
 *  - PP keeps its own identity (`node_name` `pp`, in PP's DB, which no
 *    deploy writes) and reads its peer `snv` through Cloudflare with a
 *    service token (`peer-probe-gate.ts::peerSetupFailures`);
 *  - PP reads SNV's catalog live through Cloudflare
 *    (`POST /api/v1/exchange/probe`, `probeFailures`);
 *  - PP transfers SNV's smallest file artifact through Cloudflare with its
 *    own client and reads back its byte count and sha256
 *    (`POST /api/v1/exchange/probe/transfer`, `transferFailures`);
 *  - a playlist cut through SongPlayer's API (`POST /api/v1/program/cut`,
 *    the path Companion's module takes, #410) plays on SongPlayer's program;
 *  - a manual scene set on cg OBS, then a cut to "OBS manuál" (source -1),
 *    as Companion's manual keys do, reaches the program as "OBS manuál".
 * SP-program-MAX is gated by post-deploy-max.spec.ts in the same run. The A/V
 * gate comes later, once PP records.
 *
 * The scenes come from `pp-scenes.ts` (the playlist scene from SongPlayer's
 * own catalog; the manual scene = the repo variable PP_MANUAL_SCENE when cg
 * OBS has it, else cg OBS's own program scene when it is a manual one, else
 * the first manual scene in cg OBS's list, logged with why). `afterAll` puts SP-program back on its
 * start source with a cut (it never touches cg OBS) only while the program is
 * still the gate's own last cut (`programRestoreTarget`), and cg OBS back on
 * its own scene, on cg OBS, only when the gate moved it and it is still there
 * (`cgRestoreTarget`): an operator's switch meanwhile is kept. The tests are
 * not serial: a missing Cloudflare token must not hide the playback
 * results.
 */
import {
  test,
  expect,
  request as apiRequest,
  type APIRequestContext,
  type APIResponse,
} from "@playwright/test";
import { healthRow } from "./box-api";
import {
  discoverableProblem,
  discoverableState,
  type ProgramReceiverView,
} from "./ndi-health-gate";
import { ObsDriver } from "./obs-driver";
import { OBS_MANUAL, PROGRAM_INPUT_ID, cutFailure, type ProgramView } from "./program-cut";
import {
  fxPushFailures,
  type FxPushView,
  peerSetupFailures,
  probeFailures,
  transferFailures,
  type ExchangeStatusView,
  type ProbeResult,
  type TransferProbe,
} from "./peer-probe-gate";
import {
  cgRestoreTarget,
  lostCutLanded,
  pickManualScene,
  pickPlaylistScene,
  playlistNames,
  programRestoreTarget,
  type GateCut,
  type ProgramMark,
} from "./pp-scenes";
import { readEngineActiveScene, type PlaylistRow } from "./program-state";

const SONGPLAYER_URL = process.env.SONGPLAYER_URL || "http://localhost:8920";
const OBS_WS_URL = process.env.OBS_WS_URL || "ws://localhost:4455";
const EXPECTED_VERSION = (process.env.SP_EXPECTED_VERSION || "").trim();
const MANUAL_SCENE = (process.env.PP_MANUAL_SCENE || "").trim();
const NODE = "pp";
const PEER = "snv";
const PEER_HOST = "sp.newlevel.media";

/** A bounded read that never throws (`expect.poll` aborts on a throw). */
async function getJson<T>(request: APIRequestContext, url: string): Promise<T | null> {
  try {
    const resp = await request.get(url, { timeout: 10_000 });
    return resp.ok() ? ((await resp.json()) as T) : null;
  } catch {
    return null;
  }
}

async function readPlaylists(request: APIRequestContext): Promise<PlaylistRow[]> {
  const resp = await request.get("/api/v1/playlists");
  expect(resp.status(), "GET /api/v1/playlists").toBe(200);
  return (await resp.json()) as PlaylistRow[];
}

/** A playlist's playable videos: downloaded and normalized (the rows of a
 *  synced but not yet downloaded song are listed too). */
async function playableCount(request: APIRequestContext, pid: number): Promise<number> {
  const resp = await request.get(`/api/v1/playlists/${pid}/videos`);
  expect(resp.status(), `GET /api/v1/playlists/${pid}/videos`).toBe(200);
  const videos = (await resp.json()) as { normalized: boolean }[];
  return videos.filter((v) => v.normalized).length;
}


test.describe("PP post-deploy (#229)", () => {
  test("the dashboard shows the deployed version", async ({ page, request }) => {
    const consoleMessages: string[] = [];
    page.on("console", (msg) => {
      // Chromium's benign SRI warning on the preloaded WASM bundle
      // (crbug.com/981419), filtered by every other dashboard spec.
      if (/integrity.*attribute.*ignored/i.test(msg.text())) return;
      if (msg.type() === "error" || msg.type() === "warning") {
        consoleMessages.push(`[${msg.type()}] ${msg.text()}`);
      }
    });
    expect(EXPECTED_VERSION, "deploy-pp.yml sets SP_EXPECTED_VERSION").not.toBe("");
    const status = await getJson<{ version: string }>(request, "/api/v1/status");
    expect(status?.version, "GET /api/v1/status → version").toBe(EXPECTED_VERSION);
    await page.goto("/");
    await expect(page.locator('[data-testid="version"]')).toHaveText(`v${EXPECTED_VERSION}`, {
      timeout: 30_000,
    });
    expect(consoleMessages, "a clean browser console").toEqual([]);
  });

  test("PP calls no paid AI: the switch is off and the dashboard says so (#229 item C)", async ({
    page,
    request,
  }) => {
    const consoleMessages: string[] = [];
    page.on("console", (msg) => {
      if (/integrity.*attribute.*ignored/i.test(msg.text())) return;
      if (msg.type() === "error" || msg.type() === "warning") {
        consoleMessages.push(`[${msg.type()}] ${msg.text()}`);
      }
    });
    const status = await getJson<{ paid_ai_enabled: boolean; paid_ai_held: string[] }>(
      request,
      "/api/v1/status",
    );
    console.log(
      `[#229 pp] paid AI: ${JSON.stringify({ enabled: status?.paid_ai_enabled, held: status?.paid_ai_held })}`,
    );
    expect(status?.paid_ai_enabled, "GET /api/v1/status → paid_ai_enabled (off at PP)").toBe(
      false,
    );
    await page.goto("/");
    await expect(page.locator('[data-testid="health-paid-ai"]')).toHaveText(
      "Platené AI: vypnuté",
      { timeout: 30_000 },
    );
    await expect(page.locator('[data-testid="health-node"]')).toHaveText(`Uzol: ${NODE}`);
    expect(consoleMessages, "a clean browser console").toEqual([]);
  });

  // #317: PP's card (a notebook RTX 3070 Ti) was never measured, so the
  // switch is off there and nothing is judged: the block is only logged,
  // the measurement's starting point for its next power-on.
  test("PP logs its GPU clocks, which it does not hold (#317)", async ({ request }) => {
    const status = await getJson<{ gpu_clocks?: unknown }>(request, "/api/v1/status");
    expect(status, "GET /api/v1/status").not.toBeNull();
    console.log(`[#317 pp] gpu clocks: ${JSON.stringify(status?.gpu_clocks ?? null)}`);
  });

  test("PP keeps its own identity and reads snv through Cloudflare with a token", async ({
    request,
  }) => {
    const s = await getJson<ExchangeStatusView>(request, "/api/v1/exchange/status");
    expect(s, "GET /api/v1/exchange/status").not.toBeNull();
    // The status names no key and no Cloudflare secret (`peer::lan`).
    console.log(`[#229 pp] exchange: ${JSON.stringify(s)}`);
    expect(peerSetupFailures(s!, NODE, PEER, PEER_HOST)).toEqual([]);
  });

  // #305 item 3: PP is where SP-program lost its advertisement (11.11.2026).
  // The server's long-lived NDI finder must list it (the first verdict comes
  // within ~30 s of the restart), and #357 never at a Dante address. A
  // bounded loop, not `expect.poll`, so the failure names why.
  test("SP-program is discoverable on the network (#305)", async ({ request }) => {
    const deadline = Date.now() + 60_000;
    let state = "missing";
    for (;;) {
      state = discoverableState(await getJson<ProgramReceiverView>(request, "/api/v1/program"));
      if (state === "discoverable" || Date.now() > deadline) break;
      await new Promise((r) => setTimeout(r, 2000));
    }
    expect(
      state,
      `ndi.discoverable.state on GET /api/v1/program: ${discoverableProblem(state) ?? state}`,
    ).toBe("discoverable");
  });

  test("PP reads SNV's catalog live through Cloudflare", async ({ request }) => {
    const resp = await request.post("/api/v1/exchange/probe", { timeout: 60_000 });
    const body = await resp.text();
    expect(resp.status(), `POST /api/v1/exchange/probe: ${body}`).toBe(200);
    const results = JSON.parse(body) as ProbeResult[];
    console.log(`[#229 pp] probe: ${body}`);
    expect(probeFailures(results, PEER, PEER_HOST)).toEqual([]);
  });

  test("PP pushes its playlist sound to SNV through Cloudflare (#355)", async ({ request }) => {
    // PP pushes its playlists' volume + EQ 30 s after its start, then every
    // 10 min, a failure again after 60 s (`peer::playlist_fx_push`); SNV
    // keeps it as profile `pp` for a joint event. The gate reads the status
    // for up to 150 s (the first push and one retry) until a push was taken,
    // or SNV answered paused / held (no push can land then: a failure), then
    // judges the last one it read.
    test.setTimeout(180_000);
    let push: FxPushView | null = null;
    const deadline = Date.now() + 150_000;
    while (Date.now() < deadline) {
      try {
        const s = await (await request.get("/api/v1/status", { timeout: 10_000 })).json();
        push = (s.audio_fx_profile?.push ?? null) as FxPushView | null;
      } catch {
        // a restart in progress: read again
      }
      if (push?.ok || push?.paused) break;
      await new Promise((resolve) => setTimeout(resolve, 2_000));
    }
    console.log(`[#355 pp] playlist sound push: ${JSON.stringify(push)}`);
    expect(fxPushFailures(push, PEER)).toEqual([]);
  });

  test("PP transfers a real artifact from SNV through Cloudflare", async ({ request }) => {
    // PP's client fetches SNV's smallest file artifact (≤ 64 MiB) into a temp
    // dir outside its cache. It does not wait for the per-peer transfer slot
    // (the workers' transfers queue there), so only that one file's transfer
    // through Cloudflare counts against this bound.
    test.setTimeout(360_000);
    const resp = await request.post("/api/v1/exchange/probe/transfer", { timeout: 330_000 });
    const body = await resp.text();
    expect(resp.status(), `POST /api/v1/exchange/probe/transfer: ${body}`).toBe(200);
    const results = JSON.parse(body) as TransferProbe[];
    console.log(`[#229 pp] transfer probe: ${body}`);
    expect(transferFailures(results, PEER, PEER_HOST)).toEqual([]);
  });
});

test.describe("PP's program through SongPlayer's cut API (#229, #410)", () => {
  let cg: ObsDriver | null = null;
  /** SP-program's source before the tests (`GET /api/v1/program` →
   *  `source`; null: nothing was on it, so there is nothing to put back). */
  let startSource: number | null = null;
  /** Every cut the gate sent, in order: afterAll may undo them. */
  const cuts: GateCut[] = [];
  /** The manual check moved cg OBS (from → to): afterAll may put it back. */
  let cgMoved: { from: string; to: string } | null = null;

  /** The program's source and cut boundary now; `null` when unreadable. */
  async function programMark(request: APIRequestContext): Promise<ProgramMark | null> {
    const p = await getJson<ProgramView>(request, "/api/v1/program");
    return p === null ? null : { source: p.source, cut_boundary_100ns: p.cut_boundary_100ns };
  }

  /** Cut SP-program to `source` (`POST /api/v1/program/cut`), recorded
   *  first: a cut that fails half-way is still weighed by the restore. A
   *  POST that throws (a timeout, a reset) may still have been applied: the
   *  program is read back (`lostCutLanded`), so the restore still puts a
   *  cut the gate lost the answer of back. */
  async function cut(request: APIRequestContext, source: number): Promise<void> {
    const sent: GateCut = { source, landed: null };
    cuts.push(sent);
    const before = await programMark(request);
    let resp: APIResponse;
    try {
      resp = await request.post("/api/v1/program/cut", { data: { source }, timeout: 10_000 });
    } catch (e) {
      sent.landed = lostCutLanded(source, before, await programMark(request));
      throw e;
    }
    const body = await resp.text();
    const failure = cutFailure(source, resp.status(), body);
    if (failure !== null) throw new Error(failure);
    const landed = JSON.parse(body) as ProgramView;
    sent.landed = { source: landed.source, cut_boundary_100ns: landed.cut_boundary_100ns };
  }

  test.beforeAll(async () => {
    cg = await ObsDriver.connect(OBS_WS_URL);
    const ctx = await apiRequest.newContext({ baseURL: SONGPLAYER_URL });
    try {
      const program = await getJson<ProgramView>(ctx, "/api/v1/program");
      expect(program, "GET /api/v1/program before the cuts").not.toBeNull();
      startSource = program!.source;
    } finally {
      await ctx.dispose();
    }
    const cgScene = await cg.currentProgramScene();
    console.log(`[#229 pp] at the start: SP-program source ${startSource}, cg OBS "${cgScene}"`);
  });

  test.afterAll(async () => {
    const problems: string[] = [];
    const ctx = await apiRequest.newContext({ baseURL: SONGPLAYER_URL });
    try {
      if (cuts.length > 0) {
        try {
          const now = await getJson<ProgramView>(ctx, "/api/v1/program");
          if (now === null) throw new Error("GET /api/v1/program failed");
          const mark = { source: now.source, cut_boundary_100ns: now.cut_boundary_100ns };
          const back = programRestoreTarget(startSource, cuts, mark);
          if (back !== null) {
            const resp = await ctx.post("/api/v1/program/cut", { data: { source: back } });
            if (!resp.ok()) {
              throw new Error(`POST /api/v1/program/cut ${back}: ${resp.status()} ${await resp.text()}`);
            }
            console.log(`[#229 pp] SP-program back on source ${back} (was ${now.source})`);
          } else {
            console.log(
              `[#229 pp] SP-program left on source ${now.source} (start ${startSource}, ` +
                `now ${JSON.stringify(mark)}, the gate's cuts ${JSON.stringify(cuts)})`,
            );
          }
        } catch (e) {
          problems.push(`putting SP-program back on source ${startSource} failed: ${e}`);
        }
      }
      if (cg && cgMoved !== null) {
        try {
          const now = await cg.currentProgramScene();
          const back = cgRestoreTarget(cgMoved, now);
          if (back !== null) {
            await cg.switchScene(back);
            console.log(`[#229 pp] cg OBS back on "${back}" (the gate had moved it to "${now}")`);
          } else {
            console.log(`[#229 pp] cg OBS is on "${now}" (moved since the gate): left as it is`);
          }
        } catch (e) {
          problems.push(`putting cg OBS back on "${cgMoved.from}" failed: ${e}`);
        }
      }
    } finally {
      await ctx.dispose();
      await cg?.disconnect();
    }
    expect(problems, "afterAll restores PP's program").toEqual([]);
  });

  test("a playlist cut through SongPlayer's API plays on program", async ({ request }) => {
    test.setTimeout(150_000);
    const rows = await readPlaylists(request);
    const program = await getJson<{ cut_refused: { source: number }[] | null }>(
      request,
      "/api/v1/program",
    );
    expect(program, "GET /api/v1/program").not.toBeNull();
    const refused = (program!.cut_refused ?? []).map((r) => r.source);
    const playable = new Map<number, number>();
    for (const r of rows.filter((x) => x.is_active)) {
      playable.set(r.id, await playableCount(request, r.id));
    }
    const pick = pickPlaylistScene(rows, refused, playable);
    expect(
      pick,
      `a playlist to put on program (active, a scene, a playable video, not refused ` +
        `${JSON.stringify(refused)}; playable ${JSON.stringify([...playable])}) ` +
        `among ${JSON.stringify(rows.map((r) => [r.id, r.ndi_output_name, r.is_active, r.kind]))}`,
    ).not.toBeNull();
    const { scene, playlistId } = pick!;
    console.log(`[#229 pp] playlist scene: ${scene} (playlist ${playlistId})`);

    await cut(request, playlistId);
    await expect
      .poll(() => readEngineActiveScene(request), {
        message: `SongPlayer's program reaches ${scene}`,
        timeout: 15_000,
      })
      .toBe(scene);
    await expect
      .poll(
        async () => {
          try {
            const row = await healthRow(request, playlistId);
            return row ? `${row.state}/${row.transport ?? "?"}` : "no health row";
          } catch (e) {
            return `read failed: ${e}`;
          }
        },
        { message: `playlist ${playlistId} plays on program (state/transport)`, timeout: 30_000 },
      )
      .toBe("Playing/Playing");
    // PP has no NDI consumer of SP-program: its wall takes SP-program-MAX
    // (post-deploy-max.spec.ts), and strih/stream are off at PP. So the PP
    // gate asserts the program's source; the live-receiver check stays SNV's
    // (post-deploy.spec.ts). Release 0.72.0 review.
    await expect
      .poll(
        async () => {
          const p = await getJson<{ source: number | null }>(request, "/api/v1/program");
          return p ? p.source : null;
        },
        { message: "SP-program carries the playlist", timeout: 60_000 },
      )
      .toBe(playlistId);
  });

  test("a manual scene on cg OBS, then a cut to OBS manual, reaches the program as OBS manual", async ({
    request,
  }) => {
    const rows = await readPlaylists(request);
    const cgNow = await cg!.currentProgramScene();
    const pick = pickManualScene({
      configured: MANUAL_SCENE,
      cgProgram: cgNow,
      scenes: await cg!.listScenes(),
      playlistNames: playlistNames(rows),
    });
    if ("error" in pick) throw new Error(pick.error);
    console.log(`[#229 pp] manual scene: "${pick.scene}" — ${pick.why} (cg OBS on "${cgNow}")`);

    // Companion's manual key: its OBS action sets the scene on cg OBS, then
    // the same key cuts SongPlayer to "OBS manuál". Recorded before the
    // switch, so a switch that fails half-way is still put back.
    if (pick.scene !== cgNow) {
      cgMoved = { from: cgNow, to: pick.scene };
      await cg!.switchScene(pick.scene);
    }
    expect(await cg!.currentProgramScene(), `cg OBS shows "${pick.scene}"`).toBe(pick.scene);
    await cut(request, PROGRAM_INPUT_ID);
    await expect
      .poll(
        async () => {
          const p = await getJson<{ source: number | null }>(request, "/api/v1/program");
          return p ? p.source : null;
        },
        { message: `SP-program carries "${OBS_MANUAL}" (source ${PROGRAM_INPUT_ID})`, timeout: 15_000 },
      )
      .toBe(PROGRAM_INPUT_ID);
    await expect
      .poll(() => readEngineActiveScene(request), {
        message: `SongPlayer names the program "${OBS_MANUAL}"`,
        timeout: 15_000,
      })
      .toBe(OBS_MANUAL);
  });
});
