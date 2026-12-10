import { test, expect, type APIRequestContext, type Page } from "@playwright/test";

// #380: scrubbing in the ONE shared Player with a real mouse, a real touch and
// the keyboard, while the mock's position reports keep coming. Only the place a
// gesture ends on may reach the pipeline. Zero console errors is each test's
// last assertion.

const ALLOWED_CONSOLE = [
  /WebSocket connection/,
  /favicon/,
  /wasm.*instantiate/,
  /module specifier/,
  /integrity.*attribute.*ignored/,
];

const DABING = 500;
const VIDEO = 344;
const LENGTH = 200_000;
const KNOB = 20;

let consoleMessages: string[] = [];
/** What the page asked of the player and the program, in order. */
let asked: string[] = [];

const seeks = () => asked.filter((a) => a.startsWith("seek ")).map((a) => Number(a.slice(5)));

test.beforeEach(async ({ page, request }) => {
  consoleMessages = [];
  asked = [];
  page.on("console", (msg) => {
    if (msg.type() === "error" || msg.type() === "warning") consoleMessages.push(`[${msg.type()}] ${msg.text()}`);
  });
  page.on("pageerror", (e) => consoleMessages.push(`[uncaught] ${e.message}`));
  page.on("request", (r) => {
    const what = /\/api\/v1\/(?:playback\/\d+\/(seek|play|pause)|program\/(cut))$/.exec(r.url());
    if (!what || r.method() !== "POST") return;
    asked.push(what[1] === "seek" ? `seek ${r.postDataJSON().position_ms}` : (what[1] ?? what[2]));
  });
  await request.post("/__mock/fixture", { data: { mode: "default" } });
  await request.post("/__mock/scrub", { data: {} });
  await request.post("/__mock/presentations-reset");
});

test.afterEach(async ({ request }) => {
  await request.post("/__mock/tick", { data: { enabled: false } });
  await request.post("/__mock/scrub", { data: {} });
  await request.post("/__mock/presentations-reset");
  expect(consoleMessages.filter((m) => !ALLOWED_CONSOLE.some((r) => r.test(m)))).toEqual([]);
});

/** The Dabing page's Player with a video at `position_ms`, reported each 500 ms. */
async function player(page: Page, request: APIRequestContext, position_ms: number, paused = false, more = {}) {
  await tick(request, position_ms, paused, more);
  await page.goto("/dabing");
  await expect(page.getByTestId("player-seek")).toBeEnabled({ timeout: 15000 });
  await expect(page.getByTestId("player-playpause")).toHaveText(paused ? "▶ Prehrať" : "⏸ Pauza");
  await page.getByTestId("player-seek").evaluate((el) => el.scrollIntoView({ block: "center" }));
}

async function tick(request: APIRequestContext, position_ms: number, paused: boolean, more = {}) {
  const item = {
    playlist_id: DABING,
    video_id: VIDEO,
    song: "Morning Prayer",
    duration_ms: LENGTH,
    position_ms,
    step_ms: paused ? 0 : 500,
    state: "WaitingForScene",
    transport: paused ? "Paused" : "Playing",
    ...more,
  };
  await request.post("/__mock/tick", { data: { enabled: true, seek_hold_ms: 1, items: [item] } });
}

/** Where `ms` is on the bar. */
async function spot(page: Page, ms: number, length = LENGTH) {
  const box = (await page.getByTestId("player-seek").boundingBox())!;
  return { x: box.x + KNOB / 2 + ((box.width - KNOB) * ms) / length, y: box.y + box.height / 2 };
}

const asks = async (request: APIRequestContext): Promise<string[]> => (await request.get("/__mock/scrub")).json();
const shown = (page: Page) => page.getByTestId("player-seek").inputValue().then(Number);

/** The number on the small picture in `box`: the strip seen, and its part. */
async function pictureIn(page: Page, box: string): Promise<number> {
  return page.getByTestId(box).evaluate((el) => {
    const here = el.getBoundingClientRect();
    const strip = [...el.querySelectorAll<HTMLImageElement>("img.scrub-strip")].find((i) => i.offsetParent !== null);
    if (!strip || here.width === 0) return -1;
    const part = Math.round((here.left - strip.getBoundingClientRect().left) / here.width);
    return Number(strip.src.split("/").pop()) * 10 + part;
  });
}

