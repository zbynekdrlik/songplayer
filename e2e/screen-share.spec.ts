import { test, expect, Page } from "@playwright/test";
import { silenceCapture } from "./share-gate";

// #360: sharing this computer as the program source "Zdieľanie NB" through
// the real page `/zdielat` and the real `screen_share.js`: Chrome's fake
// display capture (picture + a fake sound track) is encoded to H.264 by
// WebCodecs and sent over the share WebSocket. The mock counts what arrives
// (`/__mock/share-stats`) and answers the status every second, like the
// server. 127.0.0.1 is a secure context, so getDisplayMedia is offered.

test.use({
  launchOptions: {
    args: [
      "--use-fake-ui-for-media-stream",
      "--use-fake-device-for-media-stream",
      "--auto-select-desktop-capture-source=Entire screen",
    ],
  },
});

const ALLOWED_CONSOLE = [
  /WebSocket connection/,
  /favicon/,
  /wasm.*instantiate/,
  /module specifier/,
  /integrity.*attribute.*ignored/,
];

function collectConsole(page: Page): string[] {
  const messages: string[] = [];
  page.on("console", (msg) => {
    if (msg.type() === "error" || msg.type() === "warning") {
      messages.push(`[${msg.type()}] ${msg.text()}`);
    }
  });
  return messages;
}

function realConsoleErrors(messages: string[]): string[] {
  return messages.filter((m) => !ALLOWED_CONSOLE.some((r) => r.test(m)));
}

test.beforeEach(async ({ request }) => {
  await request.post("/__mock/program-reset");
  await request.post("/__mock/share-reset");
});

test.afterEach(async ({ request }) => {
  await request.post("/__mock/program-reset");
});

test("sharing sends the hello, a key frame first and the sound, and the page shows the status", async ({
  page,
  request,
}) => {
  const messages = collectConsole(page);
  await page.goto("/zdielat");
  await expect(page.getByTestId("share-page")).toBeVisible();
  await expect(page.getByTestId("share-choices")).toContainText("kartu");
  await expect(page.getByTestId("share-insecure")).toHaveCount(0);
  await expect(page.getByTestId("share-status")).toHaveText("Nikto nezdieľa");
  await expect(page.getByTestId("share-stop")).toBeDisabled();
  await page.getByTestId("share-start").click();
  await expect(page.getByTestId("share-start")).toBeDisabled();
  await expect(page.getByTestId("share-status")).toContainText("Zdieľa sa", { timeout: 15_000 });
  await expect(page.getByTestId("share-status")).toContainText("zásobník 400 ms");
  await expect
    .poll(async () => (await (await request.get("/__mock/share-stats")).json()).delta, {
      timeout: 10_000,
    })
    .toBeGreaterThan(5);
  const got = await (await request.get("/__mock/share-stats")).json();
  expect(got.hellos).toBe(1);
  expect(got.connected).toBe(true);
  expect(got.key).toBeGreaterThanOrEqual(1);
  // The first unit a decoder gets is a key unit.
  expect(got.first_video).toBe(1);
  // The fake sound track arrives as stereo s16 PCM (4 bytes a frame).
  expect(got.audio).toBeGreaterThan(5);
  expect(got.audio_bytes % 4).toBe(0);
  const program = await (await request.get("/api/v1/program")).json();
  expect(program.share.connected).toBe(true);
  expect(program.share.sharer).toMatch(/^Chrome /);
  expect(program.share.has_audio).toBe(true);
  // The rate the capture gives (the fake device's: 44.1 or 48 kHz) is sent
  // as is; the server resamples it to 48 kHz.
  expect([44100, 48000]).toContain(program.share.audio_rate);

  await page.getByTestId("share-stop").click();
  await expect(page.getByTestId("share-status")).toHaveText("Nikto nezdieľa");
  await expect
    .poll(async () => (await (await request.get("/__mock/share-stats")).json()).connected)
    .toBe(false);
  await expect(page.getByTestId("share-error")).toHaveText("");
  expect(realConsoleErrors(messages)).toEqual([]);
});

