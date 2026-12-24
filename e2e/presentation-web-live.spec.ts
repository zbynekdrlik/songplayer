import { test, expect, type APIRequestContext, type Page } from "@playwright/test";

// #415: a web page in the Player's preview: what the operator does with the
// mouse, the wheel, the finger and the keyboard reaches the page that is
// open, at the page's own points, and its new picture comes back. One is
// opened by "▶ Živý náhľad" while it plays, or by its tile's ⋯ "Otvoriť" to
// prepare it without touching the program. Zero console errors is each
// test's last assertion.

const ALLOWED_CONSOLE = [
  /WebSocket connection/,
  /favicon/,
  /wasm.*instantiate/,
  /module specifier/,
  /integrity.*attribute.*ignored/,
];

let consoleMessages: string[] = [];

test.beforeEach(async ({ page, request }) => {
  consoleMessages = [];
  page.on("console", (msg) => {
    if (msg.type() === "error" || msg.type() === "warning") consoleMessages.push(`[${msg.type()}] ${msg.text()}`);
  });
  page.on("pageerror", (e) => consoleMessages.push(`[pageerror] ${e.message}`));
  await request.post("/__mock/presentations-reset");
  await request.post("/__mock/web-host", { data: { on: true } });
});

test.afterEach(async ({ request }) => {
  await request.post("/__mock/presentations-reset");
  expect(consoleMessages.filter((m) => !ALLOWED_CONSOLE.some((r) => r.test(m)))).toEqual([]);
});

type Said = { item: number; type: string; x?: number; y?: number; count?: number; dx?: number; dy?: number; key?: string; text?: string };

const mock = async (request: APIRequestContext): Promise<{ said: Said[]; opens: number; open: number[] }> =>
  (await request.get("/__mock/web-page")).json();

const said = async (request: APIRequestContext, type: string) =>
  (await mock(request)).said.filter((s) => s.type === type);

/** A presentation with two web pages, the strip of 1920×700 first; its id and theirs. */
async function pages(page: Page, request: APIRequestContext) {
  const made = await (await request.post("/api/v1/presentations", { data: { name: "Konferencia" } })).json();
  const items: number[] = [];
  for (const [title, height] of [["Slido", 700], ["Video", 1080]] as const) {
    const added = await request.post(`/api/v1/presentations/${made.id}/web-pages`, {
      data: { title, page: { url: "https://app.sli.do/event/x", height } },
    });
    items.push((await added.json()).item_id);
  }
  await page.goto("/prezentacie");
  await expect(page.getByTestId("presentation-item")).toHaveCount(2);
  return { id: made.id as number, items };
}

const tile = (page: Page, n: number) => page.getByTestId("presentation-item").nth(n);

async function open(page: Page, n: number) {
  await tile(page, n).getByTestId("presentation-item-menu").click();
  await tile(page, n).getByTestId("presentation-item-open").click();
}

/** The colour in the middle of the shown picture. */
const colour = (page: Page) =>
  page.getByTestId("player-page-picture").evaluate((el) => {
    const small = new OffscreenCanvas(1, 1).getContext("2d", { willReadFrequently: true })!;
    const c = el as HTMLCanvasElement;
    small.drawImage(c, c.width >> 1, c.height >> 1, 1, 1, 0, 0, 1, 1);
    const [r, g] = small.getImageData(0, 0, 1, 1).data;
    return r > 150 && g < 80 ? "red" : g > 150 && r < 80 ? "green" : `${r},${g}`;
  });

