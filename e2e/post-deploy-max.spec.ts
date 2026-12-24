/**
 * #223 S2 post-deploy gate: `SP-program-MAX` goes out on the box.
 *
 * SongPlayer composes a fixed 3840×2160 picture of SP-program on the GPU and
 * shares it with Resolume Arena over Spout (the `program-max` thread).
 * Nothing else in CI would go red if that thread died on the box: the
 * program, VBAN and every other output keep working without it. So this spec
 * reads the live telemetry (`GET /api/v1/program` → `max`) twice and applies
 * the gate (`max-gate.ts`, unit-tested in the mock suite): the setting on,
 * the canvas and the Spout name, a hardware adapter, `running`, at least one
 * grid second of boundaries out, and in between none coalesced (MAX kept up
 * with the program), none failed and no device lost.
 *
 * #223 follow-up: every boundary between the reads goes on the display
 * output's refresh grid at the phase setting, and its slot is picked anew
 * at most once (the drift between the display's clock and SongPlayer's).
 * #251: while the grid ticks, the boundaries are also composed at the
 * compose phase setting (median), never at the drifting offer.
 *
 * #239: the same thread sends the FHD program as the Spout sender
 * `SP-program` (1920×1080) right after each MAX boundary (#251 step 2: a
 * second target of MAX's compositor, drawn by the same compose from the
 * same upload, so `max.fhd` has no upload figure of its own). The same two
 * reads gate `max.fhd` (`fhdGateFailures`): its setting on, `running`,
 * Spout's registry listing `SP-program` at 1920×1080, at least one grid
 * second of its boundaries out, none failed and no sender refused.
 *
 * #272: on a node with wall-bridge (all but PP) the sends must follow Arena's
 * own frames. The spec waits, bounded, until they do and are measured, then
 * judges; the display's grid there fails with the engine's state named.
 *
 * The cost p99s are logged, not gated here: the budget (upload + draw + send
 * under 10 ms) and Arena's side (its source list, a scratch layer's FPS) are
 * the main session's box gate (`.claude/rules/gpu-max.md`). API-level on
 * purpose: MAX has no dashboard surface yet.
 */

import { test, expect, APIRequestContext } from "@playwright/test";
import {
  MIN_BOUNDARIES,
  MaxStatus,
  arenaReadFailures,
  fhdGateFailures,
  maxGateFailures,
  mustFollowArena,
  noDisplayToPaceOn,
} from "./max-gate";

/** The fields of `GET /api/v1/program` this spec reads: MAX, and the
 *  program's own coalesces and late takes (a burst after a program-side
 *  stall can coalesce MAX's 2-deep queue with MAX healthy). */
interface ProgramRead {
  max: MaxStatus;
  health: { coalesced: number; timing: { ready_late_us_max: number } };
  gpu: { km_acquire_timeouts: number; abandoned: number };
}

async function readProgram(request: APIRequestContext): Promise<ProgramRead> {
  const resp = await request.get("/api/v1/program");
  expect(resp.status(), "GET /api/v1/program").toBe(200);
  return (await resp.json()) as ProgramRead;
}

/** #272: how long Arena's frames may take to become the measured grid: 30 s
 *  of its pictures, and as long again for a start of either program. */
const ARENA_WITHIN_MS = 75_000;

async function readMax(request: APIRequestContext): Promise<MaxStatus> {
  return (await readProgram(request)).max;
}

/** One log line of a read: MAX, plus the program's side of a coalesce. */
function logLine(what: string, read: ProgramRead): string {
  const h = read.health;
  return (
    `[#223 max] ${what}: ${JSON.stringify(read.max)}; program coalesced=${h.coalesced} ` +
    `ready_late_us_max=${h.timing.ready_late_us_max}`
  );
}

