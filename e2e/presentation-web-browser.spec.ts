import { test, expect } from "@playwright/test";

import { openCategory } from "./settings-save";
import { allowConsole, mock, open, pageDoes, pages, said, webPageTests } from "./web-page-view";

// #415 phase 3: what a whole browser does beyond clicking and typing: marking
// and dragging, copying out, the page's own questions, giving it a file, and
// signing out of all pages.

webPageTests();

test("the mouse button goes down and up as it does here, held it drags (#415)", async ({ page, request }) => {
  await page.setViewportSize({ width: 1600, height: 1000 });
  await pages(page, request);
  await open(page, 1);
  await expect.poll(async () => (await mock(request)).opens).toBe(1);
  const canvas = page.getByTestId("player-page-picture");
  await canvas.scrollIntoViewIfNeeded();
  const box = (await canvas.boundingBox())!;
  const at = (x: number, y: number) => [box.x + (x * box.width) / 1920, box.y + (y * box.height) / 1080] as const;
  const near = (a: number, b: number) => expect(Math.abs(a - b), `${a} is not ${b}`).toBeLessThanOrEqual(3);

  await page.mouse.move(...at(200, 300));
  await page.mouse.down();
  await expect.poll(async () => (await said(request, "press")).length).toBe(1);
  expect(await said(request, "release"), "it stays down").toEqual([]);
  await page.mouse.move(...at(900, 500), { steps: 10 });
  // Out of the page: it stays at the page's edge.
  await page.mouse.move(box.x - 60, at(0, 700)[1], { steps: 5 });
  await page.mouse.up();
  await expect.poll(async () => (await said(request, "release")).length).toBe(1);
  const all = (await mock(request)).said.filter((s) => ["press", "move", "release"].includes(s.type));
  const down = all.findIndex((s) => s.type === "press");
  near(all[down].x!, 200);
  near(all[down].y!, 300);
  const way = all.slice(down + 1);
  expect(way.filter((s) => s.type === "move").length).toBeGreaterThan(0);
  const up = way.at(-1)!;
  expect(up.type, "the last word").toBe("release");
  expect(up.x).toBe(0);
  near(up.y!, 700);
  // Up again: the mouse only goes over the page, and beside it says nothing.
  await page.mouse.move(...at(100, 100));
  await expect.poll(async () => (await said(request, "move")).at(-1)!.x).toBeGreaterThan(90);
  const moves = (await said(request, "move")).length;
  await page.mouse.move(box.x - 60, box.y + 60);
  await page.waitForTimeout(200);
  expect(await said(request, "move")).toHaveLength(moves);
});

for (const secure of [true, false]) {
  test(`the marked text is copied ${secure ? "over https" : "without navigator.clipboard"} (#415)`, async ({ page, context, request }) => {
    await context.grantPermissions(["clipboard-read", "clipboard-write"]);
    // What this computer's clipboard holds, read and set by another tab.
    const other = await context.newPage();
    await other.goto("/share");
    const clipboard = async () => {
      await other.bringToFront();
      const text = await other.evaluate(() => navigator.clipboard.readText());
      await page.bringToFront();
      return text;
    };
    await other.evaluate(() => navigator.clipboard.writeText("before"));
    // As on http://resolume-snv:8920.
    if (!secure) await page.addInitScript(() => Object.defineProperty(navigator, "clipboard", { value: undefined }));
    await pages(page, request);
    await open(page, 1);
    const copy = page.getByTestId("player-page-copy");
    const copied = page.getByTestId("player-page-copied");
    await expect.poll(async () => (await mock(request)).opens).toBe(1);
    await expect(copy).toBeDisabled();
    // With nothing marked Ctrl+C leaves the clipboard as it is.
    await page.getByTestId("player-page-picture").click();
    await page.keyboard.press("Control+c");
    expect(await clipboard()).toBe("before");

    const verse = "Ľúbezný verš:\n\"Haleluja\" 😀";
    await pageDoes(request, { marked: verse });
    await expect(copy).toBeEnabled();
    await page.getByTestId("player-page-picture").click();
    await page.keyboard.press("Control+c");
    await expect(copied).toHaveText("Skopírované.");
    expect(await clipboard()).toBe(verse);
    // Another text: the word about the last one is gone.
    await pageDoes(request, { marked: "začiatok", cut: true });
    await expect(copied).toHaveText("");
    await copy.click();
    await expect(copied).toHaveText("Text je pridlhý, skopíroval sa jeho začiatok.");
    expect(await clipboard()).toBe("začiatok");
    await expect(page.getByTestId("player-page-keys")).toHaveValue("\u200b");
    expect(await said(request, "text"), "nothing was typed into the page").toEqual([]);

    await pageDoes(request, { marked: "" });
    await expect(copy).toBeDisabled();
    await pageDoes(request, { marked: "x" });
    await expect(copy).toBeEnabled();
    await pageDoes(request, { drop: true });
    await expect(copy, "a page that is not there has nothing marked").toBeDisabled();
    await other.close();
  });
}

