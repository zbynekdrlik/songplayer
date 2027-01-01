import { test, expect } from "@playwright/test";
import {
  WINDOW_BLOCKS,
  asioGateFailures,
  danteGateFailures,
  deviceLatencyFailures,
  danteGateLog,
  DANTE_LATE_TOP_BINS,
  DANTE_PUMP_SCHEDULING,
  lv1OffFailures,
  gatedAsioOutputs,
  dvsExpected,
  waitingForClock,
  asioCount,
  asioCountReading,
  parseVbanHeader,
  receiverFailures,
  type AsioTelemetry,
  type DanteTelemetry,
  type OutputStatus,
  type StoredOutput,
} from "./audio-outputs-gate";

// #233: the post-deploy gate's pure functions (`audio-outputs-gate.ts`), run in
// the mock suite: lv1's path through the output list, a VBAN receiver's
// verdict on a destination's packets, and (lane 3) an ASIO output's minute.

const lv1 = (blocks: number, over: Partial<OutputStatus> = {}): OutputStatus => ({
  id: "out-1",
  type: "vban",
  name: "lv1.lan:6980",
  enabled: true,
  state: "running",
  reason: null,
  rate: 48000,
  format: "int24",
  channels: 2,
  delay_ms: 66.667,
  latency_ms: 66.667,
  blocks_sent: blocks,
  blocks_dropped: 0,
  vban: {
    stream_name: "sp-program",
    packets_sent: blocks * 8,
    send_errors: 0,
    targets: [{ target: "lv1.lan:6980", addr: "10.77.7.31:6980", error: null }],
  },
  ...over,
});

function packet(sr: number, frames: number, bit: number, name: string, counter: number): Uint8Array {
  const b = new Uint8Array(28 + frames * 6);
  b.set([0x56, 0x42, 0x41, 0x4e, sr, frames - 1, 1, bit]);
  b.set(Array.from(name, (c) => c.charCodeAt(0)), 8);
  new DataView(b.buffer).setUint32(24, counter, true);
  return b;
}

test.describe("audio outputs gate (#233)", () => {
  test("lv1's VBAN output off and silent passes; gone passes too (#350)", () => {
    const stored: StoredOutput[] = [
      { id: "out-2", type: "vban", enabled: false, vban: { host: "lv1.lan", port: 6980 } },
      { id: "out-4", type: "dante", enabled: true },
    ];
    const off = lv1(0, { id: "out-2", state: "disabled" });
    expect(lv1OffFailures(stored, [off], [off])).toEqual([]);
    expect(lv1OffFailures([{ id: "out-4", type: "dante", enabled: true }], [], [])).toEqual([]);
    const upper: StoredOutput[] = [{ id: "out-2", type: "vban", enabled: false, vban: { host: "LV1.lan", port: 6980 } }];
    expect(lv1OffFailures(upper, [off], [off]), "the host ignoring case").toEqual([]);
  });

  test("an lv1 VBAN output still enabled, running or sending fails by name (#350)", () => {
    const on: StoredOutput[] = [{ id: "out-2", type: "vban", enabled: true, vban: { host: "lv1.lan", port: 6980 } }];
    expect(lv1OffFailures(on, [lv1(100, { id: "out-2", state: "running" })], [lv1(130, { id: "out-2", state: "running" })])).toEqual([
      "the VBAN output out-2 to lv1.lan:6980 is enabled (#350: off, lv1 is on Dante)",
      "the VBAN output out-2 is running, not disabled",
      "the VBAN output out-2 sent 30 blocks between the reads",
    ]);
    const off: StoredOutput[] = [{ id: "out-2", type: "vban", enabled: false, vban: { host: "lv1.lan", port: 6980 } }];
    expect(lv1OffFailures(off, [], [])).toEqual(["the VBAN output out-2 is not listed on GET /api/v1/program"]);
    const otherPort: StoredOutput[] = [{ id: "out-9", type: "vban", enabled: true, vban: { host: "lv1.lan", port: 6981 } }];
    expect(lv1OffFailures(otherPort, [], []), "another lv1 port is not SNV's lv1 entry").toEqual([]);
  });

  test("a VBAN header parses", () => {
    expect(parseVbanHeader(packet(4, 200, 2, "sp-e2e-96k", 7))).toEqual({
      srIndex: 4,
      subProtocol: 0,
      frames: 200,
      channels: 2,
      formatBit: 2,
      stream: "sp-e2e-96k",
      counter: 7,
    });
    expect(parseVbanHeader(new Uint8Array(10))).toBeNull();
    const notVban = packet(4, 200, 2, "x", 0);
    notVban[0] = 0x57;
    expect(parseVbanHeader(notVban)).toBeNull();
  });

  test("a contiguous 96 kHz stream passes; a wrong index or a gap fails", () => {
    const want = { srIndex: 4, frames: 200, formatBit: 2, stream: "sp-e2e-96k", minPackets: 3 };
    const good = [0, 1, 2].map((k) => packet(4, 200, 2, "sp-e2e-96k", 0xffffffff + k));
    expect(receiverFailures(good, want)).toEqual([]);
    expect(receiverFailures([packet(3, 200, 2, "sp-e2e-96k", 0), ...good.slice(1)], want)[0]).toContain(
      "a packet carries",
    );
    const gap = [
      packet(4, 200, 2, "sp-e2e-96k", 1),
      packet(4, 200, 2, "sp-e2e-96k", 3),
      packet(4, 200, 2, "sp-e2e-96k", 4),
    ];
    expect(receiverFailures(gap, want)).toEqual(["the frame counter jumps 1 -> 3"]);
    expect(receiverFailures(good.slice(0, 2), want)).toEqual(["2 packets, want at least 3"]);
    expect(receiverFailures([new Uint8Array(4), ...good], want)).toEqual(["a datagram is not VBAN"]);
  });
});