test("a drag shows the time and the picture of the place under it, and sends only the last place", async ({
  page,
  request,
}) => {
  await player(page, request, 20_000);
  const bubble = page.getByTestId("scrub-bubble");
  await expect(bubble).toBeHidden();
  expect(await asks(request), "nobody scrubs: nothing is made").toEqual([]);

  const from = await spot(page, 60_000);
  await page.mouse.move(from.x, from.y);
  await page.mouse.down();
  await expect(bubble).toBeVisible();
  await expect(page.getByTestId("scrub-time")).toHaveText("1:00");
  await expect.poll(() => pictureIn(page, "scrub-picture")).toBe(30);

  const to = await spot(page, 139_000);
  await page.mouse.move(to.x, to.y, { steps: 12 });
  await expect(page.getByTestId("scrub-time")).toHaveText("2:19");
  await expect.poll(() => pictureIn(page, "scrub-picture")).toBe(69);
  // Reports keep coming: the bar stays under the pointer.
  await page.waitForTimeout(1200);
  expect(await shown(page)).toBe(139_000);
  expect(asked, "nothing is sent while the bar is held").toEqual([]);
  expect((await asks(request))[0], "the strip under the pointer first").toBe(`${VIDEO}/scrub/3`);

  await page.mouse.up();
  await expect(bubble).toBeHidden();
  await page.waitForTimeout(800);
  expect(asked).toEqual(["seek 139000"]);
  expect(await shown(page), "it plays on from there").toBeGreaterThanOrEqual(139_000);

  // Each strip is asked for once; another drag needs none again.
  const before = await asks(request);
  expect(new Set(before).size).toBe(before.length);
  await page.mouse.move(to.x, to.y);
  await page.mouse.down();
  await page.mouse.move(from.x, from.y, { steps: 4 });
  await expect.poll(() => pictureIn(page, "scrub-picture")).toBe(30);
  await page.mouse.up();
  expect((await asks(request)).filter((a) => a === `${VIDEO}/scrub/3`)).toHaveLength(1);
});

test("until a picture is there, or with none at all, the time alone follows the drag", async ({ page, request }) => {
  await request.post("/__mock/scrub", { data: { delay_ms: 1500 } });
  await player(page, request, 20_000);
  for (const why of ["on its way", "none"]) {
    const [a, b] = [await spot(page, 150_000), await spot(page, 90_000)];
    await page.mouse.move(a.x, a.y);
    await page.mouse.down();
    await page.mouse.move(b.x, b.y, { steps: 5 });
    await expect(page.getByTestId("scrub-time"), why).toHaveText("1:30");
    await expect(page.getByTestId("scrub-picture"), why).toBeHidden();
    expect((await asks(request)).length, "one strip at a time").toBe(1);
    await page.mouse.up();
    await expect.poll(seeks, why).toEqual([90_000]);
    asked = [];
    await request.post("/__mock/scrub", { data: { none: true } });
    await page.reload();
    await expect(page.getByTestId("player-seek")).toBeEnabled();
    await page.getByTestId("player-seek").evaluate((el) => el.scrollIntoView({ block: "center" }));
  }
});

test("a click anywhere on the bar jumps there, a press on the knob moves nothing", async ({ page, request }) => {
  await player(page, request, 100_000, true);
  const box = (await page.getByTestId("player-seek").boundingBox())!;
  const knob = await spot(page, 100_000);
  await page.getByTestId("import-input").focus();
  await page.mouse.move(knob.x + 7, knob.y);
  await page.mouse.down();
  await expect(page.getByTestId("scrub-time")).toHaveText("1:40");
  await page.mouse.up();
  await page.waitForTimeout(400);
  expect(asked, "held and let go where it was").toEqual([]);
  await expect(page.getByTestId("import-input"), "the keys are the Player's now").not.toBeFocused();
  // Taken beside its centre, the knob moves by the pointer's way only.
  await page.mouse.down();
  await page.mouse.move(knob.x + 8, knob.y);
  expect(Math.abs((await shown(page)) - 100_000)).toBeLessThanOrEqual(1000);
  await page.mouse.move(knob.x + 7, knob.y);
  await page.mouse.up();
  await expect.poll(seeks).toHaveLength(1);

  for (const at of [160_000, 0, LENGTH]) {
    asked = [];
    const { x } = await spot(page, at);
    await page.mouse.click(x, box.y + 3); // the edge of the 44 px
    await expect.poll(seeks).toEqual([at]);
  }
});

