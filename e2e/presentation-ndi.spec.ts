import { test, expect, type APIRequestContext, type Page } from "@playwright/test";

// #415: a computer that sends NDI, as an item of a presentation: added by a
// pick of the sources the server sees, cut, changed and played with a tap; the
// Player says why there is no picture. Zero console errors is each test's last
// assertion.

const ALLOWED_CONSOLE = [
  /WebSocket connection/,
  /favicon/,
  /wasm.*instantiate/,
  /module specifier/,
  /integrity.*attribute.*ignored/,
];

let consoleMessages: string[] = [];

test.beforeEach(async ({ page, request }) => {
  consoleMessages = [];
  page.on("console", (msg) => {
    if (msg.type() === "error" || msg.type() === "warning") consoleMessages.push(`[${msg.type()}] ${msg.text()}`);
  });
  await request.post("/__mock/presentations-reset");
});

test.afterEach(async ({ request }) => {
  await request.post("/__mock/presentations-reset");
  expect(consoleMessages.filter((m) => !ALLOWED_CONSOLE.some((r) => r.test(m)))).toEqual([]);
});

const ALEX = { source: "ALEX-NB (OBS)", crop_left: 0, crop_top: 0, crop_right: 0, crop_bottom: 0, gain_db: 0, vban: null, dante: false };

async function stored(request: APIRequestContext) {
  const m = await (await request.get("/__mock/presentations")).json();
  return (Object.values(m.presentations)[0] as { items: any[] }).items;
}

async function presentation(page: Page, request: APIRequestContext): Promise<number> {
  await page.goto("/prezentacie");
  await page.getByTestId("presentation-new-name").fill("Konferencia");
  await page.getByTestId("presentation-create").click();
  await expect(page.getByTestId("presentation-youtube-add")).toBeVisible();
  return (await (await request.get("/api/v1/presentations")).json())[0].id;
}

