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
  await expect(page.locator("label.presentation-files")).toBeVisible();
}

function titles(page: Page) {
  return page.locator('[data-testid="presentation-item"] [data-testid="presentation-item-title"]');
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
  await expect(image.locator(".pres-kind")).toHaveText("OBRÁZOK");
  await expect(image.locator(".pres-len"), "a still has no length").toHaveCount(0);
  const clip = page.locator('[data-testid="presentation-item"][data-kind="video"]');
  await expect(clip.locator(".pres-kind")).toHaveText("VIDEO");
  await expect(clip.locator(".pres-len")).toHaveText("1:05");

  // Move the first item down one place.
  const first = names[0];
  await page.getByTestId("presentation-item-menu").first().click();
  await page.getByTestId("presentation-item-down").first().click();
  await expect(titles(page).nth(1)).toHaveText(first);

  // A click plays the item through the existing play-video route.
  await clip.getByTestId("presentation-item-play").click();
  await expect
    .poll(async () => (await (await request.get("/__mock/play-video-calls")).json()).calls.length)
    .toBe(1);
  const mock = await (await request.get("/__mock/presentations")).json();
  const [id, pres] = Object.entries(mock.presentations)[0] as [
    string,
    { items: { id: number; kind: string; video_id: number }[] },
  ];
  const call = (await (await request.get("/__mock/play-video-calls")).json()).calls[0];
  const tapped = pres.items.find((i) => i.kind === "video")!;
  expect(call).toEqual({ playlist_id: Number(id), video_id: tapped.video_id, item_id: tapped.id });

  // Remove the picture.
  await image.getByTestId("presentation-item-menu").click();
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

  // Deleting (in the page's ⋯) asks once more, then the presentation is gone.
  await page.getByTestId("presentation-menu").click();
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
  await expect(item.locator(".pres-kind")).toHaveText("YOUTUBE");
  await expect(item.locator(".pres-len")).toHaveText("pripravuje sa");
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
  await expect(item.getByTestId("presentation-item-title")).toHaveText("IMG_0042");
  for (const id of ["presentation-item-play", "presentation-to-program"]) {
    await expect(page.getByTestId(id)).toBeInViewport({ ratio: 0.5 });
  }
  await expect(page.locator("label.presentation-files")).toBeInViewport({ ratio: 0.5 });
  const box = await item.getByTestId("presentation-item-play").boundingBox();
  expect(box!.height, "a finger-sized tap target").toBeGreaterThanOrEqual(44);
  const overflow = await page.evaluate(
    () => document.documentElement.scrollWidth - document.documentElement.clientWidth,
  );
  expect(overflow, "no sideways scroll on a phone").toBeLessThanOrEqual(0);
  expect(realConsoleErrors()).toEqual([]);
});

