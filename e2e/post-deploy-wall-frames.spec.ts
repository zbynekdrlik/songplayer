/**
 * #272: the wall frame gate, the same at SNV and PP. Plays the wall clips on
 * program and reads SongPlayer's own sender, the picture Arena takes, frame by
 * frame: any lost frame, jump back, wrong hold or freeze fails. How long a
 * picture was held is SongPlayer's own word where the busy GPU left the reader
 * unsure (`ownClock`).
 *
 * Arena's output is not judged here: our own reader of it disturbs it (#272,
 * 18.12.2026), and only the operator puts a SongPlayer clip on the wall. The
 * reader is told the WALL's 60 Hz, which Arena renders at, never the PC's own
 * display (songs-snv's is 165 Hz, #448).
 */

import { test, expect } from "@playwright/test";
import {
  CLIPS,
  TAKE_S,
  program,
  restoreProgram,
  senderTake,
  startClip,
  wallClipPlaylist,
} from "./wall-take";

test.describe("Arena gets every frame, in order, on its cadence (#272)", () => {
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
    startSource = (await program(request)).source;
    const failures: string[] = [];
    for (const clip of CLIPS) {
      started = true;
      await startClip(request, clip, testPlaylist);
      failures.push(...(await senderTake(request, clip)));
    }
    expect(failures, "SongPlayer's sender must show every clip frame, in order, on its cadence").toEqual(
      [],
    );
  });
});