for (const [label, size] of [
  ["a desktop", { width: 1600, height: 1000 }],
  ["a phone", { width: 390, height: 844 }],
] as const) {
  test(`a computer over NDI is added, cut, played and removed on ${label} (#415)`, async ({ page, request }) => {
    await page.setViewportSize(size);
    const id = await presentation(page, request);
    const field = (name: string) => page.getByTestId(`presentation-ndi-${name}`);
    await field("add").click();
    const editor = page.getByTestId("presentation-ndi");
    await expect(editor).toContainText("Nový počítač cez NDI");
    await expect(editor).toContainText("V sieti teraz nie je žiadny zdroj NDI.");

    // Refused on the page: nothing is sent.
    await field("save").click();
    await expect(field("note")).toHaveText("Zdroj je meno z NDI siete, najviac 200 znakov.");
    expect(await stored(request)).toEqual([]);

    // A computer that comes while the editor is open is offered.
    await request.post("/__mock/ndi-sources", { data: { sources: [ALEX.source, "PPT (Slides)"] } });
    await expect(field("pick")).toHaveText([ALEX.source, "PPT (Slides)"], { timeout: 10_000 });
    const box = (await editor.boundingBox())!;
    expect(box.x + box.width, "the editor fits the screen").toBeLessThanOrEqual(size.width);
    await field("pick").first().click();
    await expect(field("source")).toHaveValue(ALEX.source);
    await field("source").press("Enter");
    const tile = page.locator('[data-testid="presentation-item"][data-kind="ndi"]');
    await expect(tile).toHaveCount(1);
    await expect(editor).toHaveCount(0);
    await expect(tile.getByTestId("presentation-item-title")).toHaveText(ALEX.source);
    await expect(tile.locator(".pres-kind")).toHaveText("NDI");
    expect((await stored(request))[0].ndi_input).toEqual(ALEX);

    // A tap plays it; the Player says that it waits, then that it shows.
    await tile.getByTestId("presentation-item-play").click();
    const item = (await stored(request))[0];
    await expect
      .poll(async () => (await (await request.get("/__mock/play-video-calls")).json()).calls)
      .toEqual([{ playlist_id: id, video_id: item.video_id, item_id: item.id }]);
    const still = page.getByTestId("player-still");
    await expect(still).toHaveText(`Čaká sa na „${ALEX.source}“ v sieti NDI.`);
    await request.post("/__mock/ndi-sources", { data: { shows: "picture" } });
    await expect(still).toHaveText(`Obraz a zvuk z „${ALEX.source}“.`);

    // Its settings, from the tile's ⋯.
    await tile.getByTestId("presentation-item-menu").click();
    await tile.getByTestId("presentation-item-ndi").click();
    await expect(editor).toContainText("Upraviť počítač cez NDI");
    await expect(field("title")).toHaveCount(0);
    for (const [name, value] of [["left", "139"], ["top", "105"], ["right", "250"], ["bottom", "155"], ["gain", "-4,5"]]) {
      await field(name).fill(value);
    }
    await field("save").click();
    await expect(editor).toHaveCount(0);
    const cut = { ...ALEX, crop_left: 139, crop_top: 105, crop_right: 250, crop_bottom: 155, gain_db: -4.5 };
    expect((await stored(request))[0].ndi_input).toEqual(cut);

    // Opened again it shows what is stored; "Zrušiť" changes nothing.
    await tile.getByTestId("presentation-item-menu").click();
    await tile.getByTestId("presentation-item-ndi").click();
    await expect(field("left")).toHaveValue("139");
    await expect(field("gain")).toHaveValue("-4.5");
    await field("left").fill("0");
    await field("cancel").click();
    await expect(editor).toHaveCount(0);
    expect((await stored(request))[0].ndi_input).toEqual(cut);

    // Its sound from a VBAN stream; the Player says that none comes.
    await tile.getByTestId("presentation-item-menu").click();
    await tile.getByTestId("presentation-item-ndi").click();
    await expect(field("port"), "only with a stream").toHaveCount(0);
    await field("stream").fill("cg-resolume");
    await expect(field("port")).toHaveValue("6980");
    await field("from").fill("alex");
    await field("save").click();
    await expect(field("note")).toContainText("VBAN: názov prúdu má 1 až 16 znakov");
    const editorBox = (await editor.boundingBox())!;
    expect(editorBox.x + editorBox.width).toBeLessThanOrEqual(size.width);
    await field("from").fill("10.77.9.212");
    await field("port").fill("6982");
    await field("save").click();
    await expect(editor).toHaveCount(0);
    const vban = { stream: "cg-resolume", from: "10.77.9.212", port: 6982 };
    expect((await stored(request))[0].ndi_input).toEqual({ ...cut, vban });
    await request.post("/__mock/ndi-sources", { data: { quiet: true } });
    await expect(still).toHaveText(`Zvuk pre „${ALEX.source}“ neprichádza.`);

    await tile.getByTestId("presentation-item-menu").click();
    await tile.getByTestId("presentation-item-remove").click();
    await expect(tile).toHaveCount(0);

    // Sound alone: no source, named after its stream.
    await field("add").click();
    await field("stream").fill("cg-resolume");
    await field("save").click();
    await expect(tile.getByTestId("presentation-item-title")).toHaveText("cg-resolume");
    expect((await stored(request))[0].ndi_input).toEqual({
      ...ALEX,
      source: "",
      vban: { stream: "cg-resolume", from: "", port: 6980 },
    });

    // #449: the same item takes what arrives over Dante: music from Windows.
    await tile.getByTestId("presentation-item-menu").click();
    await tile.getByTestId("presentation-item-ndi").click();
    await field("dante").check();
    await expect(field("stream"), "one sound at a time").toHaveCount(0);
    await field("save").click();
    await expect(editor).toHaveCount(0);
    expect((await stored(request))[0].ndi_input).toEqual({ ...ALEX, source: "", dante: true });
  });
}
