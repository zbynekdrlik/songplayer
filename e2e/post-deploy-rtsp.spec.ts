/**
 * Post-deploy gate: an Android phone's cast (#364) on the deployed box.
 *
 * Phones switched off (`airplay_enabled`, one switch for all of them) pass,
 * logged. Switched on, ffmpeg stands in for the phone: it casts a small
 * picture and a tone for a few seconds to the very address the share page
 * shows a guest, and every picture and sound packet must have arrived whole.
 * The share is never put on program here, so nothing of it is seen or heard.
 */

import { test, expect } from "@playwright/test";
import { execFile } from "child_process";
import { promisify } from "util";
import { castArgs, castFailures, doorFailures, withoutAddress, type RtspFigures } from "./rtsp-gate";

const FFMPEG = process.env.SP_FFMPEG || "C:\\ProgramData\\SongPlayer\\cache\\tools\\ffmpeg.exe";

test("Android: off, or a cast to the shown address arrives whole", async ({ request }) => {
  test.setTimeout(90_000);
  const share = async () => (await (await request.get("/api/v1/program")).json()).share;
  await expect
    .poll(async () => doorFailures((await share()).rtsp), { timeout: 30_000, message: "phones are let in" })
    .toEqual([]);
  const before = await share();
  const door: RtspFigures = before.rtsp;
  if (!door.enabled) {
    console.log("[#364 rtsp] off");
    return;
  }
  expect(before.connected, `somebody is sharing now: ${before.sharer}`).toBe(false);

  let failed: string | null = null;
  let seen: string | null = null;
  let over = false;
  const cast = promisify(execFile)(FFMPEG, castArgs(door.address!), { timeout: 40_000, windowsHide: true })
    .catch((e) => (failed = withoutAddress(String(e), door.address!)))
    .finally(() => (over = true));
  while (!over) {
    seen = (await share()).sharer ?? seen;
    await new Promise((r) => setTimeout(r, 250));
  }
  await cast;
  expect(failed, "ffmpeg casts to the end").toBeNull();
  expect(seen).toBe("Android (RTSP)");
  // the goodbye frees the share, then the counts are the whole cast's
  await expect.poll(async () => (await share()).connected, { timeout: 15_000 }).toBe(false);
  await expect
    .poll(async () => castFailures(door, (await share()).rtsp), { timeout: 5_000, message: "the cast is whole" })
    .toEqual([]);
  const after: RtspFigures = (await share()).rtsp;
  console.log(`[#364 rtsp] pictures +${after.units - door.units}, sound +${after.audio_packets - door.audio_packets}`);
});
