import { test, expect, type APIRequestContext, type Page } from "@playwright/test";

// #376: an operator sets where a presentation's video starts and ends (from
// the Player's position and by typing) and how long it fades, on a desktop
// and on a phone. The mock keeps the points per ITEM, like the server; its
// clip is 65 s long. Zero console errors is each test's last assertion.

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

type Item = {
  id: number;
  video_id: number;
  kind: string;
  start_ms: number | null;
  end_ms: number | null;
  fade_ms: number;
  xfade_ms: number | null;
  end_hold: boolean;
  fit: string;
};

async function items(request: APIRequestContext): Promise<Item[]> {
  const mock = await (await request.get("/__mock/presentations")).json();
  return (Object.values(mock.presentations)[0] as { items: Item[] }).items;
}

/** A presentation with these files, its page open. */
async function presentation(page: Page, files: string[]) {
  await page.goto("/prezentacie");
  await page.getByTestId("presentation-new-name").fill("Koncert");
  await page.getByTestId("presentation-create").click();
  await expect(page.getByTestId("presentation-status")).toHaveText("Prezentácia vytvorená.");
  await page
    .getByTestId("presentation-files")
    .setInputFiles(files.map((name, i) => ({ name, mimeType: "video/mp4", buffer: Buffer.alloc(1000, i + 1) })));
  await expect(page.getByTestId("presentation-item")).toHaveCount(files.length, { timeout: 15000 });
}

const tile = (page: Page, n: number) => page.getByTestId("presentation-item").nth(n);
const tap = (page: Page, n: number) => tile(page, n).getByTestId("presentation-item-play").click();

/** Drag the Player's seek bar to `ms` of `length` with the real mouse. */
async function seekTo(page: Page, ms: number, length: number) {
  const bar = page.getByTestId("player-seek");
  await bar.scrollIntoViewIfNeeded();
  const box = (await bar.boundingBox())!;
  const thumb = 16;
  const x = (at: number) => box.x + thumb / 2 + ((box.width - thumb) * at) / length;
  await page.mouse.move(x(Number(await bar.inputValue())), box.y + box.height / 2);
  await page.mouse.down();
  await page.mouse.move(x(ms), box.y + box.height / 2, { steps: 6 });
  await page.mouse.up();
}

