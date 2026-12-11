import { test, expect, type APIRequestContext, type Page } from "@playwright/test";

// #378: a presentation's slideshow row "Automaticky prepínať · čas na fotku ·
// prelínanie · dookola", saved on every change (owner's ROZHODNUTÉ
// 11.12.2026: 5 s a photo, 1 s fade, loop), on a desktop and on a phone;
// and the page following the server's advance to the next photo. The mock
// stores the settings like the server and, at `/__mock/presentation-ended`,
// plays the next item as the server's engine does. The advance itself
// (the engine, the pipeline's crossfade) is pinned by the Rust tests and
// live by `post-deploy-presentation.spec.ts`. Zero console errors is each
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
  await request.post("/__mock/presentations-reset");
});

test.afterEach(async ({ request }) => {
  await request.post("/__mock/presentations-reset");
  expect(consoleMessages.filter((m) => !ALLOWED_CONSOLE.some((r) => r.test(m)))).toEqual([]);
});

type Show = { on: boolean; slide_ms: number; fade_ms: number; loop: boolean };

async function mock(request: APIRequestContext) {
  return await (await request.get("/__mock/presentations")).json();
}

async function stored(request: APIRequestContext): Promise<Show> {
  const m = await mock(request);
  return (Object.values(m.presentations)[0] as { slideshow: Show }).slideshow;
}

async function puts(request: APIRequestContext): Promise<number> {
  return (await mock(request)).slideshowPuts.length;
}

/** A presentation of three photos, its page open. */
async function photos(page: Page) {
  await page.goto("/prezentacie");
  await page.getByTestId("presentation-new-name").fill("Fotky Afrika");
  await page.getByTestId("presentation-create").click();
  await expect(page.getByTestId("presentation-status")).toHaveText("Prezentácia vytvorená.");
  await page.getByTestId("presentation-files").setInputFiles(
    ["Prvá.jpg", "Druhá.jpg", "Tretia.jpg"].map((name, i) => ({
      name,
      mimeType: "image/jpeg",
      buffer: Buffer.alloc(1000 + i, i + 1),
    })),
  );
  await expect(page.getByTestId("presentation-item")).toHaveCount(3, { timeout: 15000 });
}

/** Type `text` into a field and commit it (Enter = `change`). */
async function typeInto(page: Page, testid: string, text: string) {
  const field = page.getByTestId(testid);
  await field.fill(text);
  await field.press("Enter");
}

