import { test, expect, type Page } from "@playwright/test";

// #377: the files sent to a presentation belong to the APP. The owner left
// /prezentacie while a 1.5 GB file was going up: the tiles vanished, the
// files still waiting were dropped, and he sent the file again. Now an
// upload and every waiting file go on while another page is open, the top
// bar shows the progress on every page, the tiles are back on the page, and
// closing or reloading the tab while something is being sent asks first.
// Zero console errors is each test's last assertion.

const ALLOWED_CONSOLE = [
  /WebSocket connection/,
  /favicon/,
  /wasm.*instantiate/,
  /module specifier/,
  /integrity.*attribute.*ignored/,
];

let consoleMessages: string[] = [];

function realConsoleErrors(): string[] {
  return consoleMessages.filter((m) => !ALLOWED_CONSOLE.some((r) => r.test(m)));
}

test.beforeEach(async ({ page, request }) => {
  consoleMessages = [];
  page.on("console", (msg) => {
    if (msg.type() === "error" || msg.type() === "warning") {
      consoleMessages.push(`[${msg.type()}] ${msg.text()}`);
    }
  });
  await request.post("/__mock/presentations-reset");
});

test.afterEach(async ({ request }) => {
  await request.post("/__mock/presentations-reset");
});

async function openPage(page: Page) {
  await page.goto("/");
  await page.getByTestId("nav-presentations").click();
  await expect(page.getByTestId("presentations-page")).toBeVisible();
}

async function makePresentation(page: Page, name: string) {
  await page.getByTestId("presentation-new-name").fill(name);
  await page.getByTestId("presentation-create").click();
  await expect(page.getByTestId("presentation-status")).toHaveText("Prezentácia vytvorená.");
  await expect(page.locator("label.presentation-files")).toBeVisible();
}

function titles(page: Page) {
  return page.locator('[data-testid="presentation-item"] [data-testid="presentation-item-title"]');
}

async function storedTitles(request: import("@playwright/test").APIRequestContext): Promise<string[]> {
  const mock = await (await request.get("/__mock/presentations")).json();
  const p = Object.values(mock.presentations)[0] as { items: { title: string }[] } | undefined;
  return (p?.items ?? []).map((i) => i.title);
}

test("an upload and the file waiting behind it go on while another page is open (#377)", async ({
  page,
  request,
}) => {
  await openPage(page);
  await makePresentation(page, "Na pozadí");
  // The first file's part is answered 3 s late, so both are still to land
  // when the operator leaves the page.
  await request.post("/__mock/presentations-part-delay", { data: { name: "Prvá.png", ms: 3000 } });
  await page.getByTestId("presentation-files").setInputFiles([
    { name: "Prvá.png", mimeType: "image/png", buffer: Buffer.alloc(2000, 1) },
    { name: "Druhá.mp3", mimeType: "audio/mpeg", buffer: Buffer.alloc(1000, 4) },
  ]);
  const tiles = page.getByTestId("presentation-sending");
  await expect(tiles).toHaveCount(2);
  await expect(tiles.nth(0)).toHaveAttribute("data-state", "sending");
  await expect(tiles.nth(1)).toHaveAttribute("data-state", "waiting");
  await expect(tiles.nth(1)).toContainText("čaká na odoslanie");

  // Another page: the progress is in the top bar.
  await page.getByTestId("nav-dashboard").click();
  await expect(page.getByTestId("presentations-page")).toHaveCount(0);
  const indicator = page.getByTestId("upload-indicator");
  await expect(indicator).toBeVisible();
  await expect(indicator).toContainText("Nahrávam „Prvá.png“");
  await expect(indicator).toContainText("čaká 1");

  // Back on the page: its tiles are there, as before.
  await indicator.click();
  await expect(page.getByTestId("presentations-page")).toBeVisible();
  await expect(tiles).toHaveCount(2);
  await expect(tiles.nth(0)).toContainText("Prvá.png");

  // Leave again and let them land there: both, in the order picked.
  await page.getByTestId("nav-live").click();
  await expect(indicator).toHaveCount(0, { timeout: 15000 });
  expect(await storedTitles(request), "the server got both, in order").toEqual(["Prvá", "Druhá"]);
  await page.getByTestId("nav-presentations").click();
  await expect(titles(page)).toHaveText(["Prvá", "Druhá"]);
  await expect(tiles).toHaveCount(0);
  expect(realConsoleErrors()).toEqual([]);
});

