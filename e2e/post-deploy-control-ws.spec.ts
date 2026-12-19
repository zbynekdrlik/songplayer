/**
 * Post-deploy gate (#410): the controller socket `GET /api/v1/control/ws`,
 * the push a Companion module lights its buttons from (`docs/control-api.md`).
 *
 * SNV's suite. The socket's first frame names the source `GET
 * /api/v1/program` names; one cut to another playlist and one cut back
 * through `POST /api/v1/program/cut` each reach the socket within
 * `CUT_FRAME_BUDGET_MS`, and every frame carries exactly the contract's
 * fields (`FIELDS`), each of its shape. The verdict is `control-ws-gate.ts`
 * (unit spec `control-ws-gate.spec.ts`). The program is put back.
 *
 * Not a browser test: the client is a controller, not the dashboard (the
 * dashboard's cut has its own specs).
 */

import { test, expect, type APIRequestContext } from "@playwright/test";
import { WebSocket } from "ws";
import { cutFailures, shapeFailures, type Arrived, type ControlFrame } from "./control-ws-gate";

/** Playlists the gate may cut to, by their scene label (all play songs on SNV). */
const PREFERRED = ["SP-slow", "SP-worship", "SP-90s", "SP-presence", "SP-fast"];

interface Program {
  source: number | null;
  cut_refused?: { source: number }[] | null;
}

async function program(request: APIRequestContext): Promise<Program> {
  const r = await request.get("/api/v1/program", { timeout: 10_000 });
  expect(r.status(), "GET /api/v1/program").toBe(200);
  return (await r.json()) as Program;
}

async function cut(request: APIRequestContext, source: number): Promise<void> {
  const r = await request.post("/api/v1/program/cut", { data: { source }, timeout: 10_000 });
  expect(r.status(), `the cut to ${source}`).toBe(200);
}

/** Resolves once `pred` holds for a frame that arrived at or after `from_ms`, or after `ms`. */
async function until(frames: Arrived[], from_ms: number, pred: (f: ControlFrame) => boolean, ms: number) {
  const end = Date.now() + ms;
  while (Date.now() < end) {
    const hit = frames.some((fr) => {
      if (fr.at_ms < from_ms || shapeFailures(fr.text).length > 0) return false;
      return pred(JSON.parse(fr.text) as ControlFrame);
    });
    if (hit) return;
    await new Promise((r) => setTimeout(r, 20));
  }
}

test.describe("controller socket post-deploy verification (#410)", () => {
  test("the socket names the program, and a cut and a cut back reach it at once", async ({ request }, info) => {
    test.setTimeout(90_000);
    const start = await program(request);
    const original = start.source;
    // Nothing on program cannot be put back through the cut API: change nothing then.
    expect(original, "a source on program to come back to (nothing was changed)").not.toBeNull();
    const refused = new Set((start.cut_refused ?? []).map((x) => x.source));
    const lists = (await (await request.get("/api/v1/playlists")).json()) as {
      id: number;
      is_active: boolean;
      kind: string;
      ndi_output_name: string;
    }[];
    const target = PREFERRED.map((n) =>
      lists.find(
        (p) => p.ndi_output_name === n && p.is_active && p.kind === "youtube" && !refused.has(p.id) && p.id !== original,
      ),
    ).find((p) => p !== undefined);
    expect(target, `a playable playlist among ${PREFERRED.join(", ")} other than the program's`).toBeTruthy();
    const to = target!.id;
    const from = original as number;

    const base = String(info.project.use.baseURL ?? "http://localhost:8920");
    const url = `${base.replace(/^http/, "ws").replace(/\/$/, "")}/api/v1/control/ws`;
    const frames: Arrived[] = [];
    const ws = new WebSocket(url);
    ws.on("message", (data) => frames.push({ at_ms: Date.now(), text: data.toString() }));
    const failures: string[] = [];
    try {
      await new Promise<void>((resolve, reject) => {
        const timer = setTimeout(() => reject(new Error(`${url} did not open in 5 s`)), 5_000);
        ws.once("open", () => {
          clearTimeout(timer);
          resolve();
        });
        ws.once("error", (e) => {
          clearTimeout(timer);
          reject(e);
        });
      });
      await expect.poll(() => frames.length, { message: "the frame on connect", timeout: 5_000 }).toBeGreaterThan(0);
      const first = shapeFailures(frames[0].text);
      expect(first, "the frame on connect keeps the contract").toEqual([]);
      const onConnect = JSON.parse(frames[0].text) as ControlFrame;
      expect(onConnect.source, "the frame on connect names GET /api/v1/program's source").toBe(from);
      console.log(`[#410 control] on connect: ${frames[0].text}`);

      // The cut, then wait for its fade to end before cutting back.
      const sent1 = Date.now();
      await cut(request, to);
      await until(frames, sent1, (f) => f.source === to && !f.fading, 15_000);
      failures.push(...cutFailures(frames, { from, to, sent_ms: sent1 }));

      // The cut back.
      const sent2 = Date.now();
      await cut(request, from);
      await until(frames, sent2, (f) => f.source === from, 3_000);
      failures.push(...cutFailures(frames, { from: to, to: from, sent_ms: sent2 }));

      for (const [label, sent, src] of [
        ["cut", sent1, to],
        ["cut back", sent2, from],
      ] as const) {
        const seen = frames.find(
          (fr) =>
            fr.at_ms >= sent &&
            shapeFailures(fr.text).length === 0 &&
            (JSON.parse(fr.text) as ControlFrame).source === src,
        );
        console.log(`[#410 control] ${label} → ${src}: ${seen ? `${seen.at_ms - sent} ms` : "never"}`);
      }
      console.log(`[#410 control] ${frames.length} frames, last: ${frames[frames.length - 1].text}`);
    } finally {
      ws.close();
      if ((await program(request)).source !== original) await cut(request, from);
    }
    expect(failures, "every cut reaches the controller socket at once, on the contract").toEqual([]);
  });
});