const dvs = (blocks: number, over: Partial<OutputStatus> = {}, asio: Partial<AsioTelemetry> = {}): OutputStatus => ({
  id: "out-3",
  type: "asio",
  name: "DVS",
  enabled: true,
  state: "running",
  reason: null,
  rate: 96000,
  format: "Int32LSB",
  channels: 2,
  delay_ms: 70.667,
  latency_ms: 70.7,
  min_delay_ms: 22.333,
  blocks_sent: blocks,
  blocks_dropped: 0,
  asio: {
    driver: "Dante Virtual Soundcard (x64)",
    channels: [0, 1],
    driver_rate: 96000,
    buffer_frames: 128,
    sample_type: "Int32LSB",
    ppm: 3.2,
    underruns: 0,
    late_blocks: 0,
    resets: 0,
    hard_recentres: 0,
    resyncs: 0,
    latency_ms: 70.7,
    stamp_delay_ms: 70.667,
    slew_eta_s: null,
    ...asio,
  },
  ...over,
});

test.describe("ASIO gate (#233)", () => {
  test("a minute at the driver's rate with no underrun passes", () => {
    expect(WINDOW_BLOCKS).toBe(1800);
    expect(asioGateFailures(dvs(100), dvs(1900))).toEqual([]);
    expect(asioGateFailures(dvs(100), dvs(100 + WINDOW_BLOCKS)), "exactly a minute").toEqual([]);
    expect(asioGateFailures(dvs(100), dvs(1900, {}, { ppm: -300 })), "the bound itself").toEqual([]);
    expect(asioGateFailures(dvs(100), dvs(1900, { latency_ms: 120.6 }, { slew_eta_s: 90 }))).toEqual([]);
  });

  test("each failure is named", () => {
    const bad = dvs(
      1000,
      { state: "waiting", reason: "the driver asked for a reset", rate: 48000, latency_ms: 0 },
      { underruns: 4, late_blocks: 3, resets: 1, hard_recentres: 2, ppm: 301 },
    );
    expect(asioGateFailures(dvs(100), bad)).toEqual([
      "the ASIO output is waiting (the driver asked for a reset)",
      "it runs at 48000 Hz, the driver at 96000 Hz",
      "4 underruns in the window",
      "3 late blocks in the window",
      "the driver was reopened 1 times in the window",
      "2 hard re-centres in the window",
      "its correction is 301 ppm (bound 300)",
      "its latency is 0 ms, its delay 70.667 ms",
      "only 900 blocks in the window, want 1800",
    ]);
    expect(asioGateFailures(dvs(100), dvs(1899))).toEqual(["only 1799 blocks in the window, want 1800"]);
    expect(asioGateFailures(dvs(100), dvs(1900, { latency_ms: 1000 }))).toEqual([
      "its latency is 1000 ms, its delay 70.667 ms",
    ]);
    expect(asioGateFailures(dvs(100), dvs(1900, { state: "opening" }))).toEqual(["the ASIO output is opening"]);
  });

  // #233 review round 2: a hard re-centre is the owner's "fault" (a faded
  // skip or insert); the gate fails on one inside the minute, never on the
  // ones before it.
  test("a hard re-centre inside the minute fails, an earlier one does not", () => {
    const hard = (n: number) => ({ hard_recentres: n });
    expect(asioGateFailures(dvs(100, {}, hard(3)), dvs(1900, {}, hard(3)))).toEqual([]);
    expect(asioGateFailures(dvs(100, {}, hard(3)), dvs(1900, {}, hard(4)))).toEqual([
      "1 hard re-centres in the window",
    ]);
  });

  test("an output with no ASIO telemetry, or a driver at no rate, fails", () => {
    const none = dvs(1900);
    delete none.asio;
    expect(asioGateFailures(dvs(100), none)).toEqual(["no ASIO telemetry"]);
    expect(asioGateFailures(dvs(100), dvs(1900, { rate: 0 }, { driver_rate: 0 }))).toEqual([
      "it runs at 0 Hz, the driver at 0 Hz",
    ]);
  });

  // The owner's ruling (#233, 8.10.2026): at PP, DVS opens but gives no
  // clock while PP's network has no Dante PTP clock; its enabled output
  // waits, calmly, and a box that expects no ASIO output
  // (SP_ASIO_OUTPUTS_EXPECTED "0") must not fail on it. Any other waiting
  // reason, a disabled entry and a VBAN output keep their old treatment.
  test("an output waiting for its driver's clock is not counted or measured", () => {
    const vban = lv1(10);
    const off = dvs(10, { id: "out-4", enabled: false });
    const noClock = dvs(10, { id: "out-5", state: "waiting", reason: "the driver gives no clock" }, {
      reason_code: "no_clock",
    });
    const reset = dvs(10, { id: "out-6", state: "waiting" }, { reason_code: "reset" });
    const ids = (list: OutputStatus[]) => gatedAsioOutputs(list).map((o) => o.id);
    expect(ids([vban, off, noClock]), "PP: nothing to gate").toEqual([]);
    expect(ids([vban, dvs(10), noClock, reset, off])).toEqual(["out-3", "out-6"]);
    expect(ids([dvs(10, {}, { reason_code: "no_clock" })]), "a running one is gated").toEqual(["out-3"]);
  });

  // Review round 10: the outputs the gate leaves out for waiting on their
  // clock are named, so a box expecting one (SNV) that fails on a count of 0
  // says that its DVS waits for a clock, not that it has no output.
  test("the outputs waiting for their driver's clock are named", () => {
    const noClock = dvs(10, { id: "out-5", state: "waiting" }, { reason_code: "no_clock" });
    const off = dvs(10, { id: "out-4", enabled: false, state: "waiting" }, { reason_code: "no_clock" });
    const reset = dvs(10, { id: "out-6", state: "waiting" }, { reason_code: "reset" });
    const ids = (list: OutputStatus[]) => waitingForClock(list).map((o) => o.id);
    expect(ids([lv1(10), dvs(10), noClock, off, reset])).toEqual(["out-5"]);
    expect(ids([lv1(10), dvs(10)])).toEqual([]);
  });

  // #229 (the owner's ruling, 9.11.2026): PP's SoundGrid with its network
  // off takes audio ~2.9 % off its rate; the output waits calmly, reason
  // `clock_off_rate`, like a driver with no clock: named, never measured.
  test("an output whose card runs off its rate waits like one with no clock", () => {
    const offRate = dvs(10, { id: "out-2", state: "waiting" }, { reason_code: "clock_off_rate" });
    const running = dvs(10, {}, { reason_code: "clock_off_rate" });
    expect(waitingForClock([lv1(10), offRate, running]).map((o) => o.id)).toEqual(["out-2"]);
    expect(gatedAsioOutputs([lv1(10), offRate, running]).map((o) => o.id)).toEqual(["out-3"]);
  });

  // #229 (ROZHODNUTÉ 11.11.2026, PP deploy 43001397048): an output in a calm
  // clock wait is an enabled output behaving correctly while its device or
  // network is off: it counts toward SP_ASIO_OUTPUTS_EXPECTED, is named and is
  // not measured; the running ones are measured as before.
  test("an output in a calm clock wait counts toward the expected outputs, unmeasured", () => {
    const offRate = dvs(10, { id: "out-2", state: "waiting" }, { reason_code: "clock_off_rate" });
    const noClock = dvs(10, { id: "out-5", state: "waiting" }, { reason_code: "no_clock" });
    const pp = [lv1(10), offRate, dvs(10)];
    expect(asioCount(pp, true), "PP: SoundGrid off, Dante running").toEqual({
      counted: 2,
      measured: ["out-3"],
      waiting: ["out-2 (clock_off_rate)"],
    });
    expect(asioCountReading(pp, 2, true)).toBe(2);
    expect(asioCount([offRate, noClock], true)).toEqual({
      counted: 2,
      measured: [],
      waiting: ["out-2 (clock_off_rate)", "out-5 (no_clock)"],
    });
  });

  test("any other output state, a disabled entry or a missing output still fails the count", () => {
    const offRate = dvs(10, { id: "out-2", state: "waiting" }, { reason_code: "clock_off_rate" });
    const reset = dvs(10, { id: "out-6", state: "waiting" }, { reason_code: "reset" });
    const off = dvs(10, { id: "out-4", enabled: false, state: "disabled" });
    // A waiting output with another reason is measured: the running poll fails on it.
    expect(asioCount([reset, offRate], true)).toEqual({
      counted: 2,
      measured: ["out-6"],
      waiting: ["out-2 (clock_off_rate)"],
    });
    expect(asioCount([lv1(10), off, offRate], true).counted, "a disabled entry counts nothing").toBe(1);
    expect(asioCountReading([lv1(10), offRate], 2, true), "out-3 missing").toBe(
      "1 (measured: none; waiting for a clock: out-2 (clock_off_rate))",
    );
    expect(asioCountReading([dvs(10)], 2, true)).toBe("1 (measured: out-3; waiting for a clock: none)");
  });

  // #229 review F1 (11.11.2026): the calm wait counts only on a box that
  // allows it (SP_ASIO_CLOCK_WAIT_OK, set by deploy-pp.yml alone: PP's
  // SoundGrid network is off outside services). On resolume-snv a DVS or
  // native Dante output with no clock is a fault: it counts nothing, is still
  // named, and the deploy fails.
  test("a calm clock wait counts nothing on a box that does not allow it", () => {
    const noClock = dvs(10, { id: "out-4", state: "waiting" }, { reason_code: "no_clock" });
    expect(asioCount([noClock], false)).toEqual({
      counted: 0,
      measured: [],
      waiting: ["out-4 (no_clock)"],
    });
    expect(asioCountReading([noClock], 1, false)).toBe(
      "0 (measured: none; waiting for a clock: out-4 (no_clock))",
    );
    expect(asioCountReading([dvs(10)], 1, false)).toBe(1);
  });

  // #289 step 4: the measured latency is the delay from the stamp.
  // While the ratio drains a late start (`slew_eta_s`) it may be 50 ms off;
  // with nothing left to drain it is at its delay.
  test("the latency is the entry's delay, within 3 ms once nothing drains", () => {
    const at = (latency_ms: number, stamp_delay_ms: number | null = 120) =>
      dvs(1900, { latency_ms, min_delay_ms: 22.333 }, { stamp_delay_ms, slew_eta_s: null });
    expect(asioGateFailures(dvs(100), at(119.8))).toEqual([]);
    expect(asioGateFailures(dvs(100), at(123))).toEqual([]);
    expect(asioGateFailures(dvs(100), at(117))).toEqual([]);
    expect(asioGateFailures(dvs(100), at(123.1))).toEqual(["its latency is 123.1 ms, its delay 120 ms"]);
    expect(asioGateFailures(dvs(100), at(116.9))).toEqual(["its latency is 116.9 ms, its delay 120 ms"]);
    // The device's own 15 ms not counted.
    expect(asioGateFailures(dvs(100), at(135))).toEqual(["its latency is 135 ms, its delay 120 ms"]);
    // The servo rests within half a callback: a card of 512 at 48 kHz gets 7.3.
    const big = (latency_ms: number) =>
      dvs(1900, { latency_ms, rate: 48000 }, { stamp_delay_ms: 120, driver_rate: 48000, buffer_frames: 512 });
    expect(asioGateFailures(dvs(100), big(127.3))).toEqual([]);
    expect(asioGateFailures(dvs(100), big(127.4))).toEqual(["its latency is 127.4 ms, its delay 120 ms"]);
    // A server that reports no `slew_eta_s` at all drains nothing.
    expect(asioGateFailures(dvs(100), dvs(1900, { latency_ms: 74 }, { slew_eta_s: undefined }))).toEqual([
      "its latency is 74 ms, its delay 70.667 ms",
    ]);
  });

  test("the latency is the entry's delay, within 50 ms while a lag drains", () => {
    const at = (latency_ms: number, stamp_delay_ms: number | null = 120, min_delay_ms: number | null = 22.333) =>
      dvs(1900, { latency_ms, min_delay_ms }, { stamp_delay_ms, slew_eta_s: 120 });
    expect(asioGateFailures(dvs(100), at(119.8))).toEqual([]);
    expect(asioGateFailures(dvs(100), at(170))).toEqual([]);
    expect(asioGateFailures(dvs(100), at(70))).toEqual([]);
    // The hidden two slots + the device back on top of it.
    expect(asioGateFailures(dvs(100), at(204.3))).toEqual(["its latency is 204.3 ms, its delay 120 ms"]);
    expect(asioGateFailures(dvs(100), at(69.9))).toEqual(["its latency is 69.9 ms, its delay 120 ms"]);
    // Too short a delay plays at the least one.
    expect(asioGateFailures(dvs(100), at(100, 0, 100))).toEqual([]);
    expect(asioGateFailures(dvs(100), at(40, 0, null))).toEqual([]);
    // An entry from before that never found its delay.
    expect(asioGateFailures(dvs(100), at(84.3, null))).toEqual([
      "its delay does not count from the stamp yet (stamp_delay_ms is null)",
    ]);
  });
});

