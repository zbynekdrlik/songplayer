/**
 * Post-deploy gate: the notebook screen share (#360, design comment
 * 7487172530) on the deployed box, end to end through the real page.
 *
 * Edge (H.264 encode + the proprietary codecs) opens `/zdielat` on the box
 * itself (`localhost` is a secure context, so `getDisplayMedia` is offered)
 * with Chromium's fake display capture: a moving test picture and a fake
 * sound track. The page's `screen_share.js` encodes it with WebCodecs and
 * sends it over `/api/v1/share/ws`; SongPlayer decodes it on Media
 * Foundation's H.264 MFT, plays the sound through its drifting resampler on
 * the program clock and places the pictures on the share input's grid.
 *
 * The gate shares for 60 s and FAILS on any underrun (an audible gap), a
 * skip, lost or filled-in sound, a resync, a unit the decoder refused, or
 * fewer than 27 of the 30 pictures a second decoded and shown (`share-gate.ts`).
 *
 * It NEVER cuts the program to the share: SP-program feeds the LED wall and
 * the program's audio outputs (FOH), and nothing of the gate may reach the
 * hall. The page's samples are read as 0 (`silenceCapture`), it refuses to
 * start while the program is on the share (a sharer who left leaves it
 * there), and the source is read every 100 ms: the moment somebody cuts to
 * the share, the page is closed and the gate fails (`watchOffProgram`). Left:
 * that cut shows the test picture, without sound, for that moment. The input
 * services its boundaries and places the pictures off program exactly as on
 * it (`shown`), so the path up to the bus is proven without a cut; the bus
 * itself is covered by unit tests only, never live by this gate.
 */

import { test, expect, type APIRequestContext } from "@playwright/test";
import {
  assertOffProgram,
  shareFailures,
  silenceCapture,
  watchOffProgram,
  type ShareFigures,
} from "./share-gate";

test.use({
  launchOptions: {
    args: [
      "--use-fake-ui-for-media-stream",
      "--use-fake-device-for-media-stream=fps=30",
      "--auto-select-desktop-capture-source=Entire screen",
    ],
  },
});

const WINDOW_S = 60;

async function share(request: APIRequestContext): Promise<ShareFigures & { source: unknown }> {
  const resp = await request.get("/api/v1/program", { timeout: 10_000 });
  expect(resp.status()).toBe(200);
  const body = await resp.json();
  return { ...(body.share as ShareFigures), source: body.source };
}

test.describe("screen share post-deploy verification (#360)", () => {
  test("a 60 s share plays with no gap, decoded and placed, with no cut to it", async ({
    page,
    request,
  }) => {
    test.setTimeout(WINDOW_S * 1000 + 180_000);
    const consoleErrors: string[] = [];
    page.on("console", (msg) => {
      const type = msg.type();
      if (type === "error" || type === "warning") consoleErrors.push(`[${type}] ${msg.text()}`);
    });
    // The seat may still be a sharer's that the deploy's restart sent back.
    await expect
      .poll(async () => (await share(request)).connected, {
        timeout: 60_000,
        message: "someone shares a screen: the gate needs the one seat",
      })
      .toBe(false);

    // The gate's share must not reach the hall: silent, refused while the
    // program is on the share, and gone the moment the program is cut to it.
    await page.addInitScript(silenceCapture);
    await page.goto("/zdielat");
    await expect(page.getByTestId("share-insecure")).toHaveCount(0);
    const source = async () => (await share(request)).source;
    let over = false;
    const measure = async () => {
      await page.getByTestId("share-start").click();
      await expect(page.getByTestId("share-status")).toContainText("Zdieľa sa", { timeout: 30_000 });
      // The first pictures decoded and shown: the window starts from there.
      await expect
        .poll(async () => (await share(request)).shown, { timeout: 30_000 })
        .toBeGreaterThan(30);
      const start = await share(request);
      console.log(`[share] start ${JSON.stringify(start)}`);
      await page.waitForTimeout(WINDOW_S * 1000);
      const end = await share(request);
      console.log(`[share] end ${JSON.stringify(end)}`);
      await expect(page.getByTestId("share-status")).toContainText("zásobník");
      await page.getByTestId("share-stop").click();
      return shareFailures(start, end, WINDOW_S);
    };
    assertOffProgram(await source());
    const [measured, watched] = await Promise.allSettled([
      measure().finally(() => (over = true)),
      watchOffProgram(source, () => page.close(), () => over),
    ]);
    // The watch's reason first: its stop fails the measurement too.
    if (watched.status === "rejected") throw watched.reason;
    if (measured.status === "rejected") throw measured.reason;
    const failures = measured.value;
    expect(failures, failures.join("; ")).toEqual([]);

    await expect
      .poll(async () => (await share(request)).connected, { timeout: 15_000 })
      .toBe(false);
    await expect(page.getByTestId("share-error")).toHaveText("");
    const benign = [/favicon/, /integrity.*attribute.*ignored/];
    expect(consoleErrors.filter((m) => !benign.some((r) => r.test(m)))).toEqual([]);
  });
});