test("the bar is never left held: no capture, a release it missed, a lost focus", async ({ page, request }) => {
  await player(page, request, 20_000);
  const bubble = page.getByTestId("scrub-bubble");
  const at = await spot(page, 150_000);
  // A press whose pointer cannot be captured (no such pointer): no hold.
  await page.getByTestId("player-seek").evaluate((el, x) => {
    const press = { bubbles: true, pointerId: 77, isPrimary: true, button: 0, clientX: x };
    el.dispatchEvent(new PointerEvent("pointerdown", press));
  }, at.x);
  await page.waitForTimeout(200);
  await expect(bubble).toBeHidden();

  // A release that reaches only the window still sends the place.
  await page.mouse.move(at.x, at.y);
  await page.mouse.down();
  await expect(bubble).toBeVisible();
  await page.evaluate(() => {
    const up = { bubbles: true, pointerId: 1, isPrimary: true, button: 0 };
    window.dispatchEvent(new PointerEvent("pointerup", up));
  });
  await expect(bubble).toBeHidden();
  await expect.poll(seeks).toEqual([150_000]);
  await page.mouse.up();

  // The window loses the focus mid-drag: the hold ends, nothing is sent.
  asked = [];
  const to = await spot(page, 40_000);
  await page.mouse.move(to.x, to.y);
  await page.mouse.down();
  await expect(bubble).toBeVisible();
  await page.evaluate(() => window.dispatchEvent(new Event("blur")));
  await expect(bubble).toBeHidden();
  await page.mouse.up();
  await page.waitForTimeout(500);
  expect(asked).toEqual([]);
});

test("a song that changes ends the drag: its place was the last song's", async ({ page, request }) => {
  await player(page, request, 20_000);
  const at = await spot(page, 150_000);
  await page.mouse.move(at.x, at.y);
  await page.mouse.down();
  await expect(page.getByTestId("scrub-bubble")).toBeVisible();
  await tick(request, 1_000, false, { video_id: 345, song: "Ďalšia" });
  await expect(page.getByTestId("scrub-bubble")).toBeHidden();
  await page.mouse.move(at.x + 20, at.y);
  await page.mouse.up();
  await page.waitForTimeout(500);
  expect(asked).toEqual([]);
  expect(await shown(page)).toBeLessThan(10_000);
});

test("paused: the place sought to stays, with its picture in the Player only, until it plays", async ({
  page,
  request,
}) => {
  await player(page, request, 20_000, true);
  const picture = page.getByTestId("paused-picture");
  await expect(picture).toBeHidden();
  const [a, b] = [await spot(page, 20_000), await spot(page, 121_000)];
  await page.mouse.move(a.x, a.y);
  await page.mouse.down();
  await page.mouse.move(b.x, b.y, { steps: 6 });
  await expect.poll(() => pictureIn(page, "scrub-picture")).toBe(60);
  await request.post("/__mock/scrub", { data: { delay_ms: 1500 } }); // a slow exact one
  await page.mouse.up();

  await expect(picture, "the small one at once").toBeVisible();
  await expect(picture).toHaveAttribute("data-exact", "false");
  expect(await pictureIn(page, "paused-picture")).toBe(60);
  await expect(picture).toHaveAttribute("data-exact", "true");
  await expect(picture).toContainText("2:01");
  expect(await asks(request)).toEqual([`${VIDEO}/scrub/at/121000`]);
  // Past the 5 s hold: the server's own report keeps it.
  await page.waitForTimeout(5500);
  expect(await shown(page)).toBe(121_000);
  await expect(picture).toBeVisible();
  expect(asked, "one seek, and nothing for the program").toEqual(["seek 121000"]);

  // Another page sought on: this picture is not that place.
  await tick(request, 40_000, true);
  await expect(picture).toBeHidden();
  await page.keyboard.press("ArrowRight");
  await expect(picture).toBeVisible();
  await expect(picture).toContainText("0:45");
  await tick(request, 45_000, false);
  await expect(picture).toBeHidden();

  // Paused again, and read by a page opened later.
  await tick(request, 77_000, true);
  await page.reload();
  await expect(page.getByTestId("player-pos")).toHaveText("1:17 / 3:20");
  await expect(picture).toBeHidden();
});