test("a page that plays is clicked, scrolled and typed into in the Player (#415)", async ({ page, request }) => {
  await page.setViewportSize({ width: 1600, height: 1000 });
  const { items } = await pages(page, request);
  await tile(page, 0).getByTestId("presentation-item-play").click();
  await expect(tile(page, 0).locator(".pres-now")).toHaveText("HRÁ");
  await expect(page.getByTestId("player-still")).toHaveText("Webová stránka — ovláda sa v náhľade.");
  // Pause and seek are the page's own.
  await expect(page.getByTestId("player-playpause")).toBeDisabled();
  await expect(page.locator(".player-seek-row")).toBeHidden();
  expect((await mock(request)).opens, "nothing is opened by itself").toBe(0);

  await page.getByTestId("preview-start").click();
  await expect(page.getByTestId("player-page-hint")).toHaveText("Stránka hrá — klikaj a píš priamo do nej.");
  await expect(page.getByTestId("preview-video")).toHaveCount(0);
  await expect.poll(() => colour(page)).toBe("red");

  // The strip lies in the middle of the 16:9 box; its corner is the page's.
  const canvas = page.getByTestId("player-page-picture");
  await canvas.scrollIntoViewIfNeeded();
  const box = (await canvas.boundingBox())!;
  const scale = box.width / 1920;
  const top = box.y + (box.height - 700 * scale) / 2;
  await page.mouse.click(box.x + 480 * scale, top + 350 * scale);
  await expect.poll(() => colour(page)).toBe("green");
  const [click] = await said(request, "click");
  expect(click.item).toBe(items[0]);
  expect(Math.abs(click.x! - 480), `x ${click.x}`).toBeLessThanOrEqual(3);
  expect(Math.abs(click.y! - 350), `y ${click.y}`).toBeLessThanOrEqual(3);
  // A double click is told as one: the page's second click has the count 2,
  // and one elsewhere counts anew.
  await page.mouse.dblclick(box.x + 960 * scale, top + 350 * scale);
  await page.mouse.click(box.x + 480 * scale, top + 350 * scale);
  await expect.poll(async () => (await said(request, "click")).map((s) => s.count)).toEqual([1, 1, 2, 1]);
  // Above the strip is no page.
  await page.mouse.click(box.x + 480 * scale, box.y + 4);
  expect(await said(request, "click")).toHaveLength(4);
  // The mouse's way is told too, gathered.
  await page.mouse.move(box.x + 100 * scale, top + 100 * scale);
  await page.mouse.move(box.x + 960 * scale, top + 350 * scale, { steps: 40 });
  await expect.poll(async () => Math.abs((await said(request, "move")).at(-1)!.x! - 960)).toBeLessThanOrEqual(3);
  expect((await said(request, "move")).length).toBeLessThan(40);

  const scrolled = await page.evaluate(() => window.scrollY);
  await page.mouse.wheel(0, 240);
  await expect
    .poll(async () => (await said(request, "scroll")).reduce((sum, s) => sum + s.dy!, 0))
    .toBe(-240);
  expect(await page.evaluate(() => window.scrollY), "the dashboard stays").toBe(scrolled);

  // Typing goes to the page, not to the Player's keys.
  await page.keyboard.type("Áno, ž");
  await page.keyboard.press("Space");
  await page.keyboard.press("Enter");
  await page.keyboard.press("Backspace");
  await page.keyboard.press("ArrowRight");
  await expect
    .poll(async () => (await mock(request)).said.filter((s) => s.type === "text" || s.type === "key").map((s) => s.text ?? `<${s.key}>`).join(""))
    .toBe("Áno,<space>ž<space><enter><backspace><right>");
  await expect(page.getByTestId("player-page-keys")).toHaveValue("\u200b");

  await page.getByTestId("player-page-reload").click();
  await expect.poll(() => colour(page)).toBe("red");
  await page.getByTestId("player-page-back").click();
  await expect.poll(() => said(request, "back")).toHaveLength(1);

  await page.getByTestId("preview-stop").click();
  await expect(page.getByTestId("player-page")).toHaveCount(0);
  await expect(page.getByTestId("preview-start")).toBeVisible();
  await expect.poll(async () => (await mock(request)).open).toEqual([]);
});

test("the next page is prepared while another plays, and goes live as it is (#415)", async ({ page, request }) => {
  const { items } = await pages(page, request);
  await tile(page, 0).getByTestId("presentation-item-play").click();
  await expect(tile(page, 0).locator(".pres-now")).toHaveText("HRÁ");
  await open(page, 1);
  await expect(page.getByTestId("player-page")).toHaveAttribute("data-item", String(items[1]));
  await expect(page.getByTestId("player-page-hint")).toHaveText("Príprava — stránka ešte nehrá, program sa nemení.");
  await expect(page.getByTestId("player-page-picture")).toBeInViewport({ ratio: 1 });
  await expect(page.getByTestId("preview-stop")).toBeInViewport({ ratio: 1 });
  await page.getByTestId("player-page-picture").click();
  await expect.poll(() => colour(page)).toBe("green");
  expect((await said(request, "click")).map((s) => s.item)).toEqual([items[1]]);
  await expect(tile(page, 0).locator(".pres-now")).toHaveText("HRÁ");

  // It goes live: the same view goes on, nothing is loaded again.
  await tile(page, 1).getByTestId("presentation-item-play").click();
  await expect(page.getByTestId("player-page-hint")).toHaveText("Stránka hrá — klikaj a píš priamo do nej.");
  expect(await colour(page)).toBe("green");
  expect((await mock(request)).opens).toBe(1);
  // Another page plays: the view goes with it.
  await tile(page, 0).getByTestId("presentation-item-play").click();
  await expect(page.getByTestId("player-page")).toHaveAttribute("data-item", String(items[0]));
  await expect.poll(async () => (await mock(request)).open).toEqual([items[0]]);
});

