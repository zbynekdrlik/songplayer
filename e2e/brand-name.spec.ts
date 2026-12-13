import { test, expect } from "@playwright/test";

// #361: the product the operator sees is called MediaPlayer (owner 9.12.2026)
// — the browser tab, the top bar's name and the installable app's name. The
// machine names consumers subscribe to (SP-program, the Dante device, sp.local)
// stay as they are. Runs against the mock.

const ALLOWED_CONSOLE = [
  /WebSocket connection/, // WS reconnect messages are expected
  /favicon/, // favicon not served by mock
  /wasm.*instantiate/, // WASM instantiation warnings in test env
  /module specifier/, // module resolution in test env
  /integrity.*attribute.*ignored/, // Chrome SRI preload warning (crbug.com/981419)
];

test("the tab, the top bar and the installable app say MediaPlayer", async ({ page, request }) => {
  const consoleMessages: string[] = [];
  page.on("console", (msg) => {
    if (msg.type() === "error" || msg.type() === "warning") {
      consoleMessages.push(`[${msg.type()}] ${msg.text()}`);
    }
  });
  await page.goto("/");
  await expect(page).toHaveTitle("MediaPlayer");
  await expect(page.locator(".brand")).toHaveText("MediaPlayer", { timeout: 15_000 });
  const manifest = await (await request.get("/manifest.webmanifest")).json();
  expect([manifest.name, manifest.short_name]).toEqual(["MediaPlayer", "MediaPlayer"]);
  expect(await page.content()).not.toContain("SongPlayer Dashboard");
  const real = consoleMessages.filter((m) => !ALLOWED_CONSOLE.some((r) => r.test(m)));
  expect(real).toEqual([]);
});
