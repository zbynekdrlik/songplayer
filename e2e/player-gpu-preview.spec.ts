import { test, expect, APIRequestContext } from "@playwright/test";

// #279 P3b: a playlist whose pipeline decodes its song GPU-resident (its
// `/api/v1/ndi/health` row's `gpu_decoded`) offers its live preview like any
// other: the pictures are made small on the graphics card for it. Zero
// console errors, per browser-console-zero-errors.md.

const ALLOWED_CONSOLE = [
  /WebSocket connection/,
  /favicon/,
  /wasm.*instantiate/,
  /module specifier/,
  /integrity.*attribute.*ignored/,
];

let consoleMessages: string[] = [];

test.beforeEach(async ({ page, request }) => {
  await request.post("/__mock/ndi-health-reset");
  consoleMessages = [];
  page.on("console", (msg) => {
    if (msg.type() === "error" || msg.type() === "warning") {
      consoleMessages.push(`[${msg.type()}] ${msg.text()}`);
    }
  });
});

test.afterEach(async ({ request }) => {
  // The health rows are global in-memory mock state: never leak them.
  await request.post("/__mock/ndi-health-reset");
  const real = consoleMessages.filter(
    (m) => !ALLOWED_CONSOLE.some((r) => r.test(m)),
  );
  expect(real).toEqual([]);
});

/** Worship's (1) health row says its song decodes on the GPU, or not. */
async function worshipGpuDecoded(request: APIRequestContext, gpu: boolean) {
  const rows = await (await request.get("/api/v1/ndi/health")).json();
  const worship = rows.find((r: { playlist_id: number }) => r.playlist_id === 1);
  expect(worship, "the default fixture has Worship's row").toBeTruthy();
  worship.gpu_decoded = gpu;
  const set = await request.post("/__mock/ndi-health", { data: rows });
  expect(set.ok()).toBeTruthy();
}

test("a song decoded on the GPU offers its live preview (#279 P3b)", async ({
  page,
  request,
}) => {
  await worshipGpuDecoded(request, true);
  // Worship plays on program (the replay); `?playlist=1` opens its card.
  await page.goto("/?playlist=1");
  const card = page.locator(".playlist-card");
  await expect(page.getByTestId("player-state")).toHaveText("Hrá", { timeout: 15000 });
  // The page has read the health row (a 1 Hz poll).
  const poll = await page.waitForResponse(/\/api\/v1\/ndi\/health/);
  const rows = await poll.json();
  expect(rows.find((r: { playlist_id: number }) => r.playlist_id === 1).gpu_decoded).toBe(true);
  await expect(card.getByTestId("preview-start")).toBeVisible({ timeout: 10000 });
});