test("the page redesign: tiles show a thumbnail, rename in place, drag to reorder, the Player fits a presentation (#362)", async ({
  page,
  request,
}) => {
  await page.setViewportSize({ width: 1600, height: 1000 });
  await openPage(page);
  await makePresentation(page, "Oznamy");
  await page.getByTestId("presentation-files").setInputFiles([
    { name: "Úvod.png", mimeType: "image/png", buffer: Buffer.alloc(2000, 1) },
    { name: "Klip.mp4", mimeType: "video/mp4", buffer: Buffer.alloc(3000, 2) },
    { name: "Pieseň.mp3", mimeType: "audio/mpeg", buffer: Buffer.alloc(1000, 4) },
  ]);
  await expect(page.getByTestId("presentation-item")).toHaveCount(3, { timeout: 15000 });

  // A picture and a video show their thumbnail; a sound shows its sign.
  const image = page.locator('[data-testid="presentation-item"][data-kind="image"]');
  const clip = page.locator('[data-testid="presentation-item"][data-kind="video"]');
  const sound = page.locator('[data-testid="presentation-item"][data-kind="audio"]');
  for (const tile of [image, clip]) {
    await expect
      .poll(() => tile.locator("img.pres-thumb-img").evaluate((i: HTMLImageElement) => i.complete && i.naturalWidth))
      .toBeGreaterThan(0);
  }
  await expect(sound.locator("img")).toHaveCount(0);
  // The URL carries the video id: a reused item id never shows a removed
  // item's cached picture (deep review).
  expect(await image.locator("img.pres-thumb-img").getAttribute("src")).toMatch(/\/thumb\?v=\d+$/);
  await expect(sound.locator(".pres-sign")).toHaveText("♪");
  const mock = await (await request.get("/__mock/presentations")).json();
  const items = (Object.values(mock.presentations)[0] as { items: { id: number; kind: string }[] }).items;
  const asked = new Set(mock.thumbAsks as number[]);
  expect(asked.has(items.find((i) => i.kind === "audio")!.id), "no thumbnail asked of a sound").toBe(false);
  expect(asked.has(items.find((i) => i.kind === "image")!.id)).toBe(true);

  // The title is renamed in place: tap, type, Enter.
  await clip.getByTestId("presentation-item-title").click();
  await clip.getByTestId("presentation-item-rename").fill("Misijná cesta");
  await clip.getByTestId("presentation-item-rename").press("Enter");
  await expect(clip.getByTestId("presentation-item-title")).toHaveText("Misijná cesta");
  // Another one by leaving the field: a click elsewhere saves it, once.
  await sound.getByTestId("presentation-item-title").click();
  await sound.getByTestId("presentation-item-rename").fill("Záverečná");
  await page.getByTestId("presentation-status").click();
  await expect(sound.getByTestId("presentation-item-title")).toHaveText("Záverečná");
  const renames = (await (await request.get("/__mock/presentations")).json()).renames;
  expect(renames).toEqual([
    { item: items.find((i) => i.kind === "video")!.id, title: "Misijná cesta" },
    { item: items.find((i) => i.kind === "audio")!.id, title: "Záverečná" },
  ]);

  // A tile dragged onto the first takes its place.
  const before = await titles(page).allTextContents();
  await page.getByTestId("presentation-item").nth(2).dragTo(page.getByTestId("presentation-item").nth(0));
  await expect(titles(page).nth(0)).toHaveText(before[2]);
  await expect(titles(page).nth(1)).toHaveText(before[0]);

  // The Player of a presentation: no play mode, no mixer, no lyrics; the
  // page's own ⏮ / ⏭ play the tile before / after.
  await expect(page.getByTestId("player")).toBeVisible();
  await expect(page.getByTestId("player-mode")).toBeHidden();
  await expect(page.getByTestId("player-skip")).toBeHidden();
  // A tap plays the tile; ⏭ plays the one after IT, ⏮ the one before.
  const order = (Object.values((await (await request.get("/__mock/presentations")).json()).presentations)[0] as {
    items: { video_id: number }[];
  }).items.map((i) => i.video_id);
  const calls = async () =>
    ((await (await request.get("/__mock/play-video-calls")).json()).calls as { video_id: number }[]).map(
      (c) => c.video_id,
    );
  await page.getByTestId("presentation-item").nth(1).getByTestId("presentation-item-play").click();
  await expect(page.getByTestId("presentation-item").nth(1).locator(".pres-now")).toHaveText("HRÁ");
  await page.getByTestId("presentation-next").click();
  await expect.poll(calls).toEqual([order[1], order[2]]);
  await expect(page.getByTestId("presentation-item").nth(2).locator(".pres-now")).toHaveText("HRÁ");
  await page.getByTestId("presentation-prev").click();
  await expect.poll(calls).toEqual([order[1], order[2], order[1]]);
  expect(realConsoleErrors()).toEqual([]);
});

test("a presentation being deleted is not read again before the list knows it is gone", async ({ page, request }) => {
  await openPage(page);
  await makePresentation(page, "Na zmazanie");
  // The playlists answer after the delete comes 2.5 s late: the page's 2 s
  // read of the presentation falls inside, and must not ask for it.
  let held = false;
  await page.route("**/api/v1/playlists", async (route) => {
    if (held) await new Promise((go) => setTimeout(go, 2500));
    await route.continue();
  });
  const missing: string[] = [];
  page.on("response", (r) => {
    if (r.status() === 404 && /\/api\/v1\/presentations\/\d+/.test(r.url())) missing.push(r.url());
  });
  await page.getByTestId("presentation-menu").click();
  await page.getByTestId("presentation-delete").click();
  held = true;
  await page.getByTestId("presentation-delete").click();
  await expect(page.getByTestId("presentation-status")).toHaveText("Prezentácia zmazaná.", { timeout: 10000 });
  await expect(page.getByTestId("presentation-none")).toBeVisible();
  expect(missing, "no read of the deleted presentation").toEqual([]);
  await page.unroute("**/api/v1/playlists");
  expect((await (await request.get("/__mock/presentations")).json()).presentations).toEqual({});
  expect(realConsoleErrors()).toEqual([]);
});

