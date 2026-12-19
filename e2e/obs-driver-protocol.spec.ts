/**
 * The cg OBS driver's session subscriptions (`obs-driver.ts`), on a local
 * msgpack obs-websocket stub like cg OBS: no browser, no box (the ubuntu mock
 * suite).
 *
 * #410: the driver talks to cg OBS only; SongPlayer's own program is cut
 * through its API (`program-cut.ts`), and the obs-websocket facade on :4456,
 * whose msgpack echo this file used to pin, is deleted.
 */

import { test, expect } from "@playwright/test";
import { WebSocketServer } from "ws";
import type { AddressInfo } from "net";
import { decode, encode } from "@msgpack/msgpack";
import { ObsDriver } from "./obs-driver";
import { AV_PROBE_INPUT } from "./av-sync-probe";

type ObsMessage = { op: number; d: Record<string, unknown> };

/**
 * #221 dev.18: the A/V gate waits for its probe's AUDIO before StartRecord
 * (`obs-audio-wait.ts`). `InputVolumeMeters` is a HIGH-VOLUME event (every
 * active input, every 50 ms) that obs-websocket sends only to a session that
 * asks for it: the recorder asks with a Reidentify for the wait alone and
 * drops it again after, whatever the outcome. A connect never asks for it, so
 * every other suite's connection keeps the default subscriptions.
 *
 * The stub speaks msgpack, like cg OBS. While the session subscribes to
 * InputVolumeMeters it sends one meter event every 10 ms, the probe's peak
 * taken from `peakAt` (by event number). With `dropAfter` it drops the
 * connection (no close frame) once it has sent that many events.
 */
async function meterStub(peakAt: (event: number) => number, dropAfter?: number) {
  const identify: unknown[] = [];
  const reidentify: number[] = [];
  const state = { metersOn: false, sent: 0 };
  const timers: NodeJS.Timeout[] = [];
  const server = new WebSocketServer({
    port: 0,
    host: "127.0.0.1",
    handleProtocols: (protocols) =>
      protocols.has("obswebsocket.msgpack") ? "obswebsocket.msgpack" : false,
  });
  server.on("connection", (socket) => {
    socket.send(encode({ op: 0, d: { obsWebSocketVersion: "5.0.0", rpcVersion: 1 } }));
    socket.on("message", (raw) => {
      const msg = decode(raw as Buffer) as ObsMessage;
      if (msg.op === 1) {
        identify.push(msg.d.eventSubscriptions);
        socket.send(encode({ op: 2, d: { negotiatedRpcVersion: 1 } }));
      } else if (msg.op === 3) {
        const subs = msg.d.eventSubscriptions as number;
        reidentify.push(subs);
        state.metersOn = (subs & 65536) !== 0;
        socket.send(encode({ op: 2, d: { negotiatedRpcVersion: 1 } }));
      }
    });
    timers.push(
      setInterval(() => {
        if (!state.metersOn) return;
        if (dropAfter !== undefined && state.sent >= dropAfter) {
          socket.terminate();
          return;
        }
        const peak = peakAt(state.sent++);
        const probe = [peak * 0.7, peak, peak];
        socket.send(
          encode({
            op: 5,
            d: {
              eventType: "InputVolumeMeters",
              eventIntent: 65536,
              eventData: {
                inputs: [
                  { inputName: "cam", inputUuid: "c", inputLevelsMul: [[0.5, 0.6, 0.6]] },
                  { inputName: AV_PROBE_INPUT, inputUuid: "p", inputLevelsMul: [probe, probe] },
                ],
              },
            },
          }),
        );
      }, 10),
    );
  });
  await new Promise<void>((resolve) => server.once("listening", () => resolve()));
  const port = (server.address() as AddressInfo).port;
  return {
    url: `ws://127.0.0.1:${port}`,
    identify,
    reidentify,
    state,
    /** Stop the events and drop every client, so a failed test never
     *  waits on `server.close` for a socket it left open. */
    async close(): Promise<void> {
      for (const t of timers) clearInterval(t);
      for (const client of server.clients) client.terminate();
      await new Promise<void>((resolve) => server.close(() => resolve()));
    },
  };
}

test("the audio wait subscribes to InputVolumeMeters only around the wait (#221 dev.18)", async () => {
  // DistroAV delivers no audio for 20 events (~200 ms), then -12 dBFS.
  const stub = await meterStub((n) => (n < 20 ? 0 : 0.25));
  let driver: ObsDriver | null = null;
  try {
    driver = await ObsDriver.connect(stub.url);
    const report = await driver.waitForInputAudio(AV_PROBE_INPUT, {
      holdMs: 100,
      timeoutMs: 5_000,
    });
    // The drop is answered (op 2) before the wait returns: no event after it.
    expect(stub.state.metersOn).toBe(false);
    const sentAtEnd = stub.state.sent;
    await new Promise((r) => setTimeout(r, 60));
    expect(stub.state.sent, "no meter event after the wait").toBe(sentAtEnd);

    expect(stub.identify, "a connect asks for no high-volume event").toEqual([undefined]);
    expect(stub.reidentify).toEqual([4095 | 65536, 4095]);
    // The run cannot start before the 21st event; how many follow depends on
    // the stub's real timer, so only the hold is pinned (review round 1).
    expect(report.withInput).toBeGreaterThan(20);
    expect(report.events).toBe(report.withInput);
    expect(report.longestStreakMs).toBeGreaterThanOrEqual(100);
    expect(report.loudestDbfs).toBeCloseTo(-12.04, 1);
  } finally {
    await driver?.disconnect();
    await stub.close();
  }
});

test("a failed audio wait drops InputVolumeMeters too, and names the probe (#221 dev.18)", async () => {
  const stub = await meterStub(() => 0); // the probe's audio never flows
  let driver: ObsDriver | null = null;
  try {
    driver = await ObsDriver.connect(stub.url);
    const err = await driver.waitForInputAudio(AV_PROBE_INPUT, { holdMs: 100, timeoutMs: 200 }).then(
      () => null,
      (e: Error) => e,
    );
    expect(err?.message).toContain(`"${AV_PROBE_INPUT}"`);
    expect(err?.message).toContain("did not flow");
    expect(stub.reidentify).toEqual([4095 | 65536, 4095]);
    expect(stub.state.metersOn).toBe(false);
  } finally {
    await driver?.disconnect();
    await stub.close();
  }
});

test("a connection lost mid-wait ends the audio wait at once, naming the close (#221 dev.18)", async () => {
  // cg OBS goes away after 5 silent meter events: the wait must say so now,
  // never sit out its bound and then report "no event".
  const stub = await meterStub(() => 0, 5);
  let driver: ObsDriver | null = null;
  try {
    driver = await ObsDriver.connect(stub.url);
    const err = await driver
      .waitForInputAudio(AV_PROBE_INPUT, { holdMs: 100, timeoutMs: 25_000 })
      .then(
        () => null,
        (e: Error) => e,
      );
    expect(err?.message).toContain("the OBS connection closed");
    expect(err?.message).toContain(`"${AV_PROBE_INPUT}"`);
    expect(err?.message, "not the bound's error").not.toContain("did not flow");
    // The drop could not be sent on a closed connection; the wait's own error
    // is the one reported.
    expect(stub.reidentify).toEqual([4095 | 65536]);
  } finally {
    await driver?.disconnect();
    await stub.close();
  }
});