test("a native Dante output is gated like an ASIO one (#285)", () => {
  const dante = { id: "out-4", type: "dante", enabled: true, state: "running" } as OutputStatus;
  const off = { ...dante, id: "out-5", enabled: false } as OutputStatus;
  expect(gatedAsioOutputs([dante, off]).map((o) => o.id)).toEqual(["out-4"]);
});

// #285 (design 6809328088): the native Dante output's stack figures over
// the ASIO gate's minute. `late_bins` at dstack's edges: < 0.25, 0.5, 1, 2,
// 5 ms, then 5 ms or more; the last two are 2 ms or more late.
const danteFigures = (over: Partial<DanteTelemetry> = {}): DanteTelemetry => ({
  clock_ready: true,
  live_flows: 1,
  late_bins: [1000, 20, 3, 1, 0, 0],
  late_max_us: 2400,
  send_max_us: 90,
  pump_late: 2,
  pump_missed: 0,
  pump_overruns: 1,
  pump_rebootstraps: 1,
  pump_rebootstraps_late: 1,
  pump_rebootstraps_clock_back: 0,
  pump_rebootstraps_reanchor: 0,
  pump_rebootstraps_retime: 0,
  wake_behind_max_us: 7400,
  wake_behind_minute_max_us: 300,
  wake_behind_buckets: [9000, 40, 3, 1, 1, 0, 0, 0],
  late_wakes: 1,
  late_wakes_recent: [{ unix_ms: 1_794_611_534_391, behind_us: 7400, rebootstrap: true }],
  threads: [
    { thread: "pump", scheduling: "mmcss_high", mmcss_task: 2 },
    { thread: "tx", scheduling: "mmcss_high", mmcss_task: 3 },
  ],
  ...over,
});
const out4 = (blocks: number, dante: DanteTelemetry | undefined): OutputStatus => ({
  ...dvs(blocks, { id: "out-4", type: "dante", name: "Dante" }, { driver: "SongPlayer", driver_rate: 48000 }),
  rate: 48000,
  ...(dante ? { dante } : {}),
});