test("a start and an end are set from the Player, typed, refused and cleared; the tile shows the part (#376)", async ({
  page,
  request,
}) => {
  await page.setViewportSize({ width: 1600, height: 1000 });
  await presentation(page, ["Klip.mp4"]);
  const row = page.getByTestId("presentation-trim");
  await expect(row, "nothing in the Player yet").toHaveCount(0);

  // The tap names its item, and the whole clip plays.
  await tap(page, 0);
  const [clip] = await items(request);
  await expect(row).toHaveAttribute("data-item", String(clip.id));
  await expect(page.getByTestId("presentation-trim-sum")).toHaveText("hrá celé (1:05)");
  const calls = (await (await request.get("/__mock/play-video-calls")).json()).calls;
  expect(calls.at(-1)).toMatchObject({ video_id: clip.video_id, item_id: clip.id });

  // "Začiatok tu" = the position the bar shows.
  await seekTo(page, 10_000, 65_000);
  const start = Number(await page.getByTestId("player-seek").inputValue());
  expect(start).toBeGreaterThan(5_000);
  await page.getByTestId("presentation-trim-start-here").click();
  await expect.poll(async () => (await items(request))[0].start_ms).toBe(start);
  await seekTo(page, 40_000, 65_000);
  const end = Number(await page.getByTestId("player-seek").inputValue());
  await page.getByTestId("presentation-trim-end-here").click();
  await expect.poll(async () => (await items(request))[0]).toMatchObject({ start_ms: start, end_ms: end });

  // Typed: the end to 0:50,5; the field shows it as it is kept.
  const endField = page.getByTestId("presentation-trim-end");
  await endField.fill("50.5");
  await endField.press("Enter");
  await expect(endField).toHaveValue("0:50,5");
  await expect.poll(async () => (await items(request))[0].end_ms).toBe(50_500);
  const startField = page.getByTestId("presentation-trim-start");
  await startField.fill("5");
  await startField.press("Enter");
  await expect(page.getByTestId("presentation-trim-sum")).toHaveText("hrá 0:05 – 0:50,5 z 1:05");
  await expect(tile(page, 0).locator(".pres-len")).toHaveText("✂ 0:45");
  await expect(tile(page, 0).getByTestId("presentation-item-play")).toHaveAttribute("title", /hrá 0:05 – 0:50,5 z 1:05/);

  // What cannot play is refused in Slovak, and nothing is sent or changed.
  const note = page.getByTestId("presentation-trim-note");
  for (const [typed, why] of [
    ["0:55", "Začiatok musí byť pred koncom."],
    ["2:00", "Čas je mimo dĺžky položky."],
    ["abc", "Zadaj čas ako 1:23 alebo 1:23,5."],
  ]) {
    await startField.fill(typed);
    await startField.press("Enter");
    await expect(note).toHaveText(why);
    await expect(startField).toHaveValue("0:05");
  }
  expect((await items(request))[0]).toMatchObject({ start_ms: 5_000, end_ms: 50_500 });

  // The next tap plays from the start point.
  await tap(page, 0);
  await expect(page.getByTestId("player-pos")).toHaveText("0:05 / 1:05");

  // Both are cleared: one by ✕, one by an empty field.
  await page.getByTestId("presentation-trim-start-clear").click();
  await expect.poll(async () => (await items(request))[0].start_ms).toBeNull();
  await endField.fill("");
  await endField.press("Enter");
  await expect.poll(async () => (await items(request))[0].end_ms).toBeNull();
  await expect(tile(page, 0).locator(".pres-len")).toHaveText("1:05");
});

test("the points and the fade belong to the tile, and an item is trimmed without playing it (#376)", async ({
  page,
  request,
}) => {
  await presentation(page, ["Prvý.mp4", "Druhý.mp4", "Fotka.png"]);
  // The tile's ⋯ opens the row; "tu" needs the item in the Player.
  await tile(page, 1).getByTestId("presentation-item-menu").click();
  await tile(page, 1).getByTestId("presentation-item-trim").click();
  const row = page.getByTestId("presentation-trim");
  await expect(row).toContainText("Strih: Druhý");
  await expect(row).toBeInViewport();
  await expect(page.getByTestId("presentation-trim-start-here")).toBeDisabled();
  await expect(page.getByTestId("presentation-trim-start-clear")).toBeDisabled();
  await page.getByTestId("presentation-trim-start").fill("0:20");
  await page.getByTestId("presentation-trim-start").press("Enter");
  await expect(tile(page, 1).locator(".pres-len")).toHaveText("✂ 0:45");
  await expect(tile(page, 0).locator(".pres-len"), "the other tile").toHaveText("1:05");

  // The fade: 1 s unless set, 0 to 10 s.
  const fade = page.getByTestId("presentation-trim-fade");
  await expect(fade).toHaveValue("1");
  await fade.fill("2,5");
  await fade.press("Enter");
  await expect.poll(async () => (await items(request)).map((i) => i.fade_ms)).toEqual([1000, 2500, 1000]);
  await expect(fade).toHaveValue("2,5");
  await fade.fill("11");
  await fade.press("Enter");
  await expect(page.getByTestId("presentation-trim-note")).toHaveText("Prelínanie je 0 až 10 sekúnd.");
  await expect(fade).toHaveValue("2,5");

  // A tap moves the row to the tile that plays; a picture has no points,
  // only its transition (#392 gap 2).
  await tap(page, 0);
  await expect(row).toContainText("Strih: Prvý");
  await tile(page, 2).getByTestId("presentation-item-menu").click();
  await expect(tile(page, 2).getByTestId("presentation-item-trim")).toHaveCount(0);
  await expect(tile(page, 2).getByTestId("presentation-item-transition")).toHaveCount(1);
  await tap(page, 2);
  await expect(page.getByTestId("player-still")).toBeVisible();
  await expect(row).toContainText("Prechod a prispôsobenie: Fotka");
  await expect(page.getByTestId("presentation-trim-start")).toHaveCount(0);
  await expect(page.getByTestId("presentation-trim-fade")).toHaveCount(0);
  await expect(page.getByTestId("presentation-trim-xfade")).toBeVisible();
});