test("the Program control lists the share while it is connected and cuts to it", async ({
  browser,
  page,
  request,
}) => {
  const messages = collectConsole(page);
  await page.goto("/");
  await expect(page.getByTestId("program-control")).toBeVisible();
  await expect(page.getByTestId("program-share-link")).toHaveAttribute("href", "/zdielat");
  const share = page.locator('[data-testid="program-cut"][data-playlist-id="-3"]');
  await expect(share).toHaveCount(0);
  const refused = await request.post("/api/v1/program/cut", { data: { source: -3 } });
  expect(refused.status()).toBe(404);

  const sharer = await browser.newPage();
  await sharer.goto("/zdielat");
  await sharer.getByTestId("share-start").click();
  await expect(sharer.getByTestId("share-status")).toContainText("Zdieľa sa", { timeout: 15_000 });

  await expect(share).toHaveText("Zdieľanie NB");
  await expect(share).toHaveAttribute("title", /Chrome/);
  await share.click();
  await expect(page.getByTestId("program-source")).toHaveText("Zdieľanie NB");
  await expect(share).toHaveAttribute("aria-pressed", "true");

  await sharer.getByTestId("share-stop").click();
  await expect(share).toHaveCount(0);
  await sharer.close();
  expect(realConsoleErrors(messages)).toEqual([]);
});

const lastCut = async (request: any) => (await (await request.get("/__mock/program-last-cut")).json()).body;
const playlistName = async (request: any, id: number) =>
  ((await (await request.get("/api/v1/playlists")).json()) as { id: number; name: string }[]).find((p) => p.id === id)!
    .name;

test("the page asks a tab's sound to stay off the notebook and says what a whole screen does (#360 trial #1)", async ({
  page,
}) => {
  const messages = collectConsole(page);
  // Record the constraints the page hands Chrome's display capture.
  await page.addInitScript(() => {
    const md = navigator.mediaDevices as any;
    const real = md.getDisplayMedia.bind(md);
    md.getDisplayMedia = (constraints: unknown) => {
      (window as any).__gdm = constraints;
      return real(constraints);
    };
  });
  await page.goto("/zdielat");
  const note = page.getByTestId("share-sound-note");
  await expect(note).toContainText("celej obrazovke alebo okne je to celý zvuk Windows");
  await expect(note).toContainText("slúchadlového výstupu (jack)");
  await expect(note).toContainText("Hlasitosť notebooku nechajte na 100 %");
  await page.getByTestId("share-start").click();
  await expect(page.getByTestId("share-status")).toContainText("Zdieľa sa", { timeout: 15_000 });
  const asked = await page.evaluate(() => (window as any).__gdm);
  expect(asked.audio.suppressLocalAudioPlayback).toBe(true);
  expect(asked.systemAudio).toBe("include");
  await page.getByTestId("share-stop").click();
  await expect(page.getByTestId("share-status")).toHaveText("Nikto nezdieľa");
  expect(realConsoleErrors(messages)).toEqual([]);
});