test.describe("Dante gate (#285)", () => {
  test("a clean minute passes, its late maximum is not gated", () => {
    expect(DANTE_LATE_TOP_BINS).toBe(2);
    const later = danteFigures({ late_bins: [90_000, 900, 40, 9, 0, 0], late_max_us: 9_000, send_max_us: 900 });
    expect(danteGateFailures(out4(100, danteFigures()), out4(1900, later))).toEqual([]);
    // Only the bins under 2 ms grew, by one packet each.
    const one = danteFigures({ late_bins: [1001, 21, 4, 2, 0, 0] });
    expect(danteGateFailures(out4(100, danteFigures()), out4(1900, one))).toEqual([]);
    // Packets already late before the minute stand as they were.
    const before = danteFigures({ late_bins: [1000, 20, 3, 1, 4, 2] });
    const after = danteFigures({ late_bins: [5000, 20, 3, 1, 4, 2] });
    expect(danteGateFailures(out4(100, before), out4(1900, after))).toEqual([]);
    // A gate run with the asio gate: the same output passes both.
    expect(asioGateFailures(out4(100, danteFigures()), out4(1900, later))).toEqual([]);
  });

  test("an output of another type is not judged", () => {
    expect(danteGateFailures(dvs(100), dvs(1900))).toEqual([]);
    const vban = lv1(130, { dante: danteFigures({ clock_ready: false }) });
    expect(danteGateFailures(lv1(100), vban)).toEqual([]);
  });

  test("a running Dante output with no figures fails, naming it and the read", () => {
    const bins = danteFigures({ late_bins: [2000, 20, 3, 1, 0, 0] });
    expect(danteGateFailures(out4(100, undefined), out4(1900, bins))).toEqual([
      "Dante output out-4: no Dante figures (outputs[i].dante) at the first read",
    ]);
    expect(danteGateFailures(out4(100, danteFigures()), out4(1900, undefined))).toEqual([
      "Dante output out-4: no Dante figures (outputs[i].dante) at the second read",
    ]);
    expect(danteGateFailures(out4(100, undefined), out4(1900, undefined))).toEqual([
      "Dante output out-4: no Dante figures (outputs[i].dante) at the first and second read",
    ]);
  });

  test("the clock must be ready at both reads", () => {
    const sent = danteFigures({ late_bins: [2000, 20, 3, 1, 0, 0] });
    expect(danteGateFailures(out4(100, danteFigures({ clock_ready: false })), out4(1900, sent))).toEqual([
      "Dante output out-4: clock_ready false -> true, want true at both reads",
    ]);
    expect(
      danteGateFailures(out4(100, danteFigures()), out4(1900, { ...sent, clock_ready: false })),
    ).toEqual(["Dante output out-4: clock_ready true -> false, want true at both reads"]);
  });

  test("a receiver must hold a flow", () => {
    const sent = danteFigures({ late_bins: [2000, 20, 3, 1, 0, 0] });
    expect(danteGateFailures(out4(100, danteFigures()), out4(1900, { ...sent, live_flows: 0 }))).toEqual([
      "Dante output out-4: live_flows 1 -> 0, want at least 1",
    ]);
    expect(danteGateFailures(out4(100, danteFigures({ live_flows: 0 })), out4(1900, sent))).toEqual([]);
  });

  test("packets must go out in the minute", () => {
    expect(danteGateFailures(out4(100, danteFigures()), out4(1900, danteFigures()))).toEqual([
      "Dante output out-4: packets sent (late_bins sum) 1024 -> 1024, want growth",
    ]);
    // A device rebuilt in the minute counts from 0 again: no growth.
    const fresh = danteFigures({ late_bins: [500, 0, 0, 0, 0, 0] });
    expect(danteGateFailures(out4(100, danteFigures()), out4(1900, fresh))).toEqual([
      "Dante output out-4: packets sent (late_bins sum) 1024 -> 500, want growth",
    ]);
  });

  test("packets 2 ms or more late are logged, never a failure (FOH at 10 ms reads them on time)", () => {
    // #285, dev CI 43124069179: under the E2E's load out-4 sent 71 packets
    // 2-5 ms late and 1 over 5 ms in 17 min while FOH read late 0; the
    // ledger counts only pump_missed as a loss (audio-faults.md).
    const base = danteFigures();
    const later = danteFigures({ late_bins: [2000, 20, 3, 1, 2, 3] });
    expect(danteGateFailures(out4(100, base), out4(1900, later))).toEqual([]);
    expect(danteGateLog(out4(100, base), out4(1900, later))).toBe(
      "Dante output out-4: packets 2 ms or more late 0 -> 5, pump_late 2 -> 2, pump_overruns 1 -> 1; " +
        "rebootstraps 1 -> 1 (late 1, clock_back 0, reanchor 0, retime 0), wake_behind_max_us 7400, minute max 300, buckets [9000,40,3,1,1,0,0,0], late_wakes 1 -> 1 [], pump mmcss_high (mmcss_task 2)",
    );
  });

  test("bins that change shape between the reads fail", () => {
    const short = danteFigures({ late_bins: [5000, 20] });
    expect(danteGateFailures(out4(100, danteFigures()), out4(1900, short))).toEqual([
      "Dante output out-4: late_bins [1000,20,3,1,0,0] -> [5000,20], want the same bins at both reads",
    ]);
    const one = (late_bins: number[]) => danteFigures({ late_bins });
    expect(danteGateFailures(out4(100, one([10])), out4(1900, one([20])))).toEqual([
      "Dante output out-4: late_bins [10] -> [20], want the same bins at both reads",
    ]);
  });

  test("only a missed pump block fails; late and overrun pump blocks are logged", () => {
    const sent = { late_bins: [2000, 20, 3, 1, 0, 0] };
    const after = danteFigures({ ...sent, pump_late: 3, pump_missed: 1, pump_overruns: 4 });
    expect(danteGateFailures(out4(100, danteFigures()), out4(1900, after))).toEqual([
      "Dante output out-4: pump_missed 0 -> 1",
    ]);
    expect(danteGateLog(out4(100, danteFigures()), out4(1900, after))).toBe(
      "Dante output out-4: packets 2 ms or more late 0 -> 0, pump_late 2 -> 3, pump_overruns 1 -> 4; " +
        "rebootstraps 1 -> 1 (late 1, clock_back 0, reanchor 0, retime 0), wake_behind_max_us 7400, minute max 300, buckets [9000,40,3,1,1,0,0,0], late_wakes 1 -> 1 [], pump mmcss_high (mmcss_task 2)",
    );
  });

  test("a device announced under another name fails (#424)", () => {
    const sent = { late_bins: [2000, 20, 3, 1, 0, 0] };
    // #424: under another name no receiver finds it.
    const renamed = danteFigures({ ...sent, mdns_renamed: ["songplayer-snv (2).local."] });
    expect(danteGateFailures(out4(100, danteFigures()), out4(1900, renamed))).toEqual([
      "Dante output out-4: announced as songplayer-snv (2).local., want its own name",
    ]);
    const before = danteFigures({ mdns_renamed: ["songplayer-snv (2).local."] });
    expect(danteGateFailures(out4(100, before), out4(1900, danteFigures({ ...sent, mdns_renamed: [] })))).toEqual([]);
  });

  test("packets the stack refused after their retries fail: they are lost (#411)", () => {
    const sent = { late_bins: [2000, 20, 3, 1, 0, 0] };
    const before = danteFigures({ tx_send_errors: 7 });
    expect(danteGateFailures(out4(100, before), out4(1900, danteFigures({ ...sent, tx_send_errors: 7 })))).toEqual([]);
    expect(danteGateFailures(out4(100, before), out4(1900, danteFigures({ ...sent, tx_send_errors: 919 })))).toEqual([
      "Dante output out-4: tx_send_errors 7 -> 919 (packets lost)",
    ]);
  });

  test("the pump must run above ordinary programs: MMCSS at HIGH, or realtime where MMCSS is off (#325, #448)", () => {
    expect(DANTE_PUMP_SCHEDULING).toEqual(["mmcss_high", "realtime"]);
    const sent = { late_bins: [2000, 20, 3, 1, 0, 0] };
    const tx = { thread: "tx", scheduling: "mmcss_high", mmcss_task: 3 };
    for (const scheduling of ["highest", "mmcss_joined_priority_refused", "normal", "refused"]) {
      const pump = { thread: "pump", scheduling, mmcss_task: null };
      const after = danteFigures({ ...sent, threads: [pump, tx] });
      expect(danteGateFailures(out4(100, danteFigures()), out4(1900, after))).toEqual([
        `Dante output out-4: pump scheduling ${scheduling}, want mmcss_high or realtime`,
      ]);
    }
    const lifted = { thread: "pump", scheduling: "realtime", mmcss_task: null };
    expect(
      danteGateFailures(out4(100, danteFigures()), out4(1900, danteFigures({ ...sent, threads: [lifted, tx] }))),
    ).toEqual([]);
    // Only the pump's line counts: a TX thread at mmcss_high is no pump.
    for (const threads of [[tx], [], undefined]) {
      const after = danteFigures({ ...sent, threads });
      expect(danteGateFailures(out4(100, danteFigures()), out4(1900, after))).toEqual([
        "Dante output out-4: pump scheduling not listed, want mmcss_high or realtime",
      ]);
    }
    // The second read decides: a first read before the pump listed itself passes.
    const early = danteFigures({ threads: [] });
    expect(danteGateFailures(out4(100, early), out4(1900, danteFigures(sent)))).toEqual([]);
  });

  test("the pump's wakes in the minute are logged with their UTC (#325)", () => {
    const sent = { late_bins: [2000, 20, 3, 1, 0, 0] };
    const old = { unix_ms: 1_794_611_534_391, behind_us: 7400, rebootstrap: true };
    const after = danteFigures({
      ...sent,
      pump_rebootstraps: 3,
      pump_rebootstraps_late: 2,
      pump_rebootstraps_clock_back: 1,
      wake_behind_minute_max_us: null,
      late_wakes: 3,
      late_wakes_recent: [
        old,
        { unix_ms: 1_794_611_600_000, behind_us: 2100, rebootstrap: false },
        { unix_ms: 1_794_611_601_500, behind_us: 8000, rebootstrap: true },
      ],
      threads: [{ thread: "pump", scheduling: "highest", mmcss_task: null }],
    });
    expect(danteGateLog(out4(100, danteFigures()), out4(1900, after))).toBe(
      "Dante output out-4: packets 2 ms or more late 0 -> 0, pump_late 2 -> 2, pump_overruns 1 -> 1; " +
        "rebootstraps 1 -> 3 (late 2, clock_back 1, reanchor 0, retime 0), wake_behind_max_us 7400, " +
        "minute max null, buckets [9000,40,3,1,1,0,0,0], late_wakes 1 -> 3 " +
        "[2026-11-13T23:13:20.000Z 2100 us, 2026-11-13T23:13:21.500Z 8000 us rebootstrap], " +
        "pump highest (mmcss_task null)",
    );
    // A server before #325 serves none of it: the log says so, never a crash.
    const bare: DanteTelemetry = {
      clock_ready: true,
      live_flows: 1,
      late_bins: [1, 0, 0, 0, 0, 0],
      late_max_us: 1,
      send_max_us: 1,
      pump_late: 0,
      pump_missed: 0,
      pump_overruns: 0,
    };
    expect(danteGateLog(out4(100, bare), out4(1900, bare))).toBe(
      "Dante output out-4: packets 2 ms or more late 0 -> 0, pump_late 0 -> 0, pump_overruns 0 -> 0; " +
        "rebootstraps ? -> ? (late ?, clock_back ?, reanchor ?, retime ?), wake_behind_max_us ?, " +
        "minute max ?, buckets [], late_wakes ? -> ? [], pump not listed",
    );
  });

  test("the minute's late wakes are taken by count, never by their time (#325 review)", () => {
    const wake = (unix_ms: number, behind_us: number) => ({ unix_ms, behind_us, rebootstrap: false });
    const tail = (b: Partial<DanteTelemetry>, a: Partial<DanteTelemetry> = {}) =>
      danteGateLog(out4(100, danteFigures(a)), out4(1900, danteFigures(b))).split("late_wakes ")[1];
    // A first read with an empty ring: only the one wake that came is the minute's.
    const ring = [wake(1_794_611_534_391, 7400), wake(1_794_611_600_000, 2100)];
    expect(tail({ late_wakes: 2, late_wakes_recent: ring }, { late_wakes: 1, late_wakes_recent: [] })).toBe(
      "1 -> 2 [2026-11-13T23:13:20.000Z 2100 us], pump mmcss_high (mmcss_task 2)",
    );
    // The wall stepped back: a newer wake with an older time is still the minute's.
    const back = [wake(1_794_611_600_000, 2100), wake(1_794_611_590_000, 3000)];
    expect(tail({ late_wakes: 3, late_wakes_recent: back }, { late_wakes: 2, late_wakes_recent: back.slice(0, 1) })).toBe(
      "2 -> 3 [2026-11-13T23:13:10.000Z 3000 us], pump mmcss_high (mmcss_task 2)",
    );
    // A device rebuilt in the minute counts from 0: its own wakes, at most the ring.
    expect(tail({ late_wakes: 1, late_wakes_recent: [wake(1_794_611_600_000, 2100)] }, { late_wakes: 5 })).toBe(
      "5 -> 1 [2026-11-13T23:13:20.000Z 2100 us], pump mmcss_high (mmcss_task 2)",
    );
    // More wakes than the ring holds: the whole ring, never more.
    expect(tail({ late_wakes: 40, late_wakes_recent: ring }, { late_wakes: 0 })).toBe(
      "0 -> 40 [2026-11-13T23:12:14.391Z 7400 us, 2026-11-13T23:13:20.000Z 2100 us], " +
        "pump mmcss_high (mmcss_task 2)",
    );
    // No growth: none, whatever the ring holds.
    expect(tail({ late_wakes: 2, late_wakes_recent: ring }, { late_wakes: 2 })).toBe(
      "2 -> 2 [], pump mmcss_high (mmcss_task 2)",
    );
  });

  test("a non-Dante output or missing figures log nothing", () => {
    expect(danteGateLog(dvs(100), dvs(1900))).toBe("");
    expect(danteGateLog(out4(100, undefined), out4(1900, danteFigures()))).toBe("");
  });

  test("every failure at once is listed", () => {
    const bad = danteFigures({
      clock_ready: false,
      live_flows: 0,
      late_bins: [1000, 20, 3, 1, 0, 0],
      pump_missed: 7,
      threads: [],
    });
    expect(danteGateFailures(out4(100, danteFigures()), out4(1900, bad))).toEqual([
      "Dante output out-4: clock_ready true -> false, want true at both reads",
      "Dante output out-4: live_flows 1 -> 0, want at least 1",
      "Dante output out-4: packets sent (late_bins sum) 1024 -> 1024, want growth",
      "Dante output out-4: pump_missed 0 -> 7",
      "Dante output out-4: pump scheduling not listed, want mmcss_high or realtime",
    ]);
  });
});

