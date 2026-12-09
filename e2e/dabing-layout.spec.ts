import { test, expect, Page } from "@playwright/test";

// #248 (mockup v2, approved 8.12.2026): Dabing in the shared components and
// the Naživo frame — the shared Player on the left, the shared ImportBox and
// the dub list (shared SongRow) in a 380 px column on the right; stacked on a
// phone. At 1280×800 and 390×844: no horizontal page scroll, zero console
// errors.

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
  await request.post("/__mock/dabing-add", {
    data: { video_id: 4343, title: "Kázeň rozloženie", dub_status: "ready" },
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

test("notebook: the Player | import + dub list side by side", async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 800 });
  await page.goto("/dabing");
  await expect(page.getByTestId("page-title")).toHaveText("Dabing", { timeout: 10000 });
  const left = page.getByTestId("dabing-player-col");
  const right = page.getByTestId("dabing-add-col");
  await expect(left.getByTestId("player")).toBeVisible({ timeout: 15000 });
  await expect(right.getByTestId("import-box")).toBeVisible();
  await expect(
    right.locator('[data-testid="dabing-list"] [data-testid="song-row"][data-video-id="4343"]'),
  ).toBeVisible({ timeout: 10000 });
  const [l, r] = [(await left.boundingBox())!, (await right.boundingBox())!];
  expect(l.x + l.width).toBeLessThanOrEqual(r.x);
  expect(Math.abs(l.y - r.y)).toBeLessThan(2);
  expect(Math.round(r.width)).toBe(380);
  expect(r.x + r.width).toBeLessThanOrEqual(1280);
  await noSideScroll(page);
});

test("phone: stacked, no side scroll", async ({ page }) => {
  await page.setViewportSize({ width: 390, height: 844 });
  await page.goto("/dabing");
  const left = page.getByTestId("dabing-player-col");
  const right = page.getByTestId("dabing-add-col");
  await expect(left.getByTestId("player")).toBeVisible({ timeout: 15000 });
  await expect(right.getByTestId("import-box")).toBeVisible();
  const [l, r] = [(await left.boundingBox())!, (await right.boundingBox())!];
  expect(r.y).toBeGreaterThanOrEqual(l.y + l.height);
  expect(r.width).toBeLessThanOrEqual(390);
  await noSideScroll(page);
});