test("the paused picture is of the place it stands on, never an older one", async ({ page, request }) => {
  const picture = page.getByTestId("paused-picture");
  // Sought while it played, paused later: no picture claims the old place.
  await player(page, request, 60_000);
  await page.getByTestId("player-start").click();
  await expect.poll(seeks).toEqual([0]);
  await tick(request, 1_000, true);
  await expect(page.getByTestId("player-playpause")).toHaveText("▶ Prehrať");
  await page.waitForTimeout(300);
  await expect(picture).toBeHidden();
  // Sought while paused: its picture. The next video's same place has none.
  await page.getByTestId("player-start").click();
  await expect(picture).toHaveAttribute("data-exact", "true");
  await request.post("/__mock/scrub", { data: { none: true } });
  await tick(request, 50_000, true, { video_id: 345, song: "Ďalšia" });
  await expect(page.getByTestId("player-title")).toContainText("Ďalšia");
  await page.getByTestId("player-start").click();
  await expect.poll(() => asks(request)).toEqual(["345/scrub/at/0"]);
  await page.waitForTimeout(300);
  await expect(picture).toBeHidden();
});

test("leaving the page with a seek or a picture on its way breaks nothing", async ({ page, request }) => {
  await player(page, request, 60_000, true);
  await page.route("**/api/v1/playback/*/seek", async (route) => {
    await new Promise((done) => setTimeout(done, 800));
    await route.fulfill({ status: 204 });
  });
  await request.post("/__mock/scrub", { data: { delay_ms: 800 } });
  const at = await spot(page, 150_000);
  await page.mouse.click(at.x, at.y); // a strip, an exact picture and a seek
  await expect.poll(async () => (await asks(request)).length).toBe(2);
  await page.getByTestId("nav-status").click();
  await expect(page.getByTestId("status-page")).toBeVisible();
  await page.waitForTimeout(1500);
  await page.getByTestId("nav-dabing").click();
  await expect(page.getByTestId("player-seek")).toBeEnabled();
});

test("'Na začiatok' and the steps, playing and paused; quick steps add up into one seek", async ({ page, request }) => {
  for (const paused of [false, true]) {
    await player(page, request, 60_000, paused);
    asked = [];
    await page.getByTestId("player-start").click();
    await expect.poll(() => asked).toEqual(["seek 0"]);
    await expect.poll(() => shown(page)).toBeLessThan(5_000);

    await tick(request, 50_000, true);
    await expect.poll(() => shown(page)).toBe(50_000);
    asked = [];
    for (let i = 0; i < 3; i++) await page.getByTestId("player-fwd10").click({ delay: 10 });
    await page.getByTestId("player-back10").click();
    expect(await shown(page), "shown at once").toBe(70_000);
    await page.waitForTimeout(700);
    expect(asked).toEqual(["seek 70000"]);
  }
});

