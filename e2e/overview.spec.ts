import { test, expect, Page } from "@playwright/test";

// #248 (mockup v2, approved 8.12.2026): Prehľad in three columns on a
// notebook — sources (Hudba / Prezentácie) | now playing | the song list
// with its search — stacked on a phone. At 1280×800 and 390×844: no
// horizontal page scroll, zero console errors. The program bar names the
// on-program source once ("● Na programe" + its name, no second label).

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
  await request.post("/__mock/dabing-reset");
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

test("notebook: sources | now playing | songs side by side, the search filters", async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 800 });
  await page.goto("/");
  await expect(page.getByTestId("page-title")).toHaveText("Program", { timeout: 10000 });
  // The old page heading is gone: the top bar names the page.
  await expect(page.getByRole("heading", { name: "Playlisty" })).toHaveCount(0);

  const sources = page.getByTestId("playlist-picker-list");
  const now = page.getByTestId("ov-now");
  const songs = page.getByTestId("ov-songs");
  await expect(songs.getByTestId("song-row").first()).toBeVisible({ timeout: 10000 });
  const [s, n, g] = [
    (await sources.boundingBox())!,
    (await now.boundingBox())!,
    (await songs.boundingBox())!,
  ];
  // Three columns, left to right, their tops on one line, none overlapping.
  expect(s.x + s.width).toBeLessThanOrEqual(n.x);
  expect(n.x + n.width).toBeLessThanOrEqual(g.x);
  expect(Math.abs(n.y - g.y)).toBeLessThan(2);
  expect(g.x + g.width).toBeLessThanOrEqual(1280);
  // The song list sits beside the player, inside the first screen.
  expect(g.y).toBeLessThan(400);

  // Sources grouped; no presentation in the mock, so no Prezentácie group.
  await expect(page.getByTestId("picker-group-music")).toHaveText("Hudba");
  await expect(page.getByTestId("picker-group-presentations")).toHaveCount(0);
  // The work area's card no longer carries its own song list.
  await expect(now.getByTestId("playlist-songs-toggle")).toHaveCount(0);

  // The program bar says the on-program source once.
  await expect(page.getByTestId("program-source")).toHaveText("Worship");

  // The search: a word of the title, of the artist, any case; no match = none.
  const search = songs.getByTestId("video-list-search");
  await expect(search).toHaveAttribute("placeholder", "Hľadať v Worship…");
  const rows = songs.getByTestId("song-row");
  const all = await rows.count();
  expect(all).toBeGreaterThan(1);
  await search.fill("AMAZING");
  await expect(rows).toHaveCount(1);
  await expect(rows.first()).toContainText("Amazing Grace");
  await search.fill("rick astley");
  await expect(rows).toHaveCount(1);
  await expect(rows.first()).toContainText("Never Gonna Give You Up");
  await search.fill("nič také");
  await expect(rows).toHaveCount(0);
  await search.fill("");
  await expect(rows).toHaveCount(all);
  await noSideScroll(page);
});

test("phone: one column, the source dropdown, no side scroll", async ({ page }) => {
  await page.setViewportSize({ width: 390, height: 844 });
  await page.goto("/");
  await expect(page.getByTestId("page-title")).toHaveText("Program", { timeout: 10000 });
  await expect(page.getByTestId("playlist-picker-select")).toBeVisible();
  await expect(page.getByTestId("playlist-picker-list")).toBeHidden();
  const now = (await page.getByTestId("ov-now").boundingBox())!;
  const songs = page.getByTestId("ov-songs");
  await expect(songs.getByTestId("song-row").first()).toBeVisible({ timeout: 10000 });
  const g = (await songs.boundingBox())!;
  // Stacked: the songs under the player, each the page's width.
  expect(g.y).toBeGreaterThanOrEqual(now.y + now.height);
  expect(g.width).toBeLessThanOrEqual(390);
  await noSideScroll(page);
});
