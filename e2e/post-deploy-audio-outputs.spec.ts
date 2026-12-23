/**
 * #233 post-deploy gates on SNV:
 * 1. lv1 is OFF (#350, the owner 23.11.2026: lv1 is on Dante through dsg's
 *    bridge): a stored VBAN entry to lv1.lan:6980 is disabled, reads
 *    `disabled` and sends nothing between two reads (`lv1OffFailures`). FOH
 *    has no VBAN since 5.11.2026 (#257): it takes SongPlayer over Dante,
 *    `post-deploy-audio-asio.spec.ts`.
 * 2. A VBAN destination at 96 kHz: a receiver ON THE BOX (a UDP socket on
 *    127.0.0.1) reads rate index 4, 200-frame INT24 packets, a contiguous
 *    counter, 480 a second. The test adds a temporary entry `e2e-96k` and
 *    restores the stored list in `finally`; the other entries are unchanged by
 *    both PATCHes, so the outputs task keeps them running (Task 1.8).
 * 3. #257: no audio path records a `loss` in the audio fault ledger from
 *    one settle after the outputs are listed to the file's end
 *    (`audio-faults-read.ts`, the decision `audio-faults-gate.ts`); every
 *    path and its `risk` rows are logged first, also when the window never
 *    opened.
 *
 * Read-only otherwise. No sleeps but the ledger's two bounded settles
 * (`LEDGER_SETTLE_MS`, 11 s) and lv1's 2 s between two reads (an absence of
 * blocks cannot be polled for): every other wait is an expect.poll. The 96 kHz test reads the settings (to restore
 * them), so the file records no trace.
 */

import { test, expect, type APIRequestContext } from "@playwright/test";
import * as dgram from "node:dgram";
import { lv1OffFailures, receiverFailures, type OutputStatus, type StoredOutput } from "./audio-outputs-gate";
import { expectNoLossSince, fileStartOrNull, openFaultWindow } from "./audio-faults-read";

async function outputs(request: APIRequestContext): Promise<OutputStatus[]> {
  const resp = await request.get("/api/v1/program");
  expect(resp.status(), "GET /api/v1/program").toBe(200);
  return (await resp.json()).outputs as OutputStatus[];
}

// The 96 kHz test reads GET /api/v1/settings (every secret masked since
// #229) to restore the list: no trace, so a failure never uploads that body
// (`post-deploy-program-state.md`; a trace option is per file, not per group).
test.use({ trace: "off" });

/** #257: where this file's audio window opened (the server's clock), one
 * settle after the outputs are listed; `null` until then. */
let faultWindowStart: number | null = null;

/** #257: the server's clock when this worker began the file: the window's
 * fallback start when an earlier test failed before it opened. */
let fileStart: number | null = null;

async function storedOutputs(request: APIRequestContext): Promise<StoredOutput[]> {
  const stored = (await (await request.get("/api/v1/settings")).json()).audio_outputs_stamp as string | undefined;
  return stored?.trim() ? (JSON.parse(stored) as StoredOutput[]) : [];
}