test("one tab: the sharing page cuts the share to program and back (#360 trial #2)", async ({ page, request }) => {
  const messages = collectConsole(page);
  const first = await playlistName(request, 1);
  await page.goto("/zdielat");
  const state = page.getByTestId("share-program-state");
  const on = page.getByTestId("share-cut-on");
  const back = page.getByTestId("share-cut-back");
  await expect(state).toHaveText("○ Zdieľanie NB nie je na programe");
  // Nothing to cut to before this page shares.
  await expect(on).toHaveCount(0);
  await expect(back).toHaveCount(0);

  await page.getByTestId("share-start").click();
  await expect(page.getByTestId("share-status")).toContainText("Zdieľa sa", { timeout: 15_000 });
  // #379: red only while on program; neither button's source is.
  const colour = (b: typeof on) => b.evaluate((el) => getComputedStyle(el).backgroundColor);
  const red = await page.locator('[data-testid="program-cut"][aria-pressed="true"]').evaluate(
    (el) => getComputedStyle(el).backgroundColor,
  );
  expect(await colour(on)).not.toBe(red);
  await on.click();
  await expect.poll(() => lastCut(request)).toEqual({ source: -3 });
  await expect(state).toHaveText("● Zdieľanie NB je na programe");
  expect((await (await request.get("/api/v1/program")).json()).source).toBe(-3);
  await expect(on).toHaveCount(0);
  // Back goes to what was on program before the share: playlist 1.
  await expect(back).toHaveText(`Späť na program: ${first}`);
  await expect(back).toHaveAttribute("data-playlist-id", "1");
  expect(await colour(back)).not.toBe(red);
  await back.click();
  await expect.poll(() => lastCut(request)).toEqual({ source: 1 });
  await expect(state).toHaveText("○ Zdieľanie NB nie je na programe");
  expect((await (await request.get("/api/v1/program")).json()).source).toBe(1);
  await expect(back).toHaveCount(0);

  // On program again, then the share stops: the way back stays on the page.
  await on.click();
  await expect(state).toHaveText("● Zdieľanie NB je na programe");
  await page.getByTestId("share-stop").click();
  await expect(page.getByTestId("share-status")).toHaveText("Nikto nezdieľa");
  await expect(on).toHaveCount(0);
  await expect(back).toHaveText(`Späť na program: ${first}`);
  await back.click();
  await expect.poll(() => lastCut(request)).toEqual({ source: 1 });
  await expect(state).toHaveText("○ Zdieľanie NB nie je na programe");
  await expect(page.getByTestId("program-error")).toHaveText("");
  expect(realConsoleErrors(messages)).toEqual([]);
});

test("a sharing page that never saw another source goes back to Blank, and offers no cut for a share it does not own (#360 trial #2)", async ({
  browser,
  page,
  request,
}) => {
  const messages = collectConsole(page);
  const sharer = await browser.newPage();
  await sharer.goto("/zdielat");
  await sharer.getByTestId("share-start").click();
  await expect(sharer.getByTestId("share-status")).toContainText("Zdieľa sa", { timeout: 15_000 });

  // A second /zdielat while the other tab shares, the share off program:
  // this page shares nothing, so it offers no cut to the share.
  await page.goto("/zdielat");
  await expect(page.getByTestId("share-program-state")).toHaveText("○ Zdieľanie NB nie je na programe");
  await expect(sharer.getByTestId("share-cut-on")).toBeVisible();
  await expect(page.getByTestId("share-cut-on")).toHaveCount(0);

  // The share is cut to program elsewhere, and this page is reloaded: it
  // never saw another source on program.
  expect((await request.post("/api/v1/program/cut", { data: { source: -3 } })).status()).toBe(200);
  await page.goto("/zdielat");
  await expect(page.getByTestId("share-program-state")).toHaveText("● Zdieľanie NB je na programe");
  await expect(page.getByTestId("share-cut-on")).toHaveCount(0);
  const back = page.getByTestId("share-cut-back");
  await expect(back).toHaveText("Späť na program: Blank");
  await expect(back).toHaveAttribute("data-playlist-id", "-2");
  await back.click();
  await expect.poll(() => lastCut(request)).toEqual({ source: -2 });
  await expect(page.getByTestId("share-program-state")).toHaveText("○ Zdieľanie NB nie je na programe");

  await sharer.getByTestId("share-stop").click();
  await sharer.close();
  expect(realConsoleErrors(messages)).toEqual([]);
});

/**
 * A capture whose sound track delivers nothing until `__sound("play")`, or
 * fails on `__sound("fail")`; and a page whose own timers never fire, as
 * good as a background tab's.
 */