test("the page's message boxes are answered over its picture (#415)", async ({ page, request }) => {
  await pages(page, request);
  await open(page, 1);
  await expect.poll(async () => (await mock(request)).opens).toBe(1);
  const box = page.getByTestId("page-ask");
  const text = page.getByTestId("page-ask-text");
  const title = page.getByTestId("page-ask-title");
  const field = page.getByTestId("page-ask-field");
  const answers = async () => (await said(request, "answer")).map((s) => [s.ask, s.answer]);
  const asks = (ask: number, kind: string, text: string, more = {}) =>
    pageDoes(request, { ask: { ask, kind, server: "a.sk", text, ...more } });

  await asks(1, "alert", "Prvý riadok\n<b>druhý</b>");
  await expect(title).toHaveText("Stránka a.sk hovorí:");
  await expect(text).toHaveText("Prvý riadok\n<b>druhý</b>", { useInnerText: true });
  await expect(page.getByTestId("page-ask-cancel")).toHaveCount(0);
  await expect(page.getByTestId("page-ask-ok")).toBeFocused();
  await page.keyboard.press("Enter");
  await expect(box).toHaveCount(0);
  await expect.poll(answers).toEqual([[1, { ok: null }]]);
  await expect(page.getByTestId("player-page-keys"), "the keyboard is the page's again").toBeFocused();

  await asks(2, "confirm", "Naozaj?");
  await expect(title).toHaveText("Stránka a.sk sa pýta:");
  await page.getByTestId("page-ask-ok").click();
  await expect(box).toHaveCount(0);
  await asks(3, "confirm", "Naozaj?");
  await page.getByTestId("page-ask-cancel").click();
  await expect.poll(answers).toEqual([[1, { ok: null }], [2, { ok: null }], [3, "cancel"]]);

  await asks(4, "prompt", "Meno?", { default: "Ján" });
  await expect(title).toHaveText("Stránka a.sk chce text:");
  await expect(field).toBeFocused();
  await expect(field).toHaveValue("Ján");
  await page.keyboard.type("Žofia");
  await page.keyboard.press("Enter");
  await expect.poll(async () => (await answers()).at(-1)).toEqual([4, { ok: "Žofia" }]);
  await asks(5, "prompt", "Meno?", { default: "Ján" });
  await expect(field).toBeFocused();
  await page.keyboard.press("Escape");
  await expect.poll(async () => (await answers()).at(-1)).toEqual([5, "cancel"]);
  expect(await said(request, "text"), "nothing went into the page").toEqual([]);

  // A long one scrolls inside the picture, its buttons can be reached.
  await asks(6, "confirm", "Dlhý text. ".repeat(1500));
  const picture = (await page.getByTestId("player-page-picture").boundingBox())!;
  const ok = (await page.getByTestId("page-ask-ok").boundingBox())!;
  expect(ok.y + ok.height).toBeLessThanOrEqual(picture.y + picture.height);
  // The next one takes its place, and the page can take one back.
  await asks(7, "alert", "Iná otázka");
  await expect(text).toHaveText("Iná otázka");
  await pageDoes(request, { ask: null });
  await expect(box).toHaveCount(0);
  // Lost with the line, and told again after it is joined again.
  await asks(8, "alert", "Po výpadku");
  await expect(text).toHaveText("Po výpadku");
  await pageDoes(request, { drop: true });
  await expect(box).toHaveCount(0);
  await expect(text).toHaveText("Po výpadku");
  await page.getByTestId("page-ask-ok").click();
  await expect.poll(async () => (await answers()).at(-1)).toEqual([8, { ok: null }]);
  expect(await answers()).toHaveLength(6);
});