for (const [label, size] of [
  ["a desktop", { width: 1600, height: 1000 }],
  ["a phone", { width: 390, height: 844 }],
] as const) {
  test(`the slideshow row saves each change at once on ${label} (#378)`, async ({ page, request }) => {
    await page.setViewportSize(size);
    await photos(page);
    const row = page.getByTestId("presentation-slideshow");
    await expect(row).toBeVisible();
    await expect(row).toHaveAttribute("data-on", "false");
    await expect(page.getByTestId("presentation-slideshow-slide")).toHaveValue("5");
    await expect(page.getByTestId("presentation-slideshow-fade")).toHaveValue("1");
    await expect(page.getByTestId("presentation-slideshow-loop")).not.toBeChecked();
    await expect(row).toContainText("Automaticky prepínať");
    await expect(row).toContainText("čas na fotku");
    await expect(row).toContainText("prelínanie");
    await expect(row).toContainText("dookola");

    // The owner's set: on, 5 s, 1 s, round and round. One PUT a change.
    await page.getByTestId("presentation-slideshow-on").check();
    await expect.poll(() => stored(request)).toEqual({ on: true, slide_ms: 5000, fade_ms: 1000, loop: false });
    await page.getByTestId("presentation-slideshow-loop").check();
    await expect.poll(() => stored(request)).toEqual({ on: true, slide_ms: 5000, fade_ms: 1000, loop: true });
    await typeInto(page, "presentation-slideshow-slide", "3");
    await expect.poll(() => stored(request)).toEqual({ on: true, slide_ms: 3000, fade_ms: 1000, loop: true });
    await typeInto(page, "presentation-slideshow-fade", "0,5");
    await expect.poll(() => stored(request)).toEqual({ on: true, slide_ms: 3000, fade_ms: 500, loop: true });
    expect(await puts(request)).toBe(4);

    // Refused on the page, in Slovak, nothing sent; the typed text stays.
    await typeInto(page, "presentation-slideshow-slide", "0,5");
    await expect(page.getByTestId("presentation-slideshow-note")).toHaveText("Čas na fotku je 1 s až 1 h.");
    await expect(page.getByTestId("presentation-slideshow-slide")).toHaveValue("0,5");
    await typeInto(page, "presentation-slideshow-fade", "päť");
    await expect(page.getByTestId("presentation-slideshow-note")).toHaveText(
      "Zadaj čas v sekundách, napr. 5 alebo 1,5.",
    );
    // A correct time clears the note and is stored.
    await typeInto(page, "presentation-slideshow-slide", "4");
    await expect(page.getByTestId("presentation-slideshow-note")).toBeHidden();
    await expect.poll(() => stored(request)).toEqual({ on: true, slide_ms: 4000, fade_ms: 500, loop: true });
    expect(await puts(request)).toBe(5);

    // Quick changes land in order: the last one is what is stored, and the
    // page's 2 s read never puts an older value back under the box.
    const loop = page.getByTestId("presentation-slideshow-loop");
    await loop.uncheck();
    await loop.check();
    await loop.uncheck();
    await expect.poll(() => stored(request)).toEqual({ on: true, slide_ms: 4000, fade_ms: 500, loop: false });
    await page.waitForTimeout(2_500);
    await expect(loop).not.toBeChecked();
    expect(await stored(request)).toEqual({ on: true, slide_ms: 4000, fade_ms: 500, loop: false });

    // The row on a phone: every control inside the page, nothing sideways.
    const width = await page.evaluate(() => document.documentElement.scrollWidth <= document.documentElement.clientWidth);
    expect(width, "no horizontal scroll").toBe(true);

    // A reload reads what was stored.
    await page.reload();
    await expect(page.getByTestId("presentation-item")).toHaveCount(3);
    await expect(page.getByTestId("presentation-slideshow")).toHaveAttribute("data-on", "true");
    await expect(page.getByTestId("presentation-slideshow-slide")).toHaveValue("4");
    await expect(page.getByTestId("presentation-slideshow-fade")).toHaveValue("0,5");
    await expect(page.getByTestId("presentation-slideshow-loop")).not.toBeChecked();
  });
}

test("the page follows the slideshow to the next photo and round again (#378)", async ({ page, request }) => {
  await page.setViewportSize({ width: 1600, height: 1000 });
  await photos(page);
  await page.getByTestId("presentation-slideshow-on").check();
  await page.getByTestId("presentation-slideshow-loop").check();
  await expect.poll(async () => (await stored(request)).loop).toBe(true);
  const playlist_id = Number(Object.keys((await mock(request)).presentations)[0]);
  const tile = (n: number) => page.getByTestId("presentation-item").nth(n);

  // A tap on the second photo: the show goes on from there.
  await tile(1).getByTestId("presentation-item-play").click();
  await expect(tile(1)).toHaveClass(/live/);
  for (const n of [2, 0, 1]) {
    const ended = await (await request.post("/__mock/presentation-ended", { data: { playlist_id } })).json();
    expect(ended.next).not.toBeNull();
    await expect(tile(n), `photo ${n + 1} plays`).toHaveClass(/live/);
    await expect(page.getByTestId("presentation-item").and(page.locator(".live"))).toHaveCount(1);
  }

  // Loop off: the last photo ends the show.
  await page.getByTestId("presentation-slideshow-loop").uncheck();
  await expect.poll(async () => (await stored(request)).loop).toBe(false);
  await request.post("/__mock/presentation-ended", { data: { playlist_id } });
  await expect(tile(2)).toHaveClass(/live/);
  const last = await (await request.post("/__mock/presentation-ended", { data: { playlist_id } })).json();
  expect(last.next).toBeNull();
  await expect(page.locator(".presentation-item.live")).toHaveCount(0);
});