test("an item's own transition and a video's held end are set and kept over a reload (#392 gaps 2, 5)", async ({
  page,
  request,
}) => {
  await presentation(page, ["Klip.mp4", "Fotka.png"]);
  const bodies: unknown[] = [];
  page.on("request", (r) => {
    if (r.method() === "PUT" && r.url().endsWith("/transition")) bodies.push(r.postDataJSON());
  });
  // A photo's ⋯ opens its row: the transition only.
  await tile(page, 1).getByTestId("presentation-item-menu").click();
  await tile(page, 1).getByTestId("presentation-item-transition").click();
  const row = page.getByTestId("presentation-trim");
  await expect(row).toContainText("Prechod a prispôsobenie: Fotka");
  const xfade = page.getByTestId("presentation-trim-xfade");
  await expect(xfade).toHaveValue("");
  await expect(xfade).toHaveAttribute("placeholder", "podľa prezentácie (1 s)");
  const own = async () => (await items(request)).map((i) => i.xfade_ms);
  await xfade.fill("0");
  await xfade.press("Enter");
  await expect.poll(own).toEqual([null, 0]);
  await xfade.fill("1,5");
  await xfade.press("Enter");
  await expect.poll(own).toEqual([null, 1500]);
  await expect(xfade).toHaveValue("1,5");
  await xfade.fill("6");
  await xfade.press("Enter");
  await expect(page.getByTestId("presentation-trim-note")).toHaveText("Prechod je najviac 5 sekúnd.");
  await expect(xfade).toHaveValue("1,5");
  await xfade.fill("");
  await xfade.press("Enter");
  await expect.poll(own).toEqual([null, null]);

  // A video's row carries it under its points.
  await tile(page, 0).getByTestId("presentation-item-menu").click();
  await tile(page, 0).getByTestId("presentation-item-trim").click();
  await expect(row).toContainText("Strih: Klip");
  await xfade.fill("0,5");
  await xfade.press("Enter");
  await expect.poll(own).toEqual([500, null]);
  expect(bodies).toEqual([{ xfade_ms: 0 }, { xfade_ms: 1500 }, { xfade_ms: null }, { xfade_ms: 500 }]);

  // #392 gap 5: the video's end holds its last picture (a photo has no
  // such choice: it stands until the next tap anyway).
  const hold = page.getByTestId("presentation-trim-hold");
  await expect(hold).not.toBeChecked();
  await hold.check();
  await expect.poll(async () => (await items(request)).map((i) => i.end_hold)).toEqual([true, false]);

  await page.reload();
  await expect(page.getByTestId("presentation-item")).toHaveCount(2, { timeout: 10000 });
  await tile(page, 0).getByTestId("presentation-item-menu").click();
  await tile(page, 0).getByTestId("presentation-item-trim").click();
  await expect(page.getByTestId("presentation-trim-xfade")).toHaveValue("0,5");
  await expect(page.getByTestId("presentation-trim-hold")).toBeChecked();
  await tile(page, 1).getByTestId("presentation-item-menu").click();
  await tile(page, 1).getByTestId("presentation-item-transition").click();
  await expect(page.getByTestId("presentation-trim")).toContainText("Prechod a prispôsobenie: Fotka");
  await expect(page.getByTestId("presentation-trim-hold")).toHaveCount(0);
});

