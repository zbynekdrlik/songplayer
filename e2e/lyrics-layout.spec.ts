import { test, expect, Page } from "@playwright/test";

// #248 (mockup v2, approved 8.12.2026): Texty — the queue card, three counts,
// then ONE table of every playlist's songs with a search (the Prehľad rule),
// a state filter (Všetky / ★ overené / základné / chýba) and a playlist
// filter, instead of one section per playlist. The mock lists 3 playlists and
// answers each with the same 2 songs (★ "One", no lyrics "Two"): 6 rows.
// At 1280×800 and 390×844: no horizontal page scroll, zero console errors.

const ALLOWED_CONSOLE = [
  /WebSocket connection/,
  /favicon/,
  /integrity.*attribute.*ignored/, // Chrome SRI preload warning (crbug.com/981419)
];

let consoleMessages: string[] = [];

test.beforeEach(async ({ page }) => {
  consoleMessages = [];
  page.on("console", (msg) => {
    if (msg.type() === "error" || msg.type() === "warning") {
      consoleMessages.push(`[${msg.type()}] ${msg.text()}`);
    }
  });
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

test("notebook: one table, search + state + playlist filters, counts follow the playlist", async ({
  page,
}) => {
  await page.setViewportSize({ width: 1280, height: 800 });
  await page.goto("/lyrics");
  await expect(page.getByTestId("page-title")).toHaveText("Texty", { timeout: 10000 });
  const table = page.getByTestId("lyrics-table");
  const rows = table.locator(".song-row");
  await expect(rows).toHaveCount(6, { timeout: 10000 });
  await expect(page.locator(".lyrics-playlist-section")).toHaveCount(0);
  await expect(page.getByTestId("lyrics-count")).toHaveText("6 z 6 skladieb");
  await expect(page.getByTestId("lyrics-stat-text").locator("b")).toHaveText("3");
  await expect(page.getByTestId("lyrics-stat-star").locator("b")).toHaveText("3");
  await expect(page.getByTestId("lyrics-stat-missing").locator("b")).toHaveText("3");
  // Each row names its playlist.
  await expect(rows.first().getByTestId("lyrics-row-playlist")).toHaveText("Worship");

  // The state filter.
  await page.getByTestId("lyrics-filter-star").click();
  await expect(rows).toHaveCount(3);
  await expect(rows.first()).toContainText("One");
  await expect(page.getByTestId("lyrics-filter-star")).toHaveClass(/\bon\b/);
  await page.getByTestId("lyrics-filter-missing").click();
  await expect(rows).toHaveCount(3);
  await expect(rows.first()).toContainText("Two");
  await page.getByTestId("lyrics-filter-base").click();
  await expect(rows).toHaveCount(0);
  await page.getByTestId("lyrics-filter-all").click();
  await expect(rows).toHaveCount(6);

  // The search: any case, a word of title or artist.
  const search = page.getByTestId("lyrics-search");
  await search.fill("TWO");
  await expect(rows).toHaveCount(3);
  await expect(page.getByTestId("lyrics-count")).toHaveText("3 z 6 skladieb");
  await search.fill("nič také");
  await expect(rows).toHaveCount(0);
  await search.fill("");
  await expect(rows).toHaveCount(6);

  // The playlist filter narrows the table and the counts, and offers that
  // playlist's reprocess.
  await expect(page.getByTestId("lyrics-reprocess-playlist")).toHaveCount(0);
  await page.getByTestId("lyrics-playlist-filter").selectOption({ label: "Background" });
  await expect(rows).toHaveCount(2);
  await expect(rows.first().getByTestId("lyrics-row-playlist")).toHaveText("Background");
  await expect(page.getByTestId("lyrics-stat-star").locator("b")).toHaveText("1");
  await expect(page.getByTestId("lyrics-count")).toHaveText("2 z 2 skladieb");
  await expect(page.getByTestId("lyrics-reprocess-playlist")).toBeVisible();
  await noSideScroll(page);
});

test("phone: counts and filters wrap, no side scroll", async ({ page }) => {
  await page.setViewportSize({ width: 390, height: 844 });
  await page.goto("/lyrics");
  const rows = page.getByTestId("lyrics-table").locator(".song-row");
  await expect(rows).toHaveCount(6, { timeout: 10000 });
  await expect(page.getByTestId("lyrics-search")).toBeVisible();
  const stats = (await page.getByTestId("lyrics-stats").boundingBox())!;
  expect(stats.x + stats.width).toBeLessThanOrEqual(390);
  await noSideScroll(page);
});
