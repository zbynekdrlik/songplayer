import { test, expect, Page } from "@playwright/test";

// #248 (mockup v2, approved 8.12.2026): Naživo — on a notebook the set list
// and the "add songs" panel (the catalog with its search, then the YouTube
// link) stand side by side, the panel always open; on a phone they stack and
// the panel folds behind its toggle. At 1280×800 and 390×844: no horizontal
// page scroll, zero console errors.

const ALLOWED_CONSOLE = [
  /WebSocket connection/,
  /favicon/,
  /integrity.*attribute.*ignored/, // Chrome SRI preload warning (crbug.com/981419)
];

let consoleMessages: string[] = [];

test.beforeEach(async ({ page, request }) => {
  consoleMessages = [];
  page.on("console", (msg) => {
    if (msg.type() === "error" || msg.type() === "warning") {
      consoleMessages.push(`[${msg.type()}] ${msg.text()}`);
    }
  });
  await request.post("/__mock/live-reset");
});

test.afterEach(async () => {
  const real = consoleMessages.filter(
    (m) => !ALLOWED_CONSOLE.some((r) => r.test(m)),
  );
  expect(real).toEqual([]);
});

async function noSideScroll(page: Page) {
  const { scroll, client } = await page.evaluate(() => ({
    scroll: document.documentElement.scrollWidth,
    client: document.documentElement.clientWidth,
  }));
  expect(scroll).toBeLessThanOrEqual(client);
}

test("notebook: set list | catalog side by side, the catalog search filters", async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 800 });
  await page.goto("/live");
  await expect(page.getByTestId("page-title")).toHaveText("Naživo", { timeout: 10000 });
  const setlist = page.getByTestId("live-setlist-col");
  const add = page.getByTestId("live-add-col");
  await expect(setlist).toBeVisible({ timeout: 10000 });
  // The panel is open without a click; its toggle is a phone thing.
  await expect(page.getByTestId("live-add-toggle")).toBeHidden();
  const catalog = add.locator(".live-catalog");
  await expect(catalog).toBeVisible();
  await expect(add.getByTestId("import-box")).toBeVisible();

  const [s, a] = [(await setlist.boundingBox())!, (await add.boundingBox())!];
  expect(s.x + s.width).toBeLessThanOrEqual(a.x);
  expect(Math.abs(s.y - a.y)).toBeLessThan(2);
  expect(a.x + a.width).toBeLessThanOrEqual(1280);
  // The player sits under both columns.
  const player = (await page.locator(".live-section-player").boundingBox())!;
  expect(player.y).toBeGreaterThanOrEqual(Math.max(s.y + s.height, a.y + a.height) - 1);

  // The search: the Prehľad rule — any case, a word of title or artist.
  const search = add.getByTestId("live-catalog-search");
  await expect(search).toHaveAttribute("placeholder", "Hľadať v katalógu (2 skladieb)…");
  await catalog.locator('input[type="checkbox"]').uncheck();
  const rows = catalog.getByTestId("song-row");
  await expect(rows).toHaveCount(2);
  await search.fill("TWO");
  await expect(rows).toHaveCount(1);
  await expect(rows.first()).toContainText("Two");
  await search.fill("artist");
  await expect(rows).toHaveCount(2);
  await search.fill("nič také");
  await expect(rows).toHaveCount(0);
  await search.fill("");
  await expect(rows).toHaveCount(2);
  await noSideScroll(page);
});

test("phone: stacked, the add panel folded until its toggle, no side scroll", async ({ page }) => {
  await page.setViewportSize({ width: 390, height: 844 });
  await page.goto("/live");
  const setlist = page.getByTestId("live-setlist-col");
  const add = page.getByTestId("live-add-col");
  await expect(setlist).toBeVisible({ timeout: 10000 });
  const toggle = page.getByTestId("live-add-toggle");
  await expect(toggle).toBeVisible();
  await expect(add.locator(".live-catalog")).toBeHidden();
  const s = (await setlist.boundingBox())!;
  const a = (await add.boundingBox())!;
  expect(a.y).toBeGreaterThanOrEqual(s.y + s.height);
  expect(a.width).toBeLessThanOrEqual(390);
  await noSideScroll(page);

  await toggle.click();
  await expect(add.locator(".live-catalog")).toBeVisible();
  await expect(add.getByTestId("live-catalog-search")).toBeVisible();
  await noSideScroll(page);
});
