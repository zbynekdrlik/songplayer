import { test, expect } from "@playwright/test";

// #414 — sp-keeper.exe starts MediaPlayer again after a crash. The shared
// HealthBar says so for a day (amber), in red once the app crashed again and
// again, and warns when nothing would start it again. The bar polls
// `GET /api/v1/crash-restarts` every 10 s. Runs against the mock.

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
  await request.post("/__mock/crash-restarts", { data: {} });
});

test.afterEach(async ({ request }) => {
  await request.post("/__mock/crash-restarts", { data: {} });
  const real = consoleMessages.filter(
    (m) => !ALLOWED_CONSOLE.some((r) => r.test(m)),
  );
  expect(real).toEqual([]);
});

const crash = (streak: number, ago_ms: number) => ({
  ago_ms,
  exit_code: 0xc0000005,
  ran_s: 40,
  streak,
  restart_in_s: [2, 5, 15, 60, 300][streak - 1] ?? null,
});

test("a crash is told with its code, a row of crashes in red, and nothing before", async ({
  page,
  request,
}) => {
  await page.goto("/");
  await expect(page.getByTestId("health-version")).toBeVisible({
    timeout: 10000,
  });
  const segment = page.getByTestId("health-crash");
  await expect(segment).toHaveCount(0);

  await request.post("/__mock/crash-restarts", {
    data: { ends: [crash(1, 5 * 60_000 + 1000)] },
  });
  await expect(segment).toHaveText("Aplikácia spadla pred 5 min", {
    timeout: 15000,
  });
  await expect(segment).toHaveClass(/health-warn/);
  await expect(segment).toHaveAttribute("title", /kód 0xC0000005/);
  await expect(segment).toHaveAttribute("title", /Spustila sa znova sama\./);

  await request.post("/__mock/crash-restarts", {
    data: { ends: [1, 2, 3, 4, 5].map((n) => crash(n, 60_000)) },
  });
  await page.reload(); // no wait for the next poll
  await expect(segment).toHaveText("Aplikácia spadla 5× za 24 h", {
    timeout: 10000,
  });
  await expect(segment).toHaveClass(/health-error/);
  await expect(segment).toHaveAttribute("title", /už sa nespustí/);

  // The keeper gave up after the sixth: the app that tells it was started by
  // a person.
  await request.post("/__mock/crash-restarts", {
    data: { ends: [1, 2, 3, 4, 5, 6].map((n) => crash(n, 3_600_000)) },
  });
  await page.reload();
  await expect(segment).toHaveText("Aplikácia spadla 6× za 24 h", {
    timeout: 10000,
  });
  await expect(segment).toHaveClass(/health-error/);
  await expect(segment).toHaveAttribute("title", /preto sa už sama nespustila/);
});

test("an app nothing would start again says so on every page", async ({
  page,
  request,
}) => {
  await request.post("/__mock/crash-restarts", { data: { kept: false } });
  for (const path of ["/", "/settings"]) {
    await page.goto(path);
    await expect(page.getByTestId("health-crash")).toHaveText(
      "Po páde sa nespustí",
      { timeout: 10000 },
    );
  }
});

test("a record of crashes that is not complete is told", async ({
  page,
  request,
}) => {
  await request.post("/__mock/crash-restarts", {
    data: { error: "crash-restarts.json: refused" },
  });
  await page.goto("/");
  const segment = page.getByTestId("health-crash");
  await expect(segment).toHaveText("Záznam o pádoch nie je úplný", {
    timeout: 10000,
  });
  await expect(segment).toHaveClass(/health-warn/);
  await expect(segment).toHaveAttribute("title", /json: refused/);
});