test("a page that is not there says why, on every page of the dashboard (#415)", async ({ page, request }) => {
  await pages(page, request);
  await tile(page, 0).getByTestId("presentation-item-play").click();
  await page.getByTestId("preview-start").click();
  await expect(page.getByTestId("player-page-note")).toHaveCount(0);
  await request.post("/__mock/web-page", { data: { state: "failed", reason: "Server neodpovedá." } });
  await expect(page.getByTestId("player-page-note")).toHaveText("Server neodpovedá. Skúsi sa znova.");
  await expect(page.getByTestId("player-still")).toHaveText("Server neodpovedá. Skúsi sa znova.");

  // The same Player on Program.
  await page.getByTestId("nav-dashboard").click();
  await page.getByTestId("playlist-picker-item").filter({ hasText: "Konferencia" }).click();
  await expect(page.getByTestId("player-still")).toHaveText("Server neodpovedá. Skúsi sa znova.");
  await request.post("/__mock/web-page", { data: { state: "ready" } });
  await expect(page.getByTestId("player-still")).toHaveText("Webová stránka — ovláda sa v náhľade.");
  await page.getByTestId("preview-start").click();
  await expect.poll(() => colour(page)).toBe("red");
});

test("a broken line is joined again and a page taken by another hand is opened again (#415)", async ({ page, context, request }) => {
  const { items } = await pages(page, request);
  await open(page, 0);
  await expect.poll(() => colour(page)).toBe("red");
  await request.post("/__mock/web-page", { data: { drop: true } });
  await expect(page.getByTestId("player-page-note")).toHaveText("Spojenie sa prerušilo, skúša sa znova…");
  await expect(page.getByTestId("player-page-note")).toHaveCount(0);
  expect((await mock(request)).opens).toBe(2);

  const other = await context.newPage();
  await other.goto("/prezentacie");
  await open(other, 1);
  await expect.poll(() => colour(other)).toBe("red");
  await expect(page.getByTestId("player-page-note")).toHaveText("Otvorená je iná stránka.");
  await page.waitForTimeout(3000);
  expect((await mock(request)).open, "it is not taken back by itself").toEqual([items[1]]);
  await page.getByTestId("player-page-open").click();
  await expect(page.getByTestId("player-page-note")).toHaveCount(0);
  await expect.poll(async () => (await mock(request)).open).toEqual([items[0]]);
  await expect(page.getByTestId("player-page-open")).toHaveCount(0);
  await other.close();
});

test("one operator goes from page to page without a word about another hand (#415)", async ({ page, request }) => {
  const { items } = await pages(page, request);
  await open(page, 0);
  await expect.poll(() => colour(page)).toBe("red");
  // Every text the view shows from now on.
  await page.evaluate(() => {
    const seen: string[] = ((window as any).seenNotes = []);
    new MutationObserver(() => {
      const note = document.querySelector('[data-testid="player-page-note"]')?.textContent;
      if (note) seen.push(note);
    }).observe(document.body, { childList: true, subtree: true, characterData: true });
  });
  for (const n of [1, 0]) {
    await open(page, n);
    await expect(page.getByTestId("player-page")).toHaveAttribute("data-item", String(items[n]));
    await expect.poll(async () => (await mock(request)).open).toEqual([items[n]]);
    await expect.poll(() => colour(page)).toBe("red");
  }
  // The program's change is no click: the view follows it.
  await tile(page, 0).getByTestId("presentation-item-play").click();
  await expect(page.getByTestId("player-page-hint")).toHaveText("Stránka hrá — klikaj a píš priamo do nej.");
  await tile(page, 1).getByTestId("presentation-item-play").click();
  await expect(page.getByTestId("player-page")).toHaveAttribute("data-item", String(items[1]));
  await expect.poll(async () => (await mock(request)).open).toEqual([items[1]]);
  await expect.poll(() => colour(page)).toBe("red");
  const seen: string[] = await page.evaluate(() => (window as any).seenNotes);
  expect(seen.filter((note) => note.includes("iná stránka"))).toEqual([]);
});

test("a view that waits opens by itself when the other hand is gone (#415)", async ({ page, context, request }) => {
  const { items } = await pages(page, request);
  await tile(page, 0).getByTestId("presentation-item-play").click();
  await page.getByTestId("preview-start").click();
  await expect.poll(async () => (await mock(request)).open).toEqual([items[0]]);
  const other = await context.newPage();
  await other.goto("/prezentacie");
  await open(other, 1);
  await expect(page.getByTestId("player-page-note")).toHaveText("Otvorená je iná stránka.");
  // The other view does not learn what plays (it asks every second): one that
  // saw its page go live would follow the program back with this one.
  const told = await (await request.get("/api/v1/ndi/health")).json();
  await other.route("**/api/v1/ndi/health", (route) => route.fulfill({ json: told }));
  // The program goes to the page of the other hand, and back.
  await tile(page, 1).getByTestId("presentation-item-play").click();
  await expect(page.getByTestId("player-page-note")).toHaveCount(0);
  await expect.poll(async () => (await mock(request)).open).toEqual([items[1], items[1]]);
  await tile(page, 0).getByTestId("presentation-item-play").click();
  await expect(page.getByTestId("player-page")).toHaveAttribute("data-item", String(items[0]));
  await expect(page.getByTestId("player-page-note")).toHaveText("Otvorená je iná stránka.");
  await expect(page.getByTestId("player-page-open")).toBeVisible();
  await other.getByTestId("preview-stop").click();
  await expect.poll(async () => (await mock(request)).open).toEqual([items[0]]);
  await expect(page.getByTestId("player-page-note")).toHaveCount(0);
  await expect(page.getByTestId("player-page-open")).toHaveCount(0);
  await expect.poll(() => colour(page)).toBe("red");
  await other.close();
});