test("an item's placement is chosen, saved only when it changes and kept over a reload (#392 gap 3)", async ({
  page,
  request,
}) => {
  await presentation(page, ["Klip.mp4", "Fotka.png"]);
  const bodies: unknown[] = [];
  page.on("request", (r) => {
    if (r.method() === "PUT" && r.url().endsWith("/fit")) bodies.push(r.postDataJSON());
  });
  const fits = async () => (await items(request)).map((i) => i.fit);
  const select = page.getByTestId("presentation-trim-fit");
  // A photo's row: the whole picture unless chosen otherwise.
  await tile(page, 1).getByTestId("presentation-item-menu").click();
  await tile(page, 1).getByTestId("presentation-item-transition").click();
  await expect(page.getByTestId("presentation-trim")).toContainText("Prechod a prispôsobenie: Fotka");
  await expect(select).toHaveValue("fit");
  await expect(select.locator("option")).toHaveText(["Celý obrázok", "Vyplniť (orezať)", "Roztiahnuť"]);
  await select.selectOption("stretch");
  await expect.poll(fits).toEqual(["fit", "stretch"]);
  await expect(page.getByTestId("presentation-trim-note")).toHaveText("Prispôsobenie platí od ďalšieho spustenia položky.");
  // The same choice again sends nothing.
  await select.selectOption("stretch");
  // A video's row too.
  await tile(page, 0).getByTestId("presentation-item-menu").click();
  await tile(page, 0).getByTestId("presentation-item-trim").click();
  await expect(page.getByTestId("presentation-trim")).toContainText("Strih: Klip");
  await expect(select).toHaveValue("fit");
  await select.selectOption("fill");
  await expect.poll(fits).toEqual(["fill", "stretch"]);
  expect(bodies).toEqual([{ fit: "stretch" }, { fit: "fill" }]);

  await page.reload();
  await expect(page.getByTestId("presentation-item")).toHaveCount(2, { timeout: 10000 });
  await tile(page, 0).getByTestId("presentation-item-menu").click();
  await tile(page, 0).getByTestId("presentation-item-trim").click();
  await expect(page.getByTestId("presentation-trim-fit")).toHaveValue("fill");
  await tile(page, 1).getByTestId("presentation-item-menu").click();
  await tile(page, 1).getByTestId("presentation-item-transition").click();
  await expect(page.getByTestId("presentation-trim")).toContainText("Prechod a prispôsobenie: Fotka");
  await expect(page.getByTestId("presentation-trim-fit")).toHaveValue("stretch");

  // Anything but the three names is refused, in Slovak.
  const mock = await (await request.get("/__mock/presentations")).json();
  const pres = Object.keys(mock.presentations)[0];
  const [video] = await items(request);
  const refused = await request.put(`/api/v1/presentations/${pres}/items/${video.id}/fit`, { data: { fit: "cover" } });
  expect(refused.status()).toBe(400);
  expect(await refused.text()).toBe("Prispôsobenie je fit, fill alebo stretch.");
  expect(await fits()).toEqual(["fill", "stretch"]);
});

test("a sound's row offers no held end: its picture is black (#392 gap 5)", async ({ page, request }) => {
  await presentation(page, ["Piesen.mp3"]);
  await tap(page, 0);
  await expect(page.getByTestId("presentation-trim")).toContainText("Strih: Piesen");
  await expect(page.getByTestId("presentation-trim-fade")).toBeVisible();
  await expect(page.getByTestId("presentation-trim-hold")).toHaveCount(0);
  // #392 gap 3: nor a placement: there is nothing to place.
  await expect(page.getByTestId("presentation-trim-fit")).toHaveCount(0);
  const [item] = await items(request);
  const mock = await (await request.get("/__mock/presentations")).json();
  const pres = Object.keys(mock.presentations)[0];
  const refused = await request.put(`/api/v1/presentations/${pres}/items/${item.id}/end`, { data: { hold: true } });
  expect(refused.status()).toBe(400);
});