test.describe("SP-program-MAX (#223 S2)", () => {
  test("composes on the GPU and keeps up with every boundary", async ({ request }) => {
    test.setTimeout(180_000);

    // The thread builds its compositors and senders at the first boundary
    // after the start: wait for the first one of each to go out (and, #239,
    // for the SP-program sender's listing, read after its first boundary).
    await expect
      .poll(
        async () => {
          const max = await readMax(request);
          return Math.min(max.submitted, max.fhd.submitted, max.fhd.listed_width);
        },
        {
          message: "SP-program-MAX and SP-program send their first boundary",
          timeout: 30_000,
        },
      )
      .toBeGreaterThan(0);
    // #272: Arena's refresh is measured from 30 s of its pictures on. The
    // setting `off` will not change by waiting.
    const exchange = await request.get("/api/v1/exchange/status");
    expect(exchange.status(), "GET /api/v1/exchange/status").toBe(200);
    const node = ((await exchange.json()) as { node_name: string | null }).node_name;
    const arenaRequired = mustFollowArena(node);
    console.log(`[#272 max] node ${node}: Arena's frames required: ${arenaRequired}`);
    const deadline = Date.now() + ARENA_WITHIN_MS;
    while (arenaRequired && Date.now() < deadline) {
      const { arena } = await readMax(request);
      if (arena.offset_us === null || arenaReadFailures(arena).length === 0) break;
      await new Promise((resolve) => setTimeout(resolve, 1_000));
    }

    const firstRead = await readProgram(request);
    const first = firstRead.max;
    console.log(logLine("first", firstRead));

    // Both counts: the FHD sender's boundary is recorded right after MAX's.
    await expect
      .poll(
        async () => {
          const max = await readMax(request);
          return Math.min(
            max.submitted - first.submitted,
            max.fhd.submitted - first.fhd.submitted,
          );
        },
        {
          message: `${MIN_BOUNDARIES} more boundaries go out on both (one grid second)`,
          timeout: 20_000,
        },
      )
      .toBeGreaterThanOrEqual(MIN_BOUNDARIES);
    const secondRead = await readProgram(request);
    const second = secondRead.max;
    console.log(
      `${logLine("second", secondRead)}; p99 upload+draw+send = ` +
        `${second.upload_us_p99 + second.draw_us_p99 + second.send_us_p99} us; ` +
        `sent after the offer p50/p99/max = ${second.send_at_us_p50}/` +
        `${second.send_at_us_p99}/${second.send_at_us_max} us, late ` +
        `+${second.send_late - first.send_late}; on ${second.vblank_output} ` +
        `(${second.vblank_period_ns} ns): start after the vblank p50/p99 = ` +
        `${second.send_phase_us_p50}/${second.send_phase_us_p99} us ` +
        `(phase ${second.vblank_phase_us}), slot re-picks ` +
        `+${second.slot_repicks - first.slot_repicks}; compose start after the ` +
        `vblank p50/p99 = ${second.compose_phase_us_p50}/${second.compose_phase_us_p99} us ` +
        `(compose phase ${second.compose_phase_us}), composed late ` +
        `+${second.compose_late - first.compose_late}; SP-program (1920x1080) ` +
        `listed ${second.fhd.listed_width}x${second.fhd.listed_height}, ` +
        `p99 own draw ${second.fhd.draw_us_p99} us + send ${second.fhd.send_us_p99} us ` +
        `(#251 step 2: drawn from MAX's upload, in MAX's compose)`,
    );
    console.log(`[#272 max] the sends' grid ${JSON.stringify(second.arena)}`);
    // #365: a PC with no display refresh to pace on (its primary dark, Arena
    // on no display) is not judged on the grid.
    const wallResp = await request.get("/api/v1/wall");
    expect(wallResp.status(), "GET /api/v1/wall").toBe(200);
    const wallState = ((await wallResp.json()) as { state: string | null }).state;
    console.log(
      `[#365 max] wall state ${wallState}; grid judged: ${!noDisplayToPaceOn(second, wallState)}`,
    );
    expect(
      maxGateFailures(first, second, wallState, arenaRequired),
      "the SP-program-MAX gate",
    ).toEqual([]);
    expect(
      fhdGateFailures(first.fhd, second.fhd),
      "the SP-program (1920x1080) Spout gate",
    ).toEqual([]);
    // #279: a picture of a song's own device the compositor could not take is
    // black on the wall.
    expect(
      {
        timeouts: secondRead.gpu.km_acquire_timeouts - firstRead.gpu.km_acquire_timeouts,
        abandoned: secondRead.gpu.abandoned - firstRead.gpu.abandoned,
      },
      "pictures the compositor could not take",
    ).toEqual({ timeouts: 0, abandoned: 0 });
  });
});
