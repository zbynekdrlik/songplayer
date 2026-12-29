/**
 * #272: the wall frame gate at PP. Plays the wall clips on program and reads
 * SongPlayer's own sender, the picture Arena takes, frame by frame: any lost
 * frame, jump back, wrong hold or freeze fails, with SNV's limits. How long a
 * picture was held is SongPlayer's own word where PP's busy GPU left the reader
 * unsure (`ownClock`).
 *
 * Arena's output is not judged here: PP has no wall-bridge, whose engine gives
 * SNV's verdict, our own reader of Arena's sender disturbs it (#272,
 * 18.12.2026), and only the operator puts a SongPlayer clip on PP's wall.
 */

import { test, expect } from "@playwright/test";
import { refreshRateFailures } from "./wall-frames-gate";
import {
  CLIPS,
  REFRESH_HZ,
  TAKE_S,
  program,
  restoreProgram,
  senderTake,
  startClip,
  wallClipPlaylist,
} from "./wall-take";

test.describe("PP's Arena gets every frame, in order, on its cadence (#272)", () => {
  let startSource: number | null = null;
  let testPlaylist: number | null = null;
  let started = false;

  test.afterAll(async ({ request }) => {
    test.setTimeout(60_000);
    if (started) {
      await restoreProgram(request, startSource, testPlaylist);
    }
  });

  test("wall-30 and wall-25 read back frame-exact from SP-program-MAX", async ({ request }) => {
    test.setTimeout(CLIPS.length * (TAKE_S + 150) * 1000);
    testPlaylist = await wallClipPlaylist(request);
    const on = await program(request);
    startSource = on.source;
    const failures: string[] = refreshRateFailures(
      Number(REFRESH_HZ),
      on.max?.vblank_period_ns,
      on.max?.arena,
    );
    for (const clip of CLIPS) {
      started = true;
      await startClip(request, clip, testPlaylist);
      failures.push(...(await senderTake(request, clip, true)).failures);
    }
    expect(failures, "SongPlayer's sender must show every clip frame, in order, on its cadence").toEqual(
      [],
    );
  });
});
