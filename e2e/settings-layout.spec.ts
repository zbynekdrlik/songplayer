import { test, expect, Page } from "@playwright/test";

// #248 (mockup v2, approved 8.12.2026): Nastavenia — the categories in a left
// column, one shown at a time (`/settings#<key>` opens one), and every
// committed change saved at once (no "Uložiť nastavenia" button). At
// 1280×800 and 390×844: no horizontal page scroll, zero console errors.

const ALLOWED_CONSOLE = [
  /WebSocket connection/,
  /favicon/,
  /integrity.*attribute.*ignored/, // Chrome SRI preload warning (crbug.com/981419)
];

const CATEGORIES = [
  ["program", "Program a prechody"],
  ["outputs", "Zvukové výstupy"],
  ["playlist-audio", "Zvuk playlistov"],
  ["video", "Video a výstupy Spout"],
  ["ai", "Texty a AI"],
  ["dabing", "Dabing"],
  ["inputs", "Vstupy (NDI, Companion)"],
  ["connections", "Pripojenia (OBS, Resolume)"],
  ["system", "Systém a dáta"],
];

let consoleMessages: string[] = [];

test.beforeEach(async ({ page, request }) => {
  consoleMessages = [];
  page.on("console", (msg) => {
    if (msg.type() === "error" || msg.type() === "warning") {
      consoleMessages.push(`[${msg.type()}] ${msg.text()}`);
    }
  });
  await request.post("/__mock/settings-reset");
});

test.afterEach(async ({ request }) => {
  await request.post("/__mock/settings-reset");
  const real = consoleMessages.filter((m) => !ALLOWED_CONSOLE.some((r) => r.test(m)));
  expect(real).toEqual([]);
});

async function noSideScroll(page: Page) {
  const { scroll, client } = await page.evaluate(() => ({
    scroll: document.documentElement.scrollWidth,
    client: document.documentElement.clientWidth,
  }));
  expect(scroll).toBeLessThanOrEqual(client);
}

test("notebook: categories on the left, one shown, a change saved at once", async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 800 });
  const patches: Record<string, unknown>[] = [];
  page.on("request", (req) => {
    if (req.method() === "PATCH" && /\/api\/v1\/settings$/.test(req.url())) {
      patches.push(req.postDataJSON());
    }
  });
  await page.goto("/settings");
  await expect(page.getByTestId("page-title")).toHaveText("Nastavenia", { timeout: 10000 });
  const cats = page.getByTestId("settings-cats").locator("button");
  await expect(cats).toHaveText(CATEGORIES.map(([, label]) => label));
  // The first category is shown, the others hidden.
  await expect(page.getByTestId("settings-cat-program")).toHaveClass(/\bon\b/);
  await expect(page.getByTestId("settings-program-transition")).toBeVisible();
  await expect(page.getByTestId("settings-remote")).toBeHidden();
  await expect(page.getByTestId("settings-audio-outputs")).toBeHidden();
  // The column is left of the content, on one top line.
  const nav = (await page.getByTestId("settings-cats").boundingBox())!;
  const body = (await page.locator(".settings-body").boundingBox())!;
  expect(nav.x + nav.width).toBeLessThanOrEqual(body.x);
  expect(Math.abs(nav.y - body.y)).toBeLessThan(2);

  // Another category: only its blocks, and the URL names it.
  await page.getByTestId("settings-cat-inputs").click();
  await expect(page.getByTestId("settings-remote")).toBeVisible();
  await expect(page.getByTestId("settings-ndi-input")).toBeVisible();
  await expect(page.getByTestId("settings-program-transition")).toBeHidden();
  await expect(page).toHaveURL(/#inputs$/);

  // No save button: the click is saved at once, alone.
  await expect(page.getByRole("button", { name: "Uložiť nastavenia" })).toHaveCount(0);
  await page.getByTestId("settings-remote-enabled").click();
  await expect(page.getByTestId("settings-save-status")).toHaveText("Uložené");
  await expect(page.getByTestId("settings-save-status")).toHaveAttribute("data-pending", "0");
  expect(patches).toHaveLength(1);
  expect(patches[0]["remote_ws_enabled"]).toBe("true");
  await noSideScroll(page);

  // A deep link opens its category; an unknown one the first.
  await page.goto("/settings#ai");
  await expect(page.getByTestId("settings-cat-ai")).toHaveClass(/\bon\b/);
  await expect(page.getByTestId("settings-gemini-model")).toBeVisible({ timeout: 10000 });
  await page.goto("/settings#nope");
  await expect(page.getByTestId("settings-cat-program")).toHaveClass(/\bon\b/, { timeout: 10000 });
});

test("phone: the categories wrap above the content, no side scroll", async ({ page }) => {
  await page.setViewportSize({ width: 390, height: 844 });
  await page.goto("/settings");
  const nav = page.getByTestId("settings-cats");
  await expect(nav).toBeVisible({ timeout: 10000 });
  await expect(page.getByTestId("settings-program-transition")).toBeVisible();
  const n = (await nav.boundingBox())!;
  const b = (await page.locator(".settings-body").boundingBox())!;
  expect(b.y).toBeGreaterThanOrEqual(n.y + n.height);
  expect(n.x + n.width).toBeLessThanOrEqual(390);
  await noSideScroll(page);
  await page.getByTestId("settings-cat-system").click();
  await expect(page.getByTestId("settings-program-transition")).toBeHidden();
  await noSideScroll(page);
});