test.describe("device latency (#289 step 0)", () => {
  test("a running ASIO or Dante output reports its device's latency, a VBAN output none", () => {
    expect(deviceLatencyFailures(dvs(100, { device_latency_ms: 1.3333 }))).toEqual([]);
    expect(deviceLatencyFailures(dvs(100, { device_latency_ms: 0 })), "a driver reporting none").toEqual([]);
    expect(deviceLatencyFailures(lv1(100, { device_latency_ms: null }))).toEqual([]);
    expect(deviceLatencyFailures(lv1(100)), "absent reads as none").toEqual([]);
    expect(
      deviceLatencyFailures(dvs(100, { state: "waiting", device_latency_ms: null })),
      "not running: never opened yet",
    ).toEqual([]);
  });

  test("each failure is named", () => {
    expect(deviceLatencyFailures(dvs(100, { device_latency_ms: null }))).toEqual([
      "asio output out-3: device_latency_ms null, want the device's latency in ms",
    ]);
    expect(deviceLatencyFailures(dvs(100, { device_latency_ms: undefined }))).toEqual([
      "asio output out-3: device_latency_ms undefined, want the device's latency in ms",
    ]);
    expect(deviceLatencyFailures(dvs(100, { device_latency_ms: -1 }))).toEqual([
      "asio output out-3: device_latency_ms -1, want the device's latency in ms",
    ]);
    expect(deviceLatencyFailures(lv1(100, { device_latency_ms: 2.7 }))).toEqual([
      "VBAN output out-1: device_latency_ms 2.7, want null",
    ]);
  });
});

test("DVS is expected only where an enabled ASIO output plays on it (#332)", () => {
  const o = (type: string, enabled: boolean, driver?: string) =>
    ({ id: "x", type, enabled, asio: driver ? { driver } : undefined }) as unknown as OutputStatus;
  expect(dvsExpected([o("dante", true)])).toBe(false);
  expect(dvsExpected([o("asio", true, "Waves SoundGrid ASIO")])).toBe(false);
  expect(dvsExpected([o("asio", false, "Dante Virtual Soundcard (x64)")])).toBe(false);
  expect(dvsExpected([o("vban", true), o("asio", true, "Dante Virtual Soundcard (x64)")])).toBe(true);
  expect(dvsExpected([])).toBe(false);
});
