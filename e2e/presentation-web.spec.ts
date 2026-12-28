import { test, expect, type APIRequestContext, type Page } from "@playwright/test";

// #415: a web page as an item of a presentation: offered only when the
// server says it can show one (`web_host`), added and changed in the editor
// under the tiles, refused on the page with the reason. Without a page host
// the operator sees no way to add one, and a page prepared through
// the API reads that it cannot be played yet. A page played or opened is
// worked with in the Player: `presentation-web-live.spec.ts`. Zero console errors is each
// test's last assertion.

const ALLOWED_CONSOLE = [
  /WebSocket connection/,
  /favicon/,
  /wasm.*instantiate/,
  /module specifier/,
  /integrity.*attribute.*ignored/,
];

let consoleMessages: string[] = [];

const realConsoleErrors = () => consoleMessages.filter((m) => !ALLOWED_CONSOLE.some((r) => r.test(m)));

test.beforeEach(async ({ page, request }) => {
  consoleMessages = [];
  page.on("console", (msg) => {
    if (msg.type() === "error" || msg.type() === "warning") consoleMessages.push(`[${msg.type()}] ${msg.text()}`);
  });
  await request.post("/__mock/presentations-reset");
});

test.afterEach(async ({ request }) => {
  await request.post("/__mock/presentations-reset");
  expect(realConsoleErrors()).toEqual([]);
});

type WebPage = {
  url: string;
  width: number;
  height: number;
  zoom_percent: number;
  gain_db: number;
  keep_loaded: boolean;
  css: string;
};
type Item = { id: number; video_id: number; kind: string; title: string; web_page?: WebPage };

const SLIDO: WebPage = {
  url: "https://app.sli.do/event/x",
  width: 1920,
  height: 1080,
  zoom_percent: 100,
  gain_db: 0,
  keep_loaded: false,
  css: "",
};

async function stored(request: APIRequestContext): Promise<Item[]> {
  const m = await (await request.get("/__mock/presentations")).json();
  return (Object.values(m.presentations)[0] as { items: Item[] }).items;
}

async function calls(request: APIRequestContext) {
  return (await (await request.get("/__mock/play-video-calls")).json()).calls;
}

/** A presentation made on its page; its id. */
async function presentation(page: Page, request: APIRequestContext): Promise<number> {
  await page.goto("/prezentacie");
  await page.getByTestId("presentation-new-name").fill("Konferencia");
  await page.getByTestId("presentation-create").click();
  await expect(page.getByTestId("presentation-status")).toHaveText("Prezentácia vytvorená.");
  await expect(page.getByTestId("presentation-youtube-add")).toBeVisible();
  return (await (await request.get("/api/v1/presentations")).json())[0].id;
}

test("with no page host nothing is offered, and a prepared page says it cannot be played (#415)", async ({
  page,
  request,
}) => {
  const id = await presentation(page, request);
  const added = await request.post(`/api/v1/presentations/${id}/web-pages`, {
    data: { title: "Slido", page: { url: SLIDO.url } },
  });
  expect(added.status()).toBe(201);
  await page.getByTestId("presentation-files").setInputFiles({
    name: "Úvod.png",
    mimeType: "image/png",
    buffer: Buffer.from([0x89, 0x50, 0x4e, 0x47]),
  });
  await expect(page.getByTestId("presentation-item")).toHaveCount(2);
  await expect(page.getByTestId("presentation-web-add")).toHaveCount(0);
  await expect(page.getByTestId("presentation-web")).toHaveCount(0);

  const web = page.locator('[data-testid="presentation-item"][data-kind="web"]');
  await expect(web.locator(".pres-kind")).toHaveText("WEB");
  await expect(web.locator(".pres-sign")).toHaveText("www");
  await expect(web.locator(".pres-len")).toHaveText("zatiaľ sa nedá prehrať");
  await expect(web.getByTestId("presentation-item-play")).toBeDisabled();

  // ⏭ passes over it to the photo; the page itself is never sent.
  await page.getByTestId("presentation-next").click();
  const photo = (await stored(request)).find((i) => i.kind === "image")!;
  await expect
    .poll(() => calls(request))
    .toEqual([{ playlist_id: id, video_id: photo.video_id, item_id: photo.id }]);
  await expect(page.locator('[data-kind="image"] .pres-now')).toHaveText("HRÁ");

  // Asked past the page, the server refuses and the photo plays on.
  const item = (await stored(request)).find((i) => i.kind === "web")!;
  const refused = await request.post(`/api/v1/playlists/${id}/play-video`, {
    data: { video_id: item.video_id, item_id: item.id },
  });
  expect(refused.status()).toBe(409);
  expect(await refused.text()).toBe("Webové stránky sa zatiaľ nedajú prehrať.");
  await expect(page.locator('[data-kind="image"] .pres-now')).toHaveText("HRÁ");
});

