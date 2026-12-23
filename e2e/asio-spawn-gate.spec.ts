import { test, expect } from "@playwright/test";
import type { OutputStatus } from "./audio-outputs-gate";
import {
  PROBE_NOT_SPAWNED,
  SETTLE_AFTER_SPAWN_MS,
  probeSpawnFailures,
  spawnCounters,
  spawnDisturbances,
  spawnReady,
} from "./asio-spawn-gate";

// #233 (the spawn finding): the live gate's pure decision — a child
// SongPlayer spawns must leave every ASIO output's resyncs and hard
// re-centres where they were (`asio-spawn-gate.ts`), run in the mock suite.

const asio = (
  id: string,
  resyncs: number,
  hard: number,
  over: Partial<OutputStatus> = {},
  blocks = 100,
): OutputStatus => ({
  id,
  type: "asio",
  name: id,
  enabled: true,
  state: "running",
  reason: null,
  rate: 96000,
  format: "Int32LSB",
  channels: 2,
  delay_ms: 70.667,
  latency_ms: 70.7,
  blocks_sent: blocks,
  blocks_dropped: 0,
  asio: {
    driver: "Waves SoundGrid",
    channels: [0, 1],
    driver_rate: 96000,
    sample_type: "Int32LSB",
    ppm: 1.5,
    underruns: 0,
    resets: 0,
    hard_recentres: hard,
    resyncs,
    latency_ms: 70.7,
    stamp_delay_ms: 70.667,
  },
  ...over,
});

const vban: OutputStatus = {
  ...asio("out-1", 0, 0),
  type: "vban",
  asio: undefined,
};

test.describe("ASIO spawn gate (#233)", () => {
  test("the counters are read from every running gated ASIO output", () => {
    const noClock = asio("out-5", 1, 1, { state: "waiting" });
    noClock.asio!.reason_code = "no_clock";
    const off = asio("out-4", 1, 1, { enabled: false, state: "disabled" });
    const reopening = asio("out-6", 9, 9, { state: "waiting" });
    expect(spawnCounters([vban, asio("out-2", 35, 4), asio("out-3", 0, 0, {}, 7), noClock, off, reopening])).toEqual([
      { id: "out-2", resyncs: 35, hard_recentres: 4, blocks_sent: 100 },
      { id: "out-3", resyncs: 0, hard_recentres: 0, blocks_sent: 7 },
    ]);
    expect(spawnCounters([])).toEqual([]);
  });

  // #229 (ROZHODNUTÉ 11.11.2026): an output in a calm clock wait counts
  // toward SP_ASIO_OUTPUTS_EXPECTED before the spawn, but only the running
  // ones are watched across it.
  test("an output in a calm clock wait is ready for the spawn, unwatched", () => {
    const offRate = asio("out-2", 3, 0, { state: "waiting" });
    offRate.asio!.reason_code = "clock_off_rate";
    const noClock = asio("out-5", 1, 1, { state: "waiting" });
    noClock.asio!.reason_code = "no_clock";
    const reopening = asio("out-6", 9, 9, { state: "waiting" });
    const off = asio("out-4", 1, 1, { enabled: false, state: "disabled" });
    expect(spawnReady([vban, offRate, asio("out-3", 0, 0)], true), "PP: SoundGrid off, Dante running").toBe(2);
    expect(spawnCounters([vban, offRate, asio("out-3", 0, 0)]).map((c) => c.id)).toEqual(["out-3"]);
    expect(spawnReady([offRate, noClock], true)).toBe(2);
    expect(spawnReady([reopening, off, vban], true), "another wait or a disabled entry is not ready").toBe(0);
    expect(spawnReady([], true)).toBe(0);
  });

  // #229 review F1: without SP_ASIO_CLOCK_WAIT_OK a calm wait is not ready.
  test("a calm clock wait is not ready for the spawn on a box that does not allow it", () => {
    const noClock = asio("out-4", 1, 1, { state: "waiting" });
    noClock.asio!.reason_code = "no_clock";
    expect(spawnReady([noClock, vban], false)).toBe(0);
    expect(spawnReady([asio("out-2", 0, 0), noClock], false)).toBe(1);
  });

  test("an undisturbed output passes", () => {
    const before = spawnCounters([asio("out-2", 35, 4), asio("out-3", 0, 0)]);
    expect(spawnDisturbances(before, before)).toEqual([]);
    expect(SETTLE_AFTER_SPAWN_MS).toBe(5000);
  });

  test("a resync or a hard re-centre after the spawn fails, naming the output", () => {
    const before = spawnCounters([asio("out-2", 35, 4), asio("out-3", 0, 0)]);
    const after = spawnCounters([asio("out-2", 40, 4), asio("out-3", 0, 2)]);
    expect(spawnDisturbances(before, after)).toEqual([
      "out-2: 5 driver resyncs after the spawn",
      "out-3: 2 hard re-centres after the spawn",
    ]);
    const both = spawnCounters([asio("out-2", 36, 5)]);
    expect(spawnDisturbances(spawnCounters([asio("out-2", 35, 4)]), both)).toEqual([
      "out-2: 1 driver resyncs after the spawn",
      "out-2: 1 hard re-centres after the spawn",
    ]);
  });

  // #233 review: a host that restarted between the reads starts every
  // counter at 0 again — with no resync or re-centre before or after, only
  // the blocks it sent tell.
  test("a restarted host fails even with all its counters at 0", () => {
    const before = spawnCounters([asio("out-3", 0, 0, {}, 900)]);
    const restarted = spawnCounters([asio("out-3", 0, 0, {}, 40)]);
    expect(spawnDisturbances(before, restarted)).toEqual([
      "out-3: its counters went back (the ASIO host restarted?)",
    ]);
    const onwards = spawnCounters([asio("out-3", 0, 0, {}, 1050)]);
    expect(spawnDisturbances(before, onwards)).toEqual([]);
    const same = spawnCounters([asio("out-3", 0, 0, {}, 900)]);
    expect(spawnDisturbances(before, same)).toEqual([]);
  });

  test("a probe that spawned nothing fails, any other answer passes", () => {
    expect(probeSpawnFailures({ error: PROBE_NOT_SPAWNED })).toEqual([
      "the probe spawned nothing: yt-dlp is not ready yet on this server",
    ]);
    expect(probeSpawnFailures({ error: null })).toEqual([]);
    expect(probeSpawnFailures({ error: "Sign in to confirm you're not a bot" })).toEqual([]);
    expect(probeSpawnFailures({})).toEqual([]);
  });

  test("an output that stopped or whose host restarted fails", () => {
    const before = spawnCounters([asio("out-2", 35, 4), asio("out-3", 2, 0)]);
    const after = spawnCounters([asio("out-2", 0, 0), asio("out-3", 2, 0, { state: "waiting" })]);
    expect(spawnDisturbances(before, after)).toEqual([
      "out-2: its counters went back (the ASIO host restarted?)",
      "out-3 does not run after the spawn",
    ]);
    const fewerRecentres = spawnCounters([asio("out-2", 35, 3)]);
    expect(spawnDisturbances(spawnCounters([asio("out-2", 35, 4)]), fewerRecentres)).toEqual([
      "out-2: its counters went back (the ASIO host restarted?)",
    ]);
  });
});