test("a failed file is told on every page and its tile is closed by hand (#377)", async ({ page, request }) => {
  await openPage(page);
  // "Zlyhanie" sorts after "Ako": a page that opened on the first
  // presentation by name would show "Ako", never the failure.
  await makePresentation(page, "Zlyhanie");
  await page.route("**/api/v1/presentations/*/uploads/*/0", (route) =>
    route.fulfill({ status: 500, contentType: "text/plain", body: "disk full" }),
  );
  await page.getByTestId("presentation-files").setInputFiles([
    { name: "Zlá.png", mimeType: "image/png", buffer: Buffer.alloc(500, 1) },
  ]);
  const tile = page.getByTestId("presentation-sending");
  await expect(tile).toHaveAttribute("data-state", "failed");
  await expect(tile).toContainText("nahrávanie zlyhalo");
  await page.unroute("**/api/v1/presentations/*/uploads/*/0");

  // Another presentation is picked: its page shows none of "Zlyhanie"'s files.
  await makePresentation(page, "Ako");
  await expect(tile).toHaveCount(0);

  await page.getByTestId("nav-dashboard").click();
  const indicator = page.getByTestId("upload-indicator");
  await expect(indicator).toHaveText("Nahrávanie zlyhalo: 1");
  await expect(indicator).toHaveClass(/failed/);

  // The indicator leads to the presentation whose file failed.
  await indicator.click();
  await expect(page.getByTestId("presentations-page")).toBeVisible();
  await expect(tile).toHaveCount(1, { timeout: 5000 });
  await expect(tile).toContainText("Zlá.png");
  await page.getByTestId("presentation-sending-dismiss").click();
  await expect(tile).toHaveCount(0);
  await expect(indicator).toHaveCount(0);
  expect(await storedTitles(request)).toEqual([]);
  // The 500 is the point of this test.
  consoleMessages = consoleMessages.filter((m) => !/Failed to load resource.*500/.test(m));
  expect(realConsoleErrors()).toEqual([]);
});

test("closing or reloading the tab asks only while something is being sent (#377)", async ({ page, request }) => {
  const dialogs: string[] = [];
  page.on("dialog", async (d) => {
    dialogs.push(d.type());
    await d.accept();
  });
  await openPage(page);
  await makePresentation(page, "Pred zavretím");

  // Idle (nothing sent yet, then one file sent whole): no question. The
  // file is sent right after one of the page's 2 s reads, so the item shows
  // within 1.5 s only because its landing reads the presentation again.
  await page.waitForResponse(
    (r) => r.request().method() === "GET" && /\/api\/v1\/presentations\/\d+$/.test(new URL(r.url()).pathname),
  );
  await page.getByTestId("presentation-files").setInputFiles([
    { name: "Hotová.png", mimeType: "image/png", buffer: Buffer.alloc(300, 2) },
  ]);
  await expect(titles(page)).toHaveText(["Hotová"], { timeout: 1500 });
  await page.reload();
  await expect(page.getByTestId("presentations-page")).toBeVisible();
  expect(dialogs, "no question when nothing is being sent").toEqual([]);

  // Sending: the browser asks before the reload.
  await page.getByTestId("nav-presentations").click();
  await expect(page.locator("label.presentation-files")).toBeVisible();
  await request.post("/__mock/presentations-part-delay", { data: { name: "Veľká.mp4", ms: 5000 } });
  await page.getByTestId("presentation-files").setInputFiles([
    { name: "Veľká.mp4", mimeType: "video/mp4", buffer: Buffer.alloc(4000, 3) },
  ]);
  await expect(page.getByTestId("presentation-sending")).toHaveAttribute("data-state", "sending");
  await page.reload();
  await expect(page.getByTestId("presentations-page")).toBeVisible();
  expect(dialogs, "asked once, before the reload").toEqual(["beforeunload"]);
  expect(realConsoleErrors()).toEqual([]);
});