test("a view that follows the program takes no page out of another hand (#415)", async ({ page, context, request }) => {
  const { id, items } = await pages(page, request);
  const added = await request.post(`/api/v1/presentations/${id}/web-pages`, { data: { title: "Tretia", page: { url: "https://p3.sk/" } } });
  items.push((await added.json()).item_id);
  await page.reload();
  await tile(page, 0).getByTestId("presentation-item-play").click();
  await expect(tile(page, 0).locator(".pres-now")).toHaveText("HRÁ");
  await page.getByTestId("preview-start").click();
  await expect.poll(async () => (await mock(request)).open).toEqual([items[0]]);

  // Somebody else prepares the second page; the program goes on to the third.
  const other = await context.newPage();
  await other.goto("/prezentacie");
  await open(other, 1);
  await expect.poll(async () => (await mock(request)).open).toEqual([items[1]]);
  await tile(page, 2).getByTestId("presentation-item-play").click();
  await expect(page.getByTestId("player-page")).toHaveAttribute("data-item", String(items[2]));
  await expect(page.getByTestId("player-page-note")).toHaveText("Otvorená je iná stránka.");
  expect((await mock(request)).open).toEqual([items[1]]);
  await other.getByTestId("player-page-picture").click();
  await expect.poll(() => colour(other)).toBe("green");
  // A click takes it.
  await page.getByTestId("player-page-open").click();
  await expect.poll(async () => (await mock(request)).open).toEqual([items[2]]);
  await expect(other.getByTestId("player-page-note")).toHaveText("Otvorená je iná stránka.");
  await other.close();
  // So does the start of the preview, for the page that plays.
  await page.getByTestId("preview-stop").click();
  const third = await context.newPage();
  await third.goto("/prezentacie");
  await open(third, 1);
  await expect.poll(async () => (await mock(request)).open).toEqual([items[1]]);
  await page.getByTestId("preview-start").click();
  await expect.poll(async () => (await mock(request)).open).toEqual([items[2]]);
  await third.close();
});

test("a picture that is none is passed over (#415)", async ({ page, request }) => {
  await pages(page, request);
  await open(page, 0);
  await expect.poll(() => colour(page)).toBe("red");
  await request.post("/__mock/web-page", { data: { broken: true } });
  await page.getByTestId("player-page-picture").click();
  await expect.poll(() => colour(page)).toBe("green");
});

test.describe("on a phone", () => {
  test.use({ viewport: { width: 390, height: 844 }, hasTouch: true });

  test("a tap clicks, a swipe scrolls the page, the keyboard comes when asked (#415)", async ({ page, context, request }) => {
    await pages(page, request);
    await open(page, 1);
    await expect.poll(() => colour(page)).toBe("red");
    const canvas = page.getByTestId("player-page-picture");
    const box = (await canvas.boundingBox())!;
    expect(box.x + box.width).toBeLessThanOrEqual(390);
    const [x, y] = [box.x + box.width / 2, box.y + box.height / 2];
    await page.touchscreen.tap(x, y);
    await expect.poll(() => colour(page)).toBe("green");
    await expect(page.getByTestId("player-page-keys")).not.toBeFocused();

    const cdp = await context.newCDPSession(page);
    const touch = (type: string, points: { x: number; y: number }[]) =>
      cdp.send("Input.dispatchTouchEvent", { type: type as "touchStart", touchPoints: points });
    await touch("touchStart", [{ x, y }]);
    for (let i = 1; i <= 8; i++) await touch("touchMove", [{ x, y: y - i * 10 }]);
    await touch("touchEnd", []);
    const down = (80 * 1920) / box.width;
    await expect
      .poll(async () => Math.abs((await said(request, "scroll")).reduce((sum, s) => sum + s.dy!, 0) + down))
      .toBeLessThan(10);
    expect(await said(request, "click")).toHaveLength(1);

    await page.getByTestId("player-page-type").click();
    await expect(page.getByTestId("player-page-keys")).toBeFocused();
    await page.keyboard.type("ok");
    await expect.poll(async () => (await said(request, "text")).map((s) => s.text).join("")).toBe("ok");
  });
});