test("files land in the order they were shared, even when the first one uploads slower (#372)", async ({
  page,
  request,
}) => {
  await openPage(page);
  await makePresentation(page, "Poradie");
  // The first file's parts are answered 1.5 s late: sent at the same time,
  // the second file would finish first and land first.
  await request.post("/__mock/presentations-part-delay", { data: { name: "Prvá.png", ms: 1500 } });
  await page.getByTestId("presentation-files").setInputFiles([
    { name: "Prvá.png", mimeType: "image/png", buffer: Buffer.alloc(2000, 1) },
    { name: "Druhá.mp3", mimeType: "audio/mpeg", buffer: Buffer.alloc(1000, 4) },
    { name: "Tretia.png", mimeType: "image/png", buffer: Buffer.alloc(500, 2) },
  ]);
  // A second pick while the first is still sending goes after it.
  await expect(page.getByTestId("presentation-sending")).toHaveCount(3);
  await page.getByTestId("presentation-files").setInputFiles([
    { name: "Štvrtá.png", mimeType: "image/png", buffer: Buffer.alloc(300, 3) },
  ]);
  await expect(page.getByTestId("presentation-item")).toHaveCount(4, { timeout: 15000 });
  await expect(titles(page)).toHaveText(["Prvá", "Druhá", "Tretia", "Štvrtá"]);
  const mock = await (await request.get("/__mock/presentations")).json();
  const stored = (Object.values(mock.presentations)[0] as { items: { title: string }[] }).items.map((i) => i.title);
  expect(stored, "the server got them in the shared order").toEqual(["Prvá", "Druhá", "Tretia", "Štvrtá"]);
  await expect(page.getByTestId("presentation-sending")).toHaveCount(0);
  expect(realConsoleErrors()).toEqual([]);
});

test("a share from a phone (Android Web Share Target) becomes items of the picked presentation (#362)", async ({
  page,
  request,
}) => {
  // The installable app declares the share target; its icons are served.
  const manifest = await (await request.get("/manifest.webmanifest")).json();
  expect(manifest.share_target).toMatchObject({
    action: "/share-target",
    method: "POST",
    enctype: "multipart/form-data",
  });
  expect(manifest.share_target.params.files[0]).toEqual({
    name: "files",
    accept: ["image/*", "video/*", "audio/*"],
  });
  for (const icon of manifest.icons as { src: string }[]) {
    expect((await request.get(icon.src)).status(), icon.src).toBe(200);
  }

  await openPage(page);
  await makePresentation(page, "Zdieľané");
  // The service worker takes the page over (it claims its clients).
  await page.evaluate(() => navigator.serviceWorker.ready);
  await expect.poll(() => page.evaluate(() => !!navigator.serviceWorker.controller)).toBe(true);

  // Android POSTs the shared files to the target: the worker keeps them and
  // redirects to the page — nothing reaches the server whole.
  const answer = await page.evaluate(async () => {
    const fd = new FormData();
    fd.append("files", new File([new Uint8Array(2000).fill(1)], "Fotka.png", { type: "image/png" }));
    fd.append("files", new File([new Uint8Array(1000).fill(4)], "Hlas.mp3", { type: "audio/mpeg" }));
    const r = await fetch("/share-target", { method: "POST", body: fd, redirect: "manual" });
    return r.type;
  });
  expect(answer).toBe("opaqueredirect");

  await page.goto("/prezentacie?share=1");
  await expect(page.getByTestId("share-inbox-text")).toHaveText("Zdieľané súbory (2) — pridať do „Zdieľané“?");
  await page.getByTestId("share-inbox-add").click();
  await expect(page.getByTestId("presentation-item")).toHaveCount(2, { timeout: 15000 });
  await expect(titles(page)).toHaveText(["Fotka", "Hlas"]);
  await expect(page.getByTestId("share-inbox")).toHaveCount(0);
  expect(new URL(page.url()).search, "the share is forgotten in the address").toBe("");
  const mock = await (await request.get("/__mock/presentations")).json();
  const uploads = (Object.values(mock.presentations)[0] as { items: unknown[] }).items;
  expect(uploads).toHaveLength(2);

  // Opened again with ?share=1, the emptied inbox offers nothing.
  await page.goto("/prezentacie?share=1");
  await expect(page.getByTestId("presentations-page")).toBeVisible();
  await expect(page.getByTestId("share-inbox")).toHaveCount(0);
  expect(realConsoleErrors()).toEqual([]);
});
