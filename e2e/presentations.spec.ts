import { test, expect, type Page } from "@playwright/test";

// #362: the "Prezentácie" tab — an operator makes a presentation, adds
// files (a picture, a video bigger than one 8 MiB part, an MP3) and a
// YouTube link, moves an item, plays one by a click and removes one. The
// mock takes the parts like the server and makes the item at `done`.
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
  await expect(page.getByTestId("presentation-files")).toBeVisible();
}

function titles(page: Page) {
  return page.locator('[data-testid="presentation-item"] .presentation-item-title');
}

test("a presentation is made, filled with files in parts, reordered, played and trimmed (#362)", async ({
  page,
  request,
}) => {
  await openPage(page);
  await expect(page.getByTestId("presentation-none")).toBeVisible();
  await makePresentation(page, "Kázeň 14.12.");
  await expect(page).toHaveURL(/\/prezentacie/);

  const puts: string[] = [];
  page.on("request", (r) => {
    if (r.method() === "PUT" && /\/uploads\/[^/]+\/\d+$/.test(r.url())) puts.push(r.url());
  });
  const video = Buffer.alloc(8 * 1024 * 1024 + 1000, 7);
  await page.getByTestId("presentation-files").setInputFiles([
    { name: "Úvod.png", mimeType: "image/png", buffer: Buffer.from([0x89, 0x50, 0x4e, 0x47]) },
    { name: "Klip.mp4", mimeType: "video/mp4", buffer: video },
    { name: "Pieseň.mp3", mimeType: "audio/mpeg", buffer: Buffer.alloc(3000, 1) },
  ]);
  await expect(page.getByTestId("presentation-item")).toHaveCount(3, { timeout: 15000 });
  expect(puts.filter((u) => /\/1$/.test(u)).length, "the video went in two parts").toBe(1);
  await expect(page.getByTestId("presentation-sending")).toHaveCount(0);
  const names = await titles(page).allTextContents();
  expect([...names].sort()).toEqual(["Klip", "Pieseň", "Úvod"].sort());
  const image = page.locator('[data-testid="presentation-item"][data-kind="image"]');
  await expect(image.locator(".presentation-item-meta")).toHaveText("obrázok · drží do ďalšieho kliku");
  const clip = page.locator('[data-testid="presentation-item"][data-kind="video"]');
  await expect(clip.locator(".presentation-item-meta")).toHaveText("video · 1:05");

  // Move the first item down one place.
  const first = names[0];
  await page.getByTestId("presentation-item-down").first().click();
  await expect(titles(page).nth(1)).toHaveText(first);

  // A click plays the item through the existing play-video route.
  await clip.getByTestId("presentation-item-play").click();
  await expect
    .poll(async () => (await (await request.get("/__mock/play-video-calls")).json()).calls.length)
    .toBe(1);
  const mock = await (await request.get("/__mock/presentations")).json();
  const [id, pres] = Object.entries(mock.presentations)[0] as [string, { items: { kind: string; video_id: number }[] }];
  const call = (await (await request.get("/__mock/play-video-calls")).json()).calls[0];
  expect(call).toEqual({
    playlist_id: Number(id),
    video_id: pres.items.find((i) => i.kind === "video")!.video_id,
  });

  // Remove the picture.
  await image.getByTestId("presentation-item-remove").click();
  await expect(page.getByTestId("presentation-item")).toHaveCount(2);
  await expect(page.locator('[data-testid="presentation-item"][data-kind="image"]')).toHaveCount(0);

  // The shared Player is under the list.
  await expect(page.getByTestId("player")).toBeVisible();

  // ROZHODNUTÉ: the tap played OFF program; "Na program" cuts the program
  // to the presentation through the program control's own route.
  const cut = page.waitForRequest((r) => r.method() === "POST" && r.url().endsWith("/api/v1/program/cut"));
  await page.getByTestId("presentation-to-program").click();
  expect((await cut).postDataJSON()).toEqual({ source: Number(id) });
  await expect(page.getByTestId("presentation-status")).toHaveText("Prezentácia je na programe.");

  // Deleting asks once more, then the presentation is gone.
  await page.getByTestId("presentation-delete").click();
  await expect(page.getByTestId("presentation-delete")).toHaveText("Naozaj zmazať?");
  await page.getByTestId("presentation-delete").click();
  await expect(page.getByTestId("presentation-status")).toHaveText("Prezentácia zmazaná.");
  await expect(page.getByTestId("presentation-none")).toBeVisible();
  expect((await (await request.get("/__mock/presentations")).json()).presentations).toEqual({});
  expect(realConsoleErrors()).toEqual([]);
});

test("a YouTube link is added and waits for its download before it plays (#362)", async ({ page }) => {
  await openPage(page);
  await makePresentation(page, "Video večer");
  await page.getByTestId("presentation-youtube-url").fill("https://www.youtube.com/watch?v=dQw4w9WgXcQ");
  await page.getByTestId("presentation-youtube-add").click();
  await expect(page.getByTestId("presentation-status")).toHaveText("YouTube video pridané, sťahuje sa.");
  const item = page.locator('[data-testid="presentation-item"][data-kind="youtube"]');
  await expect(item.locator(".presentation-item-meta")).toHaveText("YouTube · pripravuje sa");
  await expect(item.getByTestId("presentation-item-play")).toBeDisabled();
  await page.getByTestId("presentation-youtube-url").fill("https://example.com/x");
  await page.getByTestId("presentation-youtube-add").click();
  await expect(page.getByTestId("presentation-status")).toContainText("Pridanie zlyhalo");
  // The refusal is the point of the step, not a bug (sp-ui-frontend.md).
  consoleMessages = consoleMessages.filter((m) => !/Failed to load resource.*400/.test(m));
  expect(realConsoleErrors()).toEqual([]);
});

test("a presentation name that is taken is refused in Slovak (#362)", async ({ page }) => {
  await openPage(page);
  await page.getByTestId("presentation-new-name").fill("Worship");
  await page.getByTestId("presentation-create").click();
  await expect(page.getByTestId("presentation-status")).toContainText("Vytvorenie zlyhalo");
  consoleMessages = consoleMessages.filter((m) => !/Failed to load resource.*409/.test(m));
  expect(realConsoleErrors()).toEqual([]);
});

test("on a phone the page fits the screen and a camera-roll file becomes an item (#362)", async ({
  page,
}) => {
  await page.setViewportSize({ width: 390, height: 844 });
  await openPage(page);
  await makePresentation(page, "Z telefónu");
  await page.getByTestId("presentation-files").setInputFiles([
    { name: "IMG_0042.MOV", mimeType: "video/quicktime", buffer: Buffer.alloc(5000, 3) },
  ]);
  const item = page.getByTestId("presentation-item");
  await expect(item).toHaveCount(1, { timeout: 15000 });
  await expect(item.locator(".presentation-item-title")).toHaveText("IMG_0042");
  for (const id of ["presentation-item-play", "presentation-to-program", "presentation-files"]) {
    await expect(page.getByTestId(id)).toBeInViewport({ ratio: 0.5 });
  }
  const box = await item.getByTestId("presentation-item-play").boundingBox();
  expect(box!.height, "a finger-sized tap target").toBeGreaterThanOrEqual(44);
  const overflow = await page.evaluate(
    () => document.documentElement.scrollWidth - document.documentElement.clientWidth,
  );
  expect(overflow, "no sideways scroll on a phone").toBeLessThanOrEqual(0);
  expect(realConsoleErrors()).toEqual([]);
});