test.describe("audio outputs (#233)", () => {
  test.beforeAll(async ({ request }) => {
    fileStart = await fileStartOrNull(request);
  });

  test("the VBAN output to lv1 is off and sends nothing (#350)", async ({ request }) => {
    // The outputs poll (20 s), the ledger's settle (11 s), the 2 s between the reads.
    test.setTimeout(60_000);
    // Right after a restart the outputs are listed once the outputs task's
    // first pass ran: poll for any. A read that throws counts as "not yet"
    // (expect.poll does not retry a throwing generator).
    await expect
      .poll(
        async () => {
          try {
            return (await outputs(request)).length;
          } catch {
            return 0;
          }
        },
        { message: "the outputs are listed", timeout: 20_000 },
      )
      .toBeGreaterThan(0);
    // #257: the audio window opens one settle after the outputs are listed
    // (a fault from before is stamped before it).
    faultWindowStart = await openFaultWindow(request);
    const stored = await storedOutputs(request);
    const first = await outputs(request);
    await new Promise((r) => setTimeout(r, 2_000));
    const second = await outputs(request);
    console.log(`[#350 lv1] stored: ${JSON.stringify(stored.map((e) => ({ id: e.id, type: e.type, enabled: e.enabled, vban: e.vban })))}`);
    console.log(`[#350 lv1] outputs: ${JSON.stringify(second.map((o) => ({ id: o.id, state: o.state, sent: o.blocks_sent })))}`);
    expect(lv1OffFailures(stored, first, second), "lv1's VBAN output").toEqual([]);
  });

  test("a 96 kHz VBAN destination reads index 4 and a contiguous counter", async ({ request }) => {
    test.setTimeout(60_000);
    // The box has a stored list (the migration ran). Without one the probe's
    // PATCH would store a list, and the migration then never runs (it acts
    // only while no list is stored): the outputs would stay off for good.
    const stored = (await (await request.get("/api/v1/settings")).json()).audio_outputs_stamp as string | undefined;
    expect(stored?.trim(), "a stored output list").toBeTruthy();
    const kept = (JSON.parse(stored as string) as { id: string }[]).filter((e) => !e.id.startsWith("e2e-"));
    // 480 datagrams a second on loopback: a 4 MiB receive buffer, so a busy
    // runner never drops one and fakes a counter jump.
    const socket = dgram.createSocket({ type: "udp4", recvBufferSize: 4 << 20 });
    const packets: Uint8Array[] = [];
    socket.on("message", (m) => packets.push(new Uint8Array(m)));
    await new Promise<void>((resolve) => socket.bind(0, "127.0.0.1", () => resolve()));
    const port = socket.address().port;
    const withProbe = [
      ...kept,
      {
        id: "e2e-96k",
        name: "E2E 96 kHz",
        type: "vban",
        enabled: true,
        rate: 96000,
        delay_ms: 66.667,
        vban: { host: "127.0.0.1", port, stream_name: "sp-e2e-96k", format: "int24" },
      },
    ];
    try {
      const add = await request.patch("/api/v1/settings", { data: { audio_outputs_stamp: JSON.stringify(withProbe) } });
      expect(add.status(), "the probe entry is accepted").toBe(204);
      await expect
        .poll(() => packets.length, {
          message: "the 96 kHz output starts (the list is re-read every 5 s)",
          timeout: 20_000,
        })
        .toBeGreaterThan(0);
      packets.length = 0;
      await expect
        .poll(() => packets.length, { message: "one second of 96 kHz packets", timeout: 10_000 })
        .toBeGreaterThanOrEqual(480);
      const taken = packets.slice(0, 480);
      expect(
        receiverFailures(taken, { srIndex: 4, frames: 200, formatBit: 0x02, stream: "sp-e2e-96k", minPackets: 480 }),
      ).toEqual([]);
    } finally {
      // Restore from the list stored NOW (an operator may have saved one
      // meanwhile), without the probe; the snapshot only if it cannot be read.
      let current = kept;
      try {
        const now = (await (await request.get("/api/v1/settings")).json()).audio_outputs_stamp as string | undefined;
        if (now && now.trim()) current = JSON.parse(now) as { id: string }[];
      } catch {
        current = kept;
      }
      const restore = JSON.stringify(current.filter((e) => !e.id.startsWith("e2e-")));
      const back = await request.patch("/api/v1/settings", { data: { audio_outputs_stamp: restore } });
      try {
        // #257: the probe output stops before its receiver closes: a send to
        // a closed port is a send error, a loss on the audio fault ledger.
        if (back.status() === 204) {
          const probeRuns = async () => {
            try {
              return (await outputs(request)).some((o) => o.id.startsWith("e2e-"));
            } catch {
              return true;
            }
          };
          await expect
            .poll(probeRuns, { message: "the probe output is gone (the list is re-read every 5 s)", timeout: 20_000 })
            .toBe(false);
        }
      } finally {
        socket.close();
      }
      expect(back.status(), "the stored list is restored").toBe(204);
    }
  });

  test("no audio path lost a sample in this file's window (#257)", async ({ request }) => {
    test.setTimeout(60_000);
    await expectNoLossSince(request, faultWindowStart, fileStart);
  });
});