test("on a phone the row fits and every control takes a finger (#376)", async ({ page, request }) => {
  await page.setViewportSize({ width: 390, height: 844 });
  await presentation(page, ["IMG_0042.MOV"]);
  await tap(page, 0);
  await page.getByTestId("presentation-trim").scrollIntoViewIfNeeded();
  for (const id of ["start", "start-here", "start-clear", "end", "end-here", "end-clear", "fade", "xfade", "fit"]) {
    const control = page.getByTestId(`presentation-trim-${id}`);
    const box = (await control.boundingBox())!;
    expect(box.height, id).toBeGreaterThanOrEqual(44);
    expect(box.x, id).toBeGreaterThanOrEqual(0);
    expect(box.x + box.width, id).toBeLessThanOrEqual(390);
  }
  // #392 gap 5: the held end's whole label takes the finger (a tap on its
  // text checks the box).
  const hold = (await page.getByTestId("presentation-trim-hold").locator("xpath=..").boundingBox())!;
  expect(hold.height, "hold").toBeGreaterThanOrEqual(44);
  expect(hold.x, "hold").toBeGreaterThanOrEqual(0);
  expect(hold.x + hold.width, "hold").toBeLessThanOrEqual(390);
  const overflow = await page.evaluate(
    () => document.documentElement.scrollWidth - document.documentElement.clientWidth,
  );
  expect(overflow, "no sideways scroll on a phone").toBeLessThanOrEqual(0);
  await page.getByTestId("presentation-trim-end").fill("30");
  await page.getByTestId("presentation-trim-end").blur();
  await expect.poll(async () => (await items(request))[0].end_ms).toBe(30_000);
  await expect(tile(page, 0).locator(".pres-len")).toHaveText("✂ 0:30");
});

test("a save in flight takes neither the next field's text, the next point nor the tap after it (#376)", async ({
  page,
  request,
}) => {
  await presentation(page, ["Klip.mp4"]);
  await tap(page, 0);
  await expect(page.getByTestId("presentation-trim")).toBeVisible();
  // Every save takes 600 ms, and the order the server got the requests in.
  const got: string[] = [];
  await page.route(/\/(trim|play-video)$/, async (route) => {
    const body = route.request().postDataJSON();
    if (route.request().method() === "PUT") await new Promise((go) => setTimeout(go, 600));
    got.push(route.request().method() === "PUT" ? `${body.start_ms}-${body.end_ms}` : "play");
    await route.continue();
  });
  const end = page.getByTestId("presentation-trim-end");
  await page.getByTestId("presentation-trim-start").fill("0:10");
  await page.keyboard.press("Tab"); // saved; the focus goes on
  await end.click();
  await page.keyboard.type("0:2");
  await expect(tile(page, 0).locator(".pres-len")).toHaveText("✂ 0:55"); // the first save landed
  await expect(end).toBeFocused();
  await page.keyboard.type("0");
  await expect(end).toHaveValue("0:20");
  // The press on the tile ends the typing (the save starts) and is a tap.
  await tile(page, 0).scrollIntoViewIfNeeded();
  const thumb = (await tile(page, 0).getByTestId("presentation-item-play").boundingBox())!;
  await page.mouse.move(thumb.x + thumb.width / 2, thumb.y + thumb.height / 2);
  await page.mouse.down();
  await expect(tile(page, 0).locator(".pres-len")).toHaveText("✂ 0:10");
  await page.mouse.up();
  await expect.poll(() => got).toEqual(["10000-null", "10000-20000", "play"]);
  await expect(page.getByTestId("player-pos")).toHaveText("0:10 / 1:05");

  // A tap while the save is still on its way waits for it.
  await page.getByTestId("presentation-trim-start-clear").click();
  await tap(page, 0);
  await expect.poll(() => got.slice(3)).toEqual(["null-20000", "play"]);
  await expect(page.getByTestId("player-pos")).toHaveText("0:00 / 1:05");
  expect((await items(request))[0]).toMatchObject({ start_ms: null, end_ms: 20_000 });
});