test("keys: arrows 5 s, Home, Space; a held arrow is one seek", async ({ page, request }) => {
  await player(page, request, 60_000, true);
  await page.keyboard.press("ArrowLeft");
  await expect.poll(() => asked).toEqual(["seek 55000"]);
  await expect.poll(() => shown(page)).toBe(55_000);
  asked = [];
  for (let i = 0; i < 6; i++) {
    await page.keyboard.down("ArrowRight");
    await page.waitForTimeout(60);
  }
  await page.keyboard.up("ArrowRight");
  expect(await shown(page)).toBe(85_000);
  await page.waitForTimeout(600);
  expect(asked).toEqual(["seek 85000"]);

  // The bar's own keys, once it has the focus.
  asked = [];
  await page.getByTestId("player-seek").focus();
  for (let i = 0; i < 5; i++) await page.keyboard.down("ArrowUp");
  await page.keyboard.up("ArrowUp");
  await page.keyboard.press("End");
  await page.waitForTimeout(600);
  expect(asked).toEqual(["seek 90000"]);

  asked = [];
  for (const key of ["Home", "Space"]) {
    await page.keyboard.down(key);
    await page.keyboard.down(key); // held
    await page.keyboard.up(key);
  }
  await page.waitForTimeout(400);
  expect(asked).toEqual(["seek 0", "play"]);
  await tick(request, 0, false);
  await expect(page.getByTestId("player-playpause")).toHaveText("⏸ Pauza");
  asked = [];
  // The button clicked last has the focus: one pause, not its click too.
  await page.getByTestId("player-fwd10").focus();
  await page.keyboard.press("Space");
  await page.waitForTimeout(400);
  expect(asked).toEqual(["pause"]);
  // With a modifier it is the browser's.
  await page.getByTestId("player-fwd10").blur();
  for (const key of ["Shift+ArrowRight", "Control+Home", "Control+Space"]) await page.keyboard.press(key);
  await page.waitForTimeout(400);
  expect(asked).toEqual(["pause"]);
});

test("keys belong to a field, a fader, a list or an open dialog first", async ({ page, request }) => {
  await player(page, request, 60_000, true);
  const press = async () => {
    for (const key of ["ArrowLeft", "ArrowRight", "Home", "Space"]) await page.keyboard.press(key);
    await page.waitForTimeout(400);
  };
  for (const testid of ["import-input", "player-mode", "mix-vokaly"]) {
    const field = page.getByTestId(testid).first();
    await field.evaluate((el: HTMLInputElement) => {
      el.disabled = false;
      el.focus();
    });
    await expect(field).toBeFocused();
    await press();
    expect(asked, testid).toEqual([]);
    await page.keyboard.press("Escape");
    await field.blur();
  }
  await page.evaluate(() => {
    const dialog = document.createElement("dialog");
    dialog.id = "asks";
    document.body.append(dialog);
    dialog.show();
  });
  await page.evaluate(() => (document.activeElement as HTMLElement | null)?.blur());
  await press();
  expect(asked, "an open dialog").toEqual([]);
  await page.evaluate(() => document.getElementById("asks")?.remove());
  await press();
  expect(asked.length, "and the Player again").toBeGreaterThan(0);
});

test("Space never cuts the program, with a Player on the page or without one; Enter does", async ({
  page,
  request,
}) => {
  await player(page, request, 60_000, true);
  const cut = page.getByTestId("program-cut").first();
  await cut.focus();
  await page.keyboard.press("Space");
  await page.waitForTimeout(400);
  expect(asked).toEqual(["play"]);

  await page.getByTestId("nav-status").click();
  await expect(page.getByTestId("status-page")).toBeVisible();
  asked = [];
  await cut.focus();
  for (const key of ["Space", "ArrowLeft", "Home"]) await page.keyboard.press(key);
  await page.waitForTimeout(400);
  expect(asked, "no Player here: nothing").toEqual([]);
  await cut.focus();
  await page.keyboard.press("Enter");
  await expect.poll(() => asked).toEqual(["cut"]);
});

/** A presentation with one 65 s video, tapped. */
async function presentation(page: Page) {
  await page.goto("/prezentacie");
  await page.getByTestId("presentation-new-name").fill("Koncert");
  await page.getByTestId("presentation-create").click();
  await page
    .getByTestId("presentation-files")
    .setInputFiles([{ name: "Klip.mp4", mimeType: "video/mp4", buffer: Buffer.alloc(1000, 1) }]);
  await page.getByTestId("presentation-item-play").click();
  await expect(page.getByTestId("player-pos")).toHaveText("0:00 / 1:05");
}

