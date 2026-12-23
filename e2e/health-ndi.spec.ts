import { test, expect } from "@playwright/test";

// #357 — the owner's rule: NDI must never appear on the Dante network. While
// SP-program's own NDI listing is a fault (`ndi.discoverable.state` on
// `GET /api/v1/program`: `on_dante_network`, or `not_discoverable`), the
// shared HealthBar shows a red segment naming it; otherwise there is none.
// The program bar polls `GET /api/v1/program` every second, so a change shows
// up without a reload. Runs against the mock.

const ALLOWED_CONSOLE = [
  /WebSocket connection/, // WS reconnect messages are expected
  /favicon/, // favicon not served by mock
  /wasm.*instantiate/, // WASM instantiation warnings in test env
  /module specifier/, // module resolution in test env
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
  await request.post("/__mock/program-reset");
});

test.afterEach(async ({ request }) => {
  await request.post("/__mock/program-reset");
  const real = consoleMessages.filter(
    (m) => !ALLOWED_CONSOLE.some((r) => r.test(m)),
  );
  expect(real).toEqual([]);
});

test("the NDI segment is red while SP-program is on the Dante network or listed nowhere, and goes when it is listed", async ({
  page,
  request,
}) => {
  await page.goto("/");
  await expect(page.getByTestId("health-bar")).toBeVisible({ timeout: 10000 });
  // The program bar's poll landed (a cut button is red only from an answer).
  await expect(page.getByTestId("health-version")).toBeVisible();
  const segment = page.getByTestId("health-ndi");
  await expect(segment).toHaveCount(0);

  await request.post("/__mock/program-ndi-listing", {
    data: { state: "on_dante_network" },
  });
  await expect(segment).toHaveText("NDI: SP-program na sieti Dante", {
    timeout: 5000,
  });
  await expect(segment).toHaveClass(/health-error/);
  await expect(segment).toHaveAttribute(
    "title",
    /^SP-program je ohlásený na sieti Dante\./,
  );

  await request.post("/__mock/program-ndi-listing", {
    data: { state: "not_discoverable" },
  });
  await expect(segment).toHaveText("NDI: SP-program v sieti nevidno", {
    timeout: 5000,
  });
  await expect(segment).toHaveClass(/health-error/);

  await request.post("/__mock/program-ndi-listing", {
    data: { state: "discoverable" },
  });
  await expect(segment).toHaveCount(0, { timeout: 5000 });
});