test("a request that hangs holds back no tap of another tile, and its own tile's only for a moment (#376)", async ({
  page,
  request,
}) => {
  await presentation(page, ["Prvý.mp4", "Druhý.mp4"]);
  const [first, second] = await items(request);
  await tap(page, 0);
  await expect(page.getByTestId("presentation-trim")).toHaveAttribute("data-item", String(first.id));
  const plays: { item: number; at: number }[] = [];
  page.on("request", (r) => {
    if (r.url().endsWith("/play-video")) plays.push({ item: r.postDataJSON().item_id, at: Date.now() });
  });
  const start = page.getByTestId("presentation-trim-start");
  let hang = true;
  await page.route(/\/trim$/, (route) => (hang ? undefined : route.continue())); // no answer, ever

  // Another tile's tap goes out at once.
  await start.fill("0:10");
  await start.press("Enter");
  let tapped = Date.now();
  await tap(page, 1);
  await expect.poll(() => plays.map((p) => p.item)).toEqual([second.id]);
  expect(plays[0].at - tapped).toBeLessThan(1500);

  // The same tile's tap waits for its save, about 3 s; then it plays.
  await tile(page, 0).getByTestId("presentation-item-menu").click();
  await tile(page, 0).getByTestId("presentation-item-trim").click();
  await expect(page.getByTestId("presentation-trim")).toHaveAttribute("data-item", String(first.id));
  await start.fill("0:12");
  await start.press("Enter");
  await expect(page.getByTestId("presentation-trim-note")).toHaveText("Uloženie zlyhalo: server neodpovedá", { timeout: 10000 });
  await expect(start, "the old point is back").toHaveValue("");
  await start.fill("0:14");
  await start.press("Enter");
  tapped = Date.now();
  await tap(page, 0);
  await expect.poll(() => plays.length, { timeout: 8000 }).toBe(2);
  expect(plays[1].item).toBe(first.id);
  expect(plays[1].at - tapped).toBeGreaterThan(1500);
  expect(plays[1].at - tapped).toBeLessThan(4500);

  // A tap that waits is overtaken by a newer one: it never plays after it.
  await start.fill("0:16");
  await start.press("Enter");
  await tap(page, 0);
  await tap(page, 1);
  await expect.poll(() => plays.length).toBe(3);
  await page.waitForTimeout(3500); // past the wait of the tap before it
  expect(plays.map((p) => p.item)).toEqual([second.id, first.id, second.id]);

  // Saves go on once the server answers, and the page reads again.
  hang = false;
  await tap(page, 0);
  await expect(page.getByTestId("presentation-trim")).toHaveAttribute("data-item", String(first.id));
  await start.fill("0:20");
  await start.press("Enter");
  await expect(tile(page, 0).locator(".pres-len")).toHaveText("✂ 0:45");
  expect((await items(request))[0].start_ms).toBe(20_000);
});

test("a tap whose request hangs is given up by the next tap, which plays at once (#376)", async ({ page, request }) => {
  await presentation(page, ["Prvý.mp4", "Druhý.mp4"]);
  const [first, second] = await items(request);
  const givenUp: number[] = [];
  page.on("requestfailed", (r) => {
    if (r.url().endsWith("/play-video")) givenUp.push(r.postDataJSON().item_id);
  });
  await page.route(/\/play-video$/, (route) =>
    route.request().postDataJSON().item_id === first.id ? undefined : route.continue(),
  );
  await tap(page, 0);
  await tap(page, 1);
  await expect(page.getByTestId("player-title")).toContainText("Druhý", { timeout: 2000 });
  // It can no longer land over the newer one, and is no failure to tell.
  // (Chromium names an answered 204 "failed" too.)
  await expect.poll(() => givenUp).toContain(first.id);
  await expect(page.getByTestId("presentation-status")).not.toContainText("zlyhalo");
  const calls = (await (await request.get("/__mock/play-video-calls")).json()).calls;
  expect(calls.map((c: { item_id: number }) => c.item_id)).toEqual([second.id]);
});