test("a presentation's item starts at its start point; a tapped tile's Space pauses, never starts it over", async ({
  page,
  request,
}) => {
  await presentation(page);
  const start = page.getByTestId("presentation-trim-start");
  await start.fill("0:12,5");
  await start.press("Enter");
  await expect(start).toHaveValue("0:12,5");
  await page.keyboard.press("Home"); // in the field: its own
  await page.getByTestId("player-start").click();
  await expect.poll(seeks).toEqual([12_500]);
  await page.getByTestId("player-fwd10").click();
  await expect.poll(seeks).toEqual([12_500, 22_500]);
  await page.keyboard.press("Home");
  await expect.poll(seeks).toEqual([12_500, 22_500, 12_500]);

  const plays = async () => (await (await request.get("/__mock/play-video-calls")).json()).calls.length;
  const before = await plays();
  await page.getByTestId("presentation-item-play").focus();
  asked = [];
  await page.keyboard.press("Space");
  await expect.poll(() => asked.length).toBe(1);
  expect(["play", "pause"]).toContain(asked[0]);
  expect(await plays(), "the tile was not tapped again").toBe(before);
});

test.describe("on a phone", () => {
  test.use({ viewport: { width: 390, height: 844 }, hasTouch: true, isMobile: true });

  test("a finger drags the bar, not the page, and sees the picture above it", async ({ page, request }) => {
    await player(page, request, 20_000);
    const bar = (await page.getByTestId("player-seek").boundingBox())!;
    expect(bar.height).toBeGreaterThanOrEqual(44);
    const scroll = () => page.evaluate(() => window.scrollY);
    const before = await scroll();
    const cdp = await page.context().newCDPSession(page);
    const touch = (type: string, x?: number, y?: number) =>
      cdp.send("Input.dispatchTouchEvent", {
        type: type as "touchStart",
        touchPoints: x === undefined ? [] : [{ x, y: y! }],
      });

    // Down beside the knob, across, and 120 px up as a thumb does.
    const [a, b] = [await spot(page, 60_000), await spot(page, 190_000)];
    await touch("touchStart", a.x, a.y);
    await expect(page.getByTestId("scrub-time")).toHaveText("1:00");
    for (let i = 1; i <= 10; i++) await touch("touchMove", a.x + ((b.x - a.x) * i) / 10, a.y - 12 * i);
    await expect(page.getByTestId("scrub-time")).toHaveText("3:10");
    await touch("touchMove", b.x, b.y);
    await expect.poll(() => pictureIn(page, "scrub-picture")).toBe(95);
    const picture = (await page.getByTestId("scrub-picture").boundingBox())!;
    expect(picture.y + picture.height, "above the finger").toBeLessThan(b.y - 20);
    expect(picture.x).toBeGreaterThanOrEqual(0);
    expect(picture.x + picture.width, "inside the page").toBeLessThanOrEqual(390);
    expect(asked).toEqual([]);
    await touch("touchEnd");
    await expect.poll(() => asked).toEqual(["seek 190000"]);
    await page.waitForTimeout(500);
    expect(asked).toEqual(["seek 190000"]);
    expect(await scroll(), "the page stood still").toBe(before);
    expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBeLessThanOrEqual(390);

    // The three buttons fit in one row.
    const rows = ["player-start", "player-back10", "player-fwd10"].map(
      async (id) => (await page.getByTestId(id).boundingBox())!.y,
    );
    expect(new Set(await Promise.all(rows)).size).toBe(1);

    // A tap jumps.
    asked = [];
    const c = await spot(page, 40_000);
    await page.touchscreen.tap(c.x, c.y + 15);
    await expect.poll(() => asked).toEqual(["seek 40000"]);
  });

  test("a presentation's video is scrubbed the same way", async ({ page, request }) => {
    await presentation(page);
    await page.getByTestId("player-seek").evaluate((el) => el.scrollIntoView({ block: "center" }));
    const at = await spot(page, 30_000, 65_000);
    await page.touchscreen.tap(at.x, at.y);
    await expect.poll(() => asked).toEqual(["seek 30000"]);
    await expect(page.getByTestId("player-pos")).toHaveText("0:30 / 1:05");
    expect((await asks(request))[0]).toMatch(/\/scrub\/4$/);
  });
});
