import { test, expect, Page } from "@playwright/test";

// #248 (mockup v2, approved 8.12.2026): the shared shell — an icon rail on a
// notebook, a bottom tab bar on a phone whose "Viac" opens the rail's other
// pages, a top bar with the page's title and the health bar as pills (a fine
// segment = dot + short name, a click opens /stav, which shows every text),
// and the program bar's cuts grouped Hudba / Ostatné. At 1280×800 and
// 390×844: no horizontal page scroll, zero console errors.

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

test("notebook: the rail navigates, the title follows, the pills open Stav", async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 800 });
  await page.goto("/");
  const nav = page.getByTestId("navbar");
  await expect(nav).toBeVisible({ timeout: 10000 });
  // The rail stands on the left edge, full height.
  const box = (await nav.boundingBox())!;
  expect(box.x).toBe(0);
  expect(box.height).toBeGreaterThan(700);
  await expect(page.getByTestId("page-title")).toHaveText("Program");
  // Phone-only tabs are not on the rail.
  await expect(page.getByTestId("nav-more")).toBeHidden();
  await expect(page.getByTestId("nav-block")).toBeHidden();

  // The program bar's groups.
  await expect(page.getByTestId("program-group-music")).toContainText("Hudba");
  // #379: Blank has its own place; "Ostatné" shows only with OBS manuál or
  // the share.
  await expect(page.getByTestId("program-group-other")).toHaveCount(0);
  await expect(page.getByTestId("program-control").getByTestId("program-cut").last()).toHaveText("Blank");
  await expect(page.getByTestId("program-group-presentations")).toHaveCount(0);

  // A fine segment is a pill with its short name; its text stays the tooltip.
  const tools = page.getByTestId("health-tools");
  await expect(tools).toHaveAttribute("data-short", "Nástroje");
  await expect(tools).toHaveAttribute("title", /Nástroje|yt-dlp/);
  await noSideScroll(page);

  await page.getByTestId("nav-lyrics").click();
  await expect(page).toHaveURL(/\/lyrics$/);
  await expect(page.getByTestId("page-title")).toHaveText("Texty");

  // A click on a pill opens Stav, with every text and the LAN link.
  await tools.click();
  await expect(page).toHaveURL(/\/stav$/);
  await expect(page.getByTestId("page-title")).toHaveText("Stav systému");
  const status = page.getByTestId("status-page");
  await expect(status.getByTestId("health-tools")).toContainText("Nástroje:");
  await expect(status.getByTestId("health-lan").getByRole("link")).toBeVisible();
  await expect(page.getByTestId("nav-status")).toHaveClass(/active/);
  await noSideScroll(page);
});

// #379: a real phone has touch and a scrollbar that takes no width; a mouse
// window this narrow keeps the scrollbar's place, so its bar is not 390 wide.
test.describe("phone", () => {
  test.use({ viewport: { width: 390, height: 844 }, hasTouch: true, isMobile: true });

  test("phone: the bottom bar, its Viac sheet, no side scroll", async ({ page }) => {
    await page.goto("/");
    const nav = page.getByTestId("navbar");
    await expect(nav).toBeVisible({ timeout: 10000 });
    const box = (await nav.boundingBox())!;
    // A bar across the bottom.
    expect(box.width).toBe(390);
    expect(box.y + box.height).toBeGreaterThan(830);
    for (const id of ["nav-dashboard", "nav-live", "nav-presentations", "nav-block", "nav-more"]) {
      await expect(page.getByTestId(id)).toBeVisible();
    }
    await expect(page.getByTestId("nav-settings")).toBeHidden();
    await noSideScroll(page);

    await page.getByTestId("nav-more").click();
    await expect(page.getByTestId("nav-more")).toHaveAttribute("aria-expanded", "true");
    await page.getByTestId("nav-settings").click();
    await expect(page).toHaveURL(/\/settings$/);
    await expect(page.getByTestId("page-title")).toHaveText("Nastavenia");
    // Choosing a page closes the sheet.
    await expect(page.getByTestId("nav-settings")).toBeHidden();
    await noSideScroll(page);

    await page.getByTestId("nav-block").click();
    await expect(page).toHaveURL(/\/blok$/);
    await noSideScroll(page);
  });
});