test("the page gets the files it asks for (#415)", async ({ page, request }) => {
  const { items } = await pages(page, request);
  await open(page, 1);
  await expect.poll(async () => (await mock(request)).opens).toBe(1);
  const choose = async () => {
    const chooser = page.waitForEvent("filechooser");
    await page.getByTestId("page-ask-ok").click();
    return chooser;
  };
  const sent = page.getByTestId("page-ask-sent");
  const answers = async () => (await said(request, "answer")).map((s) => [s.ask, s.answer]);
  const file = (name: string, size: number) => ({ name, mimeType: "image/png", buffer: Buffer.alloc(size, 1) });
  const asks = (ask: number, more = {}) =>
    pageDoes(request, { ask: { ask, kind: "file", server: "a.sk", many: false, accept: ".png,image/jpeg", ...more } });

  await asks(1);
  await expect(page.getByTestId("page-ask-title")).toHaveText("Stránka a.sk chce súbor:");
  const one = await choose();
  expect(one.isMultiple()).toBe(false);
  expect(await one.element().getAttribute("accept")).toBe(".png,image/jpeg");
  await one.setFiles(file("Naša fotka & text.png", 70_000));
  await expect(page.getByTestId("page-ask")).toHaveCount(0);
  await expect.poll(answers).toEqual([[1, { files: [1] }]]);
  const got = async () => (await said(request, "file")).map((s) => [s.item, s.text, s.count]);
  expect(await got()).toEqual([[items[1], "Naša fotka & text.png", 70_000]]);

  await asks(2, { many: true });
  await expect(page.getByTestId("page-ask-title")).toHaveText("Stránka a.sk chce súbory:");
  await (await choose()).setFiles([file("a.png", 10), file("b.png", 0)]);
  await expect.poll(async () => (await answers()).at(-1)).toEqual([2, { files: [2, 3] }]);

  // Refused: it says why, and another one can be chosen.
  await asks(3, { refuse: "Súbor sa nepodarilo uložiť." });
  // A refused request is an error of the browser's own in the console.
  await page.route("**/web-page/files*", (route) => route.fulfill({ status: 200, contentType: "text/plain", body: "" }), { times: 1 });
  await (await choose()).setFiles(file("a.png", 10));
  await expect(sent).toHaveText("Súbor sa nepodarilo poslať.");
  await expect(page.getByTestId("page-ask-ok")).toBeEnabled();
  // Too big: not a byte is sent.
  // In the page's own world: what `chooser.element()` sets is not seen there.
  const pretend = async (files: { name: string; size: number }[]) => {
    await page.evaluate((files) => {
      const make = document.createElement.bind(document);
      document.createElement = (tag: string) => {
        document.createElement = make;
        const input = make(tag);
        const all = files.map(({ name, size }) => Object.defineProperty(new File(["x"], name), "size", { value: size }));
        Object.defineProperty(input, "files", { value: all });
        input.click = () => input.dispatchEvent(new Event("change"));
        return input;
      };
    }, files);
    await page.getByTestId("page-ask-ok").click();
  };
  await pretend([{ name: "video.mp4", size: 90_000_001 }]);
  await expect(sent).toHaveText("Súbor „video.mp4“ je väčší ako 90 MB.");
  await pretend(Array(101).fill({ name: "a.png", size: 1 }));
  await expect(sent).toHaveText("Naraz sa dá poslať najviac 100 súborov.");
  await page.getByTestId("page-ask-cancel").click();
  await expect.poll(async () => (await answers()).at(-1)).toEqual([3, "cancel"]);

  // Cancelled while it is sent: it is no answer to the next question.
  await asks(4);
  let release = () => {};
  const held = new Promise<void>((resolve) => (release = resolve));
  await page.route("**/web-page/files*", async (route) => {
    await held;
    await route.abort().catch(() => {});
  });
  await (await choose()).setFiles(file("a.png", 10));
  await expect(sent).toHaveText("Súbor sa posiela…");
  await expect(page.getByTestId("page-ask-ok")).toBeDisabled();
  await page.getByTestId("page-ask-cancel").click();
  await expect.poll(async () => (await answers()).at(-1)).toEqual([4, "cancel"]);
  await asks(5);
  await expect(sent).toHaveText("");
  release();
  await page.waitForTimeout(300);
  await expect(sent).toHaveText("");
  expect(await answers()).toHaveLength(4);
  expect((await got()).length).toBe(3);

  // Chosen after the question is over: it says so.
  await page.unroute("**/web-page/files*");
  const late = await choose();
  await pageDoes(request, { ask: null });
  await expect(page.getByTestId("page-ask")).toHaveCount(0);
  await late.setFiles(file("a.png", 10));
  await expect(page.getByTestId("player-page-copied")).toHaveText("Stránka už na súbor nečaká.");
  expect((await got()).length).toBe(3);

  // The view goes while the page still asks and has a text marked.
  await asks(6);
  const open_window = await choose();
  await pageDoes(request, { marked: "x" });
  await expect(page.getByTestId("player-page-copy")).toBeEnabled();
  await page.getByTestId("preview-stop").click();
  await expect(page.getByTestId("player-page")).toHaveCount(0);
  await open_window.setFiles(file("a.png", 10));
  await page.waitForTimeout(200);
  expect((await got()).length).toBe(3);
});

test("signing out of all pages asks first (#415)", async ({ page, request }) => {
  const logouts = async () => (await mock(request)).logouts;
  await page.goto("/");
  await page.getByTestId("nav-settings").click();
  await openCategory(page, "connections");
  const start = page.getByTestId("web-logout");
  const question = page.getByTestId("web-logout-question");
  const told = page.getByTestId("web-logout-told");
  await expect(start).toHaveText("Odhlásiť zo všetkých stránok");
  await start.click();
  await expect(question).toContainText("Naozaj odhlásiť?");
  await page.getByTestId("web-logout-no").click();
  await expect(question).toHaveCount(0);
  await start.click();
  await expect(question).toBeVisible();
  expect(await logouts(), "nothing before the answer").toBe(0);
  await page.getByTestId("web-logout-yes").click();
  await expect(told).toHaveText("Odhlásené zo všetkých stránok.");
  expect(await logouts()).toBe(1);

  // It says why it did not work. The browser itself writes a 500 to the
  // console.
  allowConsole(/the server responded with a status of 500/);
  const why = "Prihlásenia sa nepodarilo zmazať.";
  await page.route("**/web-pages/logout", (route) => route.fulfill({ status: 500, contentType: "text/plain; charset=utf-8", body: why }));
  await start.click();
  await expect(told).toHaveText("");
  await page.getByTestId("web-logout-yes").click();
  await expect(told).toHaveText(why);
  await expect(start).toBeEnabled();
});