for (const [label, size] of [
  ["a desktop", { width: 1600, height: 1000 }],
  ["a phone", { width: 390, height: 844 }],
] as const) {
  test(`with a page host a page is added, changed, renamed and removed on ${label} (#415)`, async ({ page, request }) => {
    await page.setViewportSize(size);
    await request.post("/__mock/web-host", { data: { on: true } });
    await presentation(page, request);
    const note = page.getByTestId("presentation-web-note");
    await page.getByTestId("presentation-web-add").click();
    const editor = page.getByTestId("presentation-web");
    await expect(editor).toContainText("Nová webová stránka");
    await expect(page.getByTestId("presentation-web-width")).toHaveValue("1920");
    await expect(page.getByTestId("presentation-web-height")).toHaveValue("1080");
    await expect(page.getByTestId("presentation-web-zoom")).toHaveValue("100");
    await expect(page.getByTestId("presentation-web-gain")).toHaveValue("0");
    const box = (await editor.boundingBox())!;
    expect(box.x + box.width, "the editor fits the screen").toBeLessThanOrEqual(size.width);

    // Refused on the page: nothing is sent, what was typed stays.
    await page.getByTestId("presentation-web-url").fill("app.sli.do/event/x");
    await page.getByTestId("presentation-web-save").click();
    await expect(note).toHaveText("Adresa musí začínať http:// alebo https://.");
    await page.getByTestId("presentation-web-url").fill(SLIDO.url);
    await page.getByTestId("presentation-web-height").fill("701");
    await page.getByTestId("presentation-web-save").click();
    await expect(note).toHaveText("Šírka je 320 až 2560 a výška 180 až 1440 bodov, obe párne.");
    await expect(page.getByTestId("presentation-web-url")).toHaveValue(SLIDO.url);
    expect(await stored(request)).toEqual([]);

    // Enter saves; without a title the page is called by its address.
    await page.getByTestId("presentation-web-height").fill("1080");
    await page.getByTestId("presentation-web-height").press("Enter");
    const tile = page.locator('[data-testid="presentation-item"][data-kind="web"]');
    await expect(tile).toHaveCount(1);
    await expect(editor).toHaveCount(0);
    await expect(tile.getByTestId("presentation-item-title")).toHaveText("app.sli.do");
    await expect(tile.locator(".pres-len")).toHaveCount(0);
    expect((await stored(request))[0].web_page).toEqual(SLIDO);

    // Its settings, from the tile's ⋯.
    await tile.getByTestId("presentation-item-menu").click();
    await tile.getByTestId("presentation-item-web").click();
    await expect(editor).toContainText("Upraviť webovú stránku");
    await expect(page.getByTestId("presentation-web-title")).toHaveCount(0);
    await expect(page.getByTestId("presentation-web-url")).toHaveValue(SLIDO.url);
    await page.getByTestId("presentation-web-height").fill("700");
    await page.getByTestId("presentation-web-zoom").fill("150");
    await page.getByTestId("presentation-web-gain").fill("-4,5");
    await page.getByTestId("presentation-web-keep").check();
    await page.getByTestId("presentation-web-css").fill("body {\n  zoom: 115%;\n}\n");
    await page.getByTestId("presentation-web-save").click();
    await expect(editor).toHaveCount(0);
    const changed = { ...SLIDO, height: 700, zoom_percent: 150, gain_db: -4.5, keep_loaded: true, css: "body {\n  zoom: 115%;\n}" };
    expect((await stored(request))[0].web_page).toEqual(changed);

    // Opened again it shows what is stored; "Zrušiť" changes nothing.
    await tile.getByTestId("presentation-item-menu").click();
    await tile.getByTestId("presentation-item-web").click();
    await expect(page.getByTestId("presentation-web-gain")).toHaveValue("-4.5");
    await expect(page.getByTestId("presentation-web-keep")).toBeChecked();
    await page.getByTestId("presentation-web-gain").fill("3");
    await page.getByTestId("presentation-web-cancel").click();
    await expect(editor).toHaveCount(0);
    expect((await stored(request))[0].web_page).toEqual(changed);

    // Renamed in place and removed like every item.
    await tile.getByTestId("presentation-item-title").click();
    await tile.getByTestId("presentation-item-rename").fill("Otázky");
    await tile.getByTestId("presentation-item-rename").press("Enter");
    await expect(tile.getByTestId("presentation-item-title")).toHaveText("Otázky");
    await tile.getByTestId("presentation-item-menu").click();
    await tile.getByTestId("presentation-item-remove").click();
    await expect(tile).toHaveCount(0);
    expect(await stored(request)).toEqual([]);
  });
}

test("a program on this PC is added by the address that names it (#415)", async ({ page, request }) => {
  await request.post("/__mock/web-host", { data: { on: true } });
  await presentation(page, request);
  await page.getByTestId("presentation-web-add").click();
  await page.getByTestId("presentation-web-url").fill("http://127.0.0.1:8777/live");
  await page.getByTestId("presentation-web-title").fill("Kvíz");
  await page.getByTestId("presentation-web-save").click();
  await expect(page.getByTestId("presentation-item-title")).toHaveText("Kvíz");
  expect((await stored(request))[0].web_page.url).toBe("http://127.0.0.1:8777/live");
});

test("an address only the server knows leads to this PC is refused with its reason (#415)", async ({ page, request }) => {
  await request.post("/__mock/web-host", { data: { on: true } });
  await presentation(page, request);
  await page.getByTestId("presentation-web-add").click();
  await page.getByTestId("presentation-web-url").fill("http://tento-pocitac.test:8920/");
  await page.getByTestId("presentation-web-title").fill("Ovládanie");
  await page.getByTestId("presentation-web-save").click();
  await expect(page.getByTestId("presentation-web-note")).toHaveText(
    "Neuložené: Adresa vedie na tento počítač. Program, ktorý na ňom beží, sa otvára len ako http://127.0.0.1:port (port od 1024, nie 8920).",
  );
  await expect(page.getByTestId("presentation-web-title")).toHaveValue("Ovládanie");
  expect(await stored(request)).toEqual([]);
  // The browser itself logs the refused request, and nothing else is logged.
  const refusals = realConsoleErrors();
  expect(refusals).toHaveLength(1);
  expect(refusals[0]).toContain("400");
  consoleMessages = [];
});
