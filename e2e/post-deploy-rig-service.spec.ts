/**
 * Post-deploy gate (#405): dcontroller's rig-service contract on the box
 * (`docs/rig-service.md`): the status names the PC and its health, the
 * config and its schema agree field by field, a `PUT` of the config as it
 * was read changes nothing and keeps its `ETag`, a stale `If-Match` gets 412
 * and the switch is refused.
 *
 * SNV's suite. It sends back only what it read, so nothing on the box
 * changes. The verdict is `rig-service-gate.ts` (unit spec
 * `rig-service-gate.spec.ts`). Not a browser test: the client is
 * dcontroller; Nastavenia's field has its own spec
 * (`settings-rig-machine.spec.ts`).
 */

import { test, expect, type APIRequestContext, type APIResponse } from "@playwright/test";
import {
  configFailures,
  refusalFailures,
  statusFailures,
  unchangedPutFailures,
  type ConfigAnswer,
  type SchemaNode,
} from "./rig-service-gate";

/** SNV's rig name while Nastavenia names none (its computer name). */
const SNV_MACHINE = "resolume-snv";

/** The settings the config writes: none may change (the config shows a blank
 *  one as its default, so the config alone would not tell). */
const WRITTEN = [
  "audio_outputs",
  "program_ndi_gain_db",
  "presentation_gain_db",
  "audio_fx_profile",
  "program_transition",
  "program_transition_ms",
  "gpu_clocks_hold",
];

async function answer(r: APIResponse): Promise<ConfigAnswer> {
  return { status: r.status(), etag: r.headers()["etag"], body: await r.text() };
}

async function json<T>(request: APIRequestContext, path: string): Promise<T> {
  const r = await request.get(path, { timeout: 10_000 });
  expect(r.status(), `GET ${path}`).toBe(200);
  return (await r.json()) as T;
}

function put(request: APIRequestContext, etag: string | undefined, body: string): Promise<APIResponse> {
  const headers: Record<string, string> = { "Content-Type": "application/json" };
  if (etag !== undefined) headers["If-Match"] = etag;
  return request.put("/api/config", { headers, data: Buffer.from(body), timeout: 10_000 });
}

test.describe("rig-service contract post-deploy verification (#405)", () => {
  test("the status names the PC, its version and its health", async ({ request }) => {
    const own = await json<{ version: string; lan_ip: string | null }>(request, "/api/v1/status");
    const settings = await json<Record<string, string>>(request, "/api/v1/settings");
    const machine = (settings.rig_machine_name ?? "").trim() || SNV_MACHINE;
    // After the deploy's restart the sender and the outputs take a moment.
    let failures: string[] = [];
    let status: unknown = null;
    const end = Date.now() + 60_000;
    do {
      status = await json<unknown>(request, "/api/status");
      const program = await json<{ outputs: { id: string; enabled: boolean }[] }>(request, "/api/v1/program");
      const outputs = program.outputs.filter((o) => o.enabled).map((o) => o.id);
      failures = statusFailures(status, { machine, version: own.version, lanIp: own.lan_ip, outputs });
      if (failures.length === 0) break;
      await new Promise((r) => setTimeout(r, 2_000));
    } while (Date.now() < end);
    console.log(`[#405 rig] ${JSON.stringify(status)}`);
    expect(failures, "GET /api/status keeps the contract").toEqual([]);
  });

  test("the config and its schema agree, and an unchanged PUT changes nothing", async ({ request }) => {
    const read = await answer(await request.get("/api/config"));
    expect(read.status, "GET /api/config").toBe(200);
    console.log(`[#405 rig] config ${read.etag} ${read.body}`);
    const schema = await json<SchemaNode>(request, "/api/schema");
    const program = await json<{ outputs: { id: string }[] }>(request, "/api/v1/program");
    const failures = configFailures(
      JSON.parse(read.body),
      schema,
      program.outputs.map((o) => o.id),
    );

    const before = await json<Record<string, string>>(request, "/api/v1/settings");
    const same = await answer(await put(request, read.etag, read.body));
    failures.push(...unchangedPutFailures(read, same, await answer(await request.get("/api/config"))));

    const stale = await answer(await put(request, `"${"0".repeat(32)}"`, read.body));
    failures.push(...refusalFailures("a stale If-Match", 412, stale));
    const missing = await answer(await put(request, undefined, read.body));
    failures.push(...refusalFailures("a missing If-Match", 412, missing));
    const off = await answer(await request.put("/api/state", { data: { state: "off" } }));
    failures.push(...refusalFailures("PUT /api/state", 400, off));

    const after = await json<Record<string, string>>(request, "/api/v1/settings");
    const changed = WRITTEN.filter((k) => before[k] !== after[k]);
    if (changed.length > 0) failures.push(`the settings changed: ${changed.join(", ")}`);
    expect(await json<unknown>(request, "/api/sources"), "no field needs a picker").toEqual({ errors: [] });
    expect(failures, "the config keeps the contract").toEqual([]);
  });
});