test("a deleted presentation takes its files still to be sent with it (#377)", async ({ page, request }) => {
  await openPage(page);
  await makePresentation(page, "Zmazať počas");
  await request.post("/__mock/presentations-part-delay", { data: { name: "Prvá.png", ms: 3000 } });
  await page.getByTestId("presentation-files").setInputFiles([
    { name: "Prvá.png", mimeType: "image/png", buffer: Buffer.alloc(2000, 1) },
    { name: "Druhá.png", mimeType: "image/png", buffer: Buffer.alloc(800, 2) },
  ]);
  await expect(page.getByTestId("presentation-sending")).toHaveCount(2);
  const indicator = page.getByTestId("upload-indicator");
  await expect(indicator).toBeVisible();
  const started: string[] = [];
  page.on("request", (r) => {
    if (r.method() === "POST" && /\/uploads$/.test(r.url())) started.push(JSON.parse(r.postData() ?? "{}").name);
  });
  await page.getByTestId("presentation-menu").click();
  await page.getByTestId("presentation-delete").click();
  await page.getByTestId("presentation-delete").click();
  await expect(page.getByTestId("presentation-status")).toHaveText("Prezentácia zmazaná.", { timeout: 10000 });
  await expect(indicator).toHaveCount(0);
  // The file that was being sent ends unseen, and the waiting one is never
  // started: nothing comes back on any page.
  await page.getByTestId("nav-dashboard").click();
  await page.waitForTimeout(4000);
  await expect(indicator).toHaveCount(0);
  expect(started, "the waiting file was never started").toEqual([]);
  expect((await (await request.get("/__mock/presentations")).json()).presentations).toEqual({});
  // The in-flight file's next request answers 404 (its presentation is
  // gone), as on the server: that one line is expected.
  const notFound = consoleMessages.filter((m) => /Failed to load resource.*404/.test(m));
  expect(notFound.length, "one 404, the in-flight file's").toBeLessThanOrEqual(1);
  consoleMessages = consoleMessages.filter((m) => !notFound.includes(m));
  expect(realConsoleErrors()).toEqual([]);
});

test("a presentation deleted elsewhere takes its failed files off every page (#377)", async ({ page, request }) => {
  await openPage(page);
  await makePresentation(page, "Inde zmazaná");
  await page.route("**/api/v1/presentations/*/uploads/*/0", (route) =>
    route.fulfill({ status: 500, contentType: "text/plain", body: "disk full" }),
  );
  await page.getByTestId("presentation-files").setInputFiles([
    { name: "Zlá.png", mimeType: "image/png", buffer: Buffer.alloc(500, 1) },
  ]);
  await expect(page.getByTestId("presentation-sending")).toHaveAttribute("data-state", "failed");
  await page.unroute("**/api/v1/presentations/*/uploads/*/0");
  const indicator = page.getByTestId("upload-indicator");
  await expect(indicator).toHaveText("Nahrávanie zlyhalo: 1");
  // Another browser deletes it; this one reads the playlists at the next
  // page it opens.
  const mock = await (await request.get("/__mock/presentations")).json();
  const id = Object.keys(mock.presentations)[0];
  expect((await request.delete(`/api/v1/playlists/${id}`)).status()).toBeLessThan(300);
  await page.getByTestId("nav-dashboard").click();
  await expect(indicator).toHaveCount(0);
  consoleMessages = consoleMessages.filter((m) => !/Failed to load resource.*500/.test(m));
  expect(realConsoleErrors()).toEqual([]);
});