async function quietCapture(page: Page): Promise<void> {
  await page.addInitScript(() => {
    const w = window as any;
    const Real = w.MediaStreamTrackProcessor;
    let mode = "quiet";
    const waiting: (() => void)[] = [];
    w.__sound = (m: string) => {
      mode = m;
      waiting.splice(0).forEach((go) => go());
    };
    w.MediaStreamTrackProcessor = function (init: any) {
      const real = new Real(init);
      if (init.track.kind !== "audio") return real;
      const reader = real.readable.getReader();
      const read = async () => {
        while (mode === "quiet") await new Promise<void>((go) => waiting.push(go));
        if (mode === "fail") throw new Error("the device is gone");
        return reader.read();
      };
      return { readable: { getReader: () => ({ read }) } };
    };
    w.__freezeTimers = () => {
      w.setTimeout = () => 0;
      w.setInterval = () => 0;
    };
  });
}

const stats = async (request: any) => (await request.get("/__mock/share-stats")).json();

test("a quiet start announces the sound, fills silence with no page timer, and the sound follows", async ({
  page,
  request,
}) => {
  const messages = collectConsole(page);
  await quietCapture(page);
  await page.goto("/zdielat");
  await page.evaluate(() => (window as any).__freezeTimers());
  await page.getByTestId("share-start").click();
  await expect.poll(async () => (await stats(request)).connected, { timeout: 15_000 }).toBe(true);
  const program = await (await request.get("/api/v1/program")).json();
  expect(program.share.has_audio).toBe(true);
  const from = await stats(request);
  const t0 = Date.now();
  await page.waitForTimeout(5_000);
  const to = await stats(request);
  const s = (Date.now() - t0) / 1000;
  const rate = program.share.audio_rate;
  expect(to.audio).toBe(0);
  // The silence runs in real time (the buffer neither starves nor grows).
  expect((to.silence_frames - from.silence_frames) / rate).toBeGreaterThan(s - 0.6);
  expect((to.silence_frames - from.silence_frames) / rate).toBeLessThan(s + 0.6);
  expect(to.beats - from.beats).toBeGreaterThanOrEqual(2);
  // The operator presses play later.
  await page.evaluate(() => (window as any).__sound("play"));
  await expect.poll(async () => (await stats(request)).audio, { timeout: 10_000 }).toBeGreaterThan(50);
  expect((await stats(request)).connected).toBe(true);
  await page.getByTestId("share-stop").click();
  expect(realConsoleErrors(messages)).toEqual([]);
});

test("a sound track that fails ends the share with its reason", async ({ page, request }) => {
  const messages = collectConsole(page);
  await quietCapture(page);
  await page.goto("/zdielat");
  await page.getByTestId("share-start").click();
  await expect(page.getByTestId("share-status")).toContainText("Zdieľa sa", { timeout: 15_000 });
  await page.evaluate(() => (window as any).__sound("fail"));
  await expect(page.getByTestId("share-error")).toHaveText(
    "Zdieľanie zlyhalo: zachytávanie zvuku zlyhalo: the device is gone",
  );
  await expect.poll(async () => (await stats(request)).connected).toBe(false);
  await expect(page.getByTestId("share-start")).toBeEnabled();
  expect(realConsoleErrors(messages)).toEqual([]);
});

test("a page that stands still for 600 ms loses no sound", async ({ page, request }) => {
  const messages = collectConsole(page);
  await page.goto("/zdielat");
  await page.getByTestId("share-start").click();
  await expect(page.getByTestId("share-status")).toContainText("Zdieľa sa", { timeout: 15_000 });
  const rate = (await (await request.get("/api/v1/program")).json()).share.audio_rate;
  const from = await stats(request);
  const t0 = Date.now();
  for (let k = 0; k < 4; k++) {
    await page.evaluate(() => {
      const end = performance.now() + 600;
      while (performance.now() < end);
    });
    await page.waitForTimeout(700);
  }
  const to = await stats(request);
  const s = (Date.now() - t0) / 1000;
  const sound = (to.audio_bytes - from.audio_bytes) / 4 / rate;
  // Chrome's own default would have dropped 0.5 s of each stall: 2 s.
  expect(sound).toBeGreaterThan(s - 0.4);
  const fill = (x: any) => x.silence_frames - x.taken_back;
  expect(fill(to) - fill(from)).toBe(0);
  await page.getByTestId("share-stop").click();
  expect(realConsoleErrors(messages)).toEqual([]);
});