test("a failed save is told in the row and the old point comes back (#376)", async ({ page, request }) => {
  await presentation(page, ["Klip.mp4"]);
  await tap(page, 0);
  await page.route(/\/trim$/, (route) => route.fulfill({ status: 500, body: "" }));
  const start = page.getByTestId("presentation-trim-start");
  await start.fill("0:10");
  await start.press("Enter");
  await expect(page.getByTestId("presentation-trim-note")).toContainText("Uloženie zlyhalo");
  await expect(start).toHaveValue("");
  await expect(page.getByTestId("presentation-trim-sum")).toHaveText("hrá celé (1:05)");
  expect((await items(request))[0].start_ms).toBeNull();
  // The 500 is the point of the test, not a bug (sp-ui-frontend.md).
  consoleMessages = consoleMessages.filter((m) => !/Failed to load resource.*500/.test(m));
});

test("with one file twice a point never goes to the tile another tab did not tap (#376)", async ({
  page,
  context,
  request,
}) => {
  await presentation(page, ["Klip.mp4"]);
  await request.post("/__mock/presentation-twin"); // the same file once more
  await expect(page.getByTestId("presentation-item")).toHaveCount(2, { timeout: 10000 });
  const other = await context.newPage();
  await other.goto("/prezentacie");
  await expect(other.getByTestId("presentation-item")).toHaveCount(2);
  await tap(page, 1);
  const [first, second] = await items(request);
  await expect(page.getByTestId("presentation-trim")).toHaveAttribute("data-item", String(second.id));
  // The other tab knows the file that plays, not which of its tiles.
  await expect(other.getByTestId("player-title")).toContainText("Klip");
  await expect(other.getByTestId("presentation-trim")).toHaveCount(0);
  await tile(other, 1).getByTestId("presentation-item-menu").click();
  await tile(other, 1).getByTestId("presentation-item-trim").click();
  await expect(other.getByTestId("presentation-trim-start-here")).toBeEnabled();
  await other.getByTestId("presentation-trim-start").fill("7");
  await other.getByTestId("presentation-trim-start").press("Enter");
  await expect.poll(async () => (await items(request)).map((i) => i.start_ms)).toEqual([null, 7_000]);
  expect(first.video_id).toBe(second.video_id);
  await other.close();
});

test("a read of the presentation that lands while the fade is typed leaves the typed text, and Enter is refused in the row (#376)", async ({
  page,
  request,
}) => {
  // CI 11.12.2026 (twice): the read after the 2,5 s save landed between
  // "11" and Enter, put "2,5" back into the field being typed into, and the
  // Enter then changed nothing: no refusal, the operator's "11" gone. Here
  // another tab moves the end while "11" is typed, so the page's 2 s read
  // lands in that moment every time.
  await presentation(page, ["Klip.mp4"]);
  await tap(page, 0);
  const fade = page.getByTestId("presentation-trim-fade");
  await fade.fill("2,5");
  await fade.press("Enter");
  await expect.poll(async () => (await items(request))[0].fade_ms).toBe(2500);
  await expect(fade).toHaveValue("2,5");
  await fade.fill("11");
  const mock = await (await request.get("/__mock/presentations")).json();
  const id = Object.keys(mock.presentations)[0];
  const [clip] = await items(request);
  const elsewhere = await request.put(`/api/v1/presentations/${id}/items/${clip.id}/trim`, {
    data: { start_ms: null, end_ms: 50_000 },
  });
  expect(elsewhere.ok()).toBe(true);
  await expect(page.getByTestId("presentation-trim-sum")).toContainText("0:50 z 1:05");
  await expect(fade, "the field being typed into keeps its text").toHaveValue("11");
  await fade.press("Enter");
  await expect(page.getByTestId("presentation-trim-note")).toHaveText("Prelínanie je 0 až 10 sekúnd.");
  await expect(fade).toHaveValue("2,5");
  expect((await items(request))[0]).toMatchObject({ fade_ms: 2500, end_ms: 50_000 });
});
