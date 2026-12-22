/**
 * Unit tests for the A/V gate's recorder decisions (#415). Runs in the ubuntu
 * mock suite (playwright.config.ts). No browser, no box.
 */

import { test, expect } from "@playwright/test";
import {
  DANTE_SUBNET,
  classifyRecorderRun,
  recorderArgs,
  recorderTarget,
  takeVerdict,
} from "./av-sync-recorder";

const TARGET = { source: "RESOLUME-SNV (SP-program)", url: "10.77.9.201:5961" };

const listed = (state: string, more = {}) => ({
  source: 7,
  health: { connections: 0 },
  ndi: { discoverable: { state, expected: TARGET.source, address: TARGET.url, ...more } },
});

const NO_FAULT = { missing: 0, short: 0, doubled: 0, out_of_order: 0, off_grid: 0 };
const report = (more = {}) =>
  JSON.stringify({
    status: "clean",
    reason: null,
    off_subnet: DANTE_SUBNET,
    endpoint_reads: 22,
    picture: NO_FAULT,
    sound: NO_FAULT,
    receiver: { video_dropped: 0, audio_dropped: 0 },
    faults: [],
    ...more,
  });

test.describe("A/V gate recorder (#415)", () => {
  test("the target is the name and address SongPlayer's own check lists", () => {
    expect(recorderTarget(listed("discoverable"))).toEqual(TARGET);
  });

  test("a source that is not listed where it should be is a named failure", () => {
    expect(() => recorderTarget(listed("on_dante_network"))).toThrow(/Dante network/);
    expect(() => recorderTarget(listed("not_discoverable"))).toThrow(/not discoverable/);
    expect(() => recorderTarget({ source: 7, health: { connections: 0 } })).toThrow(
      /sends no ndi.discoverable/,
    );
    expect(() => recorderTarget(listed("discoverable", { address: null }))).toThrow(
      /name or address is missing/,
    );
  });

  test("the recorder is told the length, its bound and the network to stay off", () => {
    expect(recorderArgs(TARGET, "C:\\t\\take1.mkv", 20, 50)).toEqual([
      "--source", "RESOLUME-SNV (SP-program)",
      "--url", "10.77.9.201:5961",
      "--seconds", "20",
      "--max-seconds", "50",
      "--off-subnet", "10.77.7.0/24",
      "--out", "C:\\t\\take1.mkv",
    ]); // prettier-ignore
  });

  test("a clean run records", () => {
    expect(classifyRecorderRun(0, report()).status).toBe("clean");
  });

  test("a run that cannot record names the recorder's reason", () => {
    const run = classifyRecorderRun(
      2,
      report({ status: "failed", reason: "connected, but no sound came within 15 s" }),
    );
    expect(run.status).toBe("failed");
    expect(run.detail).toContain("no sound came within 15 s");
  });

  test("no report, or one the exit code contradicts, is a failure", () => {
    expect(classifyRecorderRun(64, "").status).toBe("failed");
    expect(classifyRecorderRun(null, "").detail).toContain("no report");
    expect(classifyRecorderRun(1, report()).detail).toContain("disagrees with exit 1");
    expect(classifyRecorderRun(0, JSON.stringify({ status: "toString" })).status).toBe("failed");
  });

  test("a recording without the Dante proof is refused", () => {
    for (const more of [{ off_subnet: null }, { endpoint_reads: 0 }, { off_subnet: "10.0.0.0/8" }]) {
      const run = classifyRecorderRun(0, report(more));
      expect(run.status).toBe("failed");
      expect(run.detail).toContain(DANTE_SUBNET);
    }
  });

  test("stamp faults are counted by side, with the first one's time", () => {
    const run = classifyRecorderRun(
      1,
      report({
        status: "faults",
        reason: "3 stamp faults",
        picture: { ...NO_FAULT, missing: 2 },
        sound: { ...NO_FAULT, doubled: 1 },
        receiver: { video_dropped: 2, audio_dropped: 0 },
        faults: [{ t_s: 5.6666667, side: "picture", kind: "missing" }],
      }),
    );
    expect(run.status).toBe("faults");
    expect(run.detail).toBe(
      "SP-program's stamps: picture: 2 missing; sound: 1 doubled; first picture missing at 5.667 s; " +
        "the recorder's own receiver dropped 2 pictures, 0 sound blocks, its downscale lost 0 pictures",
    );
  });

  test("a stamp fault fails the take whatever the analysis says, and is never retaken", () => {
    const faults = { status: "faults" as const, excuse: null, detail: "picture: 1 missing" };
    const pass = { status: "pass" as const, detail: "pass (A/V 3 ms)", retakeable: false };
    const still = { status: "cannot_measure" as const, detail: "a still picture", retakeable: true };
    expect(takeVerdict(faults, pass)).toEqual({
      status: "fail",
      detail: "FAIL: picture: 1 missing (analysis: pass (A/V 3 ms))",
      retakeable: false,
    });
    expect(takeVerdict(faults, still)!.retakeable).toBe(false);
    // The song changed: nothing to compare, the fault still counts.
    expect(takeVerdict(faults, null)!.status).toBe("fail");

    const clean = { status: "clean" as const, excuse: null, detail: "" };
    expect(takeVerdict(clean, pass)).toEqual(pass);
    expect(takeVerdict(clean, still)).toEqual(still);
    expect(takeVerdict(clean, null)).toBeNull();
  });

  const LEFT = { picture_missing: 0, sound_missing: 0, other: 0 };
  const faulty = (more: object) =>
    classifyRecorderRun(1, report({ status: "faults", picture: { ...NO_FAULT, missing: 2 }, ...more }));

  test("frames the recorder lost itself make the take unmeasurable, and it is retaken", () => {
    const left = { ...LEFT, picture_missing: 2 };
    for (const receiver of [
      { video_dropped: 2 },
      { queue_dropped: 2 },
      { video_dropped: 1, queue_dropped: 1 },
    ]) {
      const verdict = takeVerdict(faulty({ left, receiver }), null)!;
      expect(verdict.status).toBe("cannot_measure");
      expect(verdict.retakeable).toBe(true);
      expect(verdict.detail).toContain("the recorder lost frames itself; SP-program's stamps:");
    }
    const sound = faulty({ left: { ...LEFT, sound_missing: 1 }, receiver: { audio_dropped: 1 } });
    expect(takeVerdict(sound, null)!.retakeable).toBe(true);
  });

  test("a loss of the recorder's excuses no fault it cannot have made", () => {
    for (const more of [
      // No loss at all.
      { left: { ...LEFT, picture_missing: 2 } },
      // More missing than lost, or lost on the other side.
      { left: { ...LEFT, picture_missing: 2 }, receiver: { video_dropped: 1 } },
      { left: { ...LEFT, picture_missing: 2 }, receiver: { audio_dropped: 2 } },
      { left: { ...LEFT, sound_missing: 1 }, receiver: { video_dropped: 9, queue_dropped: 9 } },
      // A lost frame is missing; it is never doubled or short.
      { left: { ...LEFT, picture_missing: 1, other: 1 }, receiver: { video_dropped: 9 } },
      // A report that does not say what is left.
      { receiver: { video_dropped: 9 } },
    ]) {
      const verdict = takeVerdict(faulty(more), null)!;
      expect(verdict.status, JSON.stringify(more)).toBe("fail");
      expect(verdict.retakeable).toBe(false);
    }
  });

  test("a clock step of the fleet is named and the take is retaken", () => {
    const clock_steps = [{ t_s: 5.6666667, ms: 260.3 }];
    const verdict = takeVerdict(faulty({ clock_steps, left: LEFT }), null)!;
    expect(verdict.status).toBe("cannot_measure");
    expect(verdict.retakeable).toBe(true);
    expect(verdict.detail).toContain(
      "the fleet's clock stepped by +260.3 ms at 5.667 s (picture and sound jumped alike); SP-program's",
    );
    const back = faulty({ clock_steps: [{ t_s: 1, ms: -51 }], left: LEFT });
    expect(back.excuse).toContain("stepped by -51.0 ms at 1.000 s");
  });

  test("a fault beside the clock step still fails the take", () => {
    const clock_steps = [{ t_s: 5, ms: 260.3 }];
    const left = { ...LEFT, sound_missing: 1 };
    expect(takeVerdict(faulty({ clock_steps, left }), null)!.status).toBe("fail");
    const lost = faulty({ clock_steps, left, receiver: { audio_dropped: 1 } });
    expect(lost.excuse).toContain("clock stepped");
    expect(lost.excuse).toContain("the recorder lost frames itself");
  });
});