test("another shape of the shared surface sets the encoder anew, a still one is sent again", async ({
  page,
  request,
}) => {
  const messages = collectConsole(page);
  await page.addInitScript(() => {
    const w = window as any;
    const Real = w.MediaStreamTrackProcessor;
    const queue: any[] = [];
    let wake = () => {};
    let ts = 0;
    w.__picture = (width: number, height: number) => {
      const c = new OffscreenCanvas(width, height);
      c.getContext("2d")!.fillRect(0, 0, width, height);
      ts = Math.max(ts + 1, Math.round(performance.now() * 1000));
      queue.push(new VideoFrame(c, { timestamp: ts }));
      wake();
    };
    w.MediaStreamTrackProcessor = function (init: any) {
      if (init.track.kind !== "video") return new Real(init);
      const read = async () => {
        while (!queue.length) await new Promise<void>((go) => (wake = go));
        return { done: false, value: queue.shift() };
      };
      return { readable: { getReader: () => ({ read }) } };
    };
    w.__configs = [];
    const configure = VideoEncoder.prototype.configure;
    VideoEncoder.prototype.configure = function (c: any) {
      w.__configs.push([c.width, c.height]);
      return configure.call(this, c);
    };
  });
  await page.goto("/zdielat");
  await page.getByTestId("share-start").click();
  await page.waitForTimeout(300);
  await page.evaluate(() => (window as any).__picture(1280, 720));
  await expect.poll(async () => (await stats(request)).key, { timeout: 15_000 }).toBe(1);
  // One picture, then nothing from the capture: it is sent again.
  await expect.poll(async () => (await stats(request)).delta, { timeout: 5_000 }).toBeGreaterThan(1);
  // No key frame on its own, one when the server lost a picture, one for the
  // new size.
  await page.waitForTimeout(2_500);
  expect((await stats(request)).key).toBe(1);
  await request.post("/__mock/share-drop");
  await expect.poll(async () => (await stats(request)).key).toBe(2);
  await page.evaluate(() => (window as any).__picture(721, 720));
  await expect.poll(async () => (await stats(request)).key).toBe(3);
  expect(await page.evaluate(() => (window as any).__configs)).toEqual([
    [1280, 720],
    [720, 720],
  ]);
  await page.getByTestId("share-stop").click();
  expect(realConsoleErrors(messages)).toEqual([]);
});

test("a second sharer is refused with who shares", async ({ browser, page }) => {
  const messages = collectConsole(page);
  await page.goto("/zdielat");
  await page.getByTestId("share-start").click();
  await expect(page.getByTestId("share-status")).toContainText("Zdieľa sa", { timeout: 15_000 });
  const second = await browser.newPage();
  await second.goto("/zdielat");
  await second.getByTestId("share-start").click();
  await expect(second.getByTestId("share-error")).toContainText("už zdieľa: Chrome", {
    timeout: 15_000,
  });
  await expect(second.getByTestId("share-start")).toBeEnabled();
  await second.close();
  await page.getByTestId("share-stop").click();
  expect(realConsoleErrors(messages)).toEqual([]);
});

test("the post-deploy gate's capture sends real chunks whose every sample is 0", async ({ browser }) => {
  for (const silent of [false, true]) {
    const page = await browser.newPage();
    if (silent) await page.addInitScript(silenceCapture);
    let chunks = 0;
    let loud = 0;
    page.on("websocket", (ws) =>
      ws.on("framesent", ({ payload }) => {
        if (typeof payload === "string" || payload[0] !== 3) return;
        chunks += 1;
        if (payload.subarray(9).some((b) => b !== 0)) loud += 1;
      }),
    );
    await page.goto("/zdielat");
    await page.getByTestId("share-start").click();
    // The fake device beeps once a second.
    await expect.poll(() => chunks, { timeout: 20_000 }).toBeGreaterThan(300);
    if (silent) expect(loud).toBe(0);
    else expect(loud, "the beep this test is about").toBeGreaterThan(0);
    await page.getByTestId("share-stop").click();
    await page.close();
  }
});
