import { test, expect, Locator, Page } from "@playwright/test";

// #379 (the owner, 10.12.2026): the program bar is on EVERY page, small, with
// a warning border, and a button that cuts the program is red ONLY while its
// source is on program. At 1400×1000 and 390×844. The cuts themselves:
// `program-control.spec.ts`.

const ALLOWED_CONSOLE = [
  /WebSocket connection/,
  /favicon/,
  /integrity.*attribute.*ignored/, // Chrome SRI preload warning (crbug.com/981419)
];
const RED = "rgb(239, 75, 103)"; // --error
const AMBER = "rgb(240, 180, 60)"; // --warning
const DESKTOP = { width: 1400, height: 1000 };
const PHONE = { width: 390, height: 844 };

let consoleMessages: string[] = [];

test.beforeEach(async ({ page, request }) => {
  consoleMessages = [];
  page.on("console", (msg) => {
    if (msg.type() === "error" || msg.type() === "warning") {
      consoleMessages.push(`[${msg.type()}] ${msg.text()}`);
    }
  });
  for (const r of ["program-reset", "settings-reset", "presentations-reset", "dabing-reset", "live-reset"]) {
    await request.post(`/__mock/${r}`);
  }
});

test.afterEach(async ({ page, request }) => {
  await page.unrouteAll({ behavior: "ignoreErrors" });
  for (const r of ["program-reset", "settings-reset", "presentations-reset"]) {
    await request.post(`/__mock/${r}`);
  }
  const real = consoleMessages.filter((m) => !ALLOWED_CONSOLE.some((r) => r.test(m)));
  expect(real).toEqual([]);
});

const bar = (page: Page) => page.getByTestId("program-control");
const cut = (page: Page, id: number) => bar(page).locator(`[data-testid="program-cut"][data-playlist-id="${id}"]`);
const background = (b: Locator) => b.evaluate((el) => getComputedStyle(el).backgroundColor);
const lastCut = async (page: Page) => (await (await page.request.get("/__mock/program-last-cut")).json()).body;

/** Serve the size of a real node: 11 playlists, 3 presentations and
 *  the share, `source` on program. */
async function realNode(page: Page, source: () => number) {
  const music = ["Dabing", "yt90s", "ytfast", "ytkids", "ytlive", "ytpresence", "ytslow", "ytvianoce", "ytwarmup"];
  const names = [...music, "ytworship", "ytyouth"];
  const presentations = ["Krst detí", "Mládež piatok", "vianocny koncert"];
  await page.route("**/api/v1/playlists", async (route) => {
    const response = await route.fetch();
    const like = (await response.json())[0];
    const json = [
      ...names.map((name, i) => ({ ...like, id: i + 1, name })),
      ...presentations.map((name, i) => ({ ...like, id: 901 + i, name, kind: "presentation" })),
    ];
    await route.fulfill({ response, json });
  });
  await page.route("**/api/v1/program", async (route) => {
    const response = await route.fetch();
    const body = await response.json();
    const share = { ...body.share, connected: true, sharer: "Chrome" };
    await route.fulfill({ response, json: { ...body, source: source(), cut_refused: [], share } });
  });
}

/** `b` is whole inside the sources' visible part. */
async function inRow(page: Page, b: Locator): Promise<boolean> {
  const row = (await page.getByTestId("program-scroll").boundingBox())!;
  const box = (await b.boundingBox())!;
  return (
    box.x >= row.x - 1 &&
    box.x + box.width <= row.x + row.width + 1 &&
    box.y >= row.y - 1 &&
    box.y + box.height <= row.y + row.height + 1
  );
}

for (const size of [DESKTOP, PHONE]) {
  const at = `${size.width}x${size.height}`;
  test.describe(at, () => {
    test.use({ viewport: size, hasTouch: size === PHONE, isMobile: size === PHONE });

    test(`one bar on every page, never moved or mounted anew, with its warning`, async ({ page }) => {
      await page.goto("/");
      await expect(page.getByTestId("program-source")).toHaveText("Worship", { timeout: 10000 });
      const place = await bar(page).boundingBox();
      expect(place!.y).toBe(0);
      await bar(page).evaluate((el) => ((el as any).sameNode = true));

      // The warning: an amber border (red is "on program") and what a click does.
      const border = await bar(page).evaluate((el) => {
        const s = getComputedStyle(el);
        return ["Top", "Right", "Bottom", "Left"].map((e) => [s[`border${e}Color` as any], s[`border${e}Width` as any]]);
      });
      expect(border).toEqual(Array(4).fill([AMBER, "2px"]));
      const warning = page.getByTestId("program-warning");
      await expect(warning).toHaveText("⚠ Klik hneď prepína program");
      expect(await warning.evaluate((el) => el.scrollWidth - el.clientWidth), "read whole").toBeLessThanOrEqual(0);

      const check = async (path: string) => {
        await expect(page).toHaveURL(new RegExp(`${path}$`));
        await expect(bar(page)).toHaveCount(1);
        expect(await bar(page).evaluate((el) => (el as any).sameNode === true), `${path}: the same bar`).toBe(true);
        expect(await bar(page).boundingBox(), `${path}: at the same place`).toEqual(place);
        await expect(cut(page, -2)).toBeInViewport({ ratio: 1 });
        const side = await page.evaluate(
          () => document.documentElement.scrollWidth - document.documentElement.clientWidth,
        );
        expect(side, `${path}: no side scroll`).toBeLessThanOrEqual(0);
        const bottom = await page.evaluate(() => {
          scrollTo(0, document.documentElement.scrollHeight);
          return document.querySelector('[data-testid="program-control"]')!.getBoundingClientRect().top;
        });
        expect(bottom, `${path}: in reach at the end of the page`).toBe(0);
        await page.evaluate(() => scrollTo(0, 0));
      };
      await page.getByTestId("program-share-link").click();
      await expect(page.getByTestId("share-page")).toBeVisible();
      await check("/zdielat");
      const pages: [string, string, boolean][] = [
        ["nav-live", "/live", false],
        ["nav-presentations", "/prezentacie", false],
        ["nav-lyrics", "/lyrics", true],
        ["nav-dabing", "/dabing", true],
        ["nav-status", "/stav", true],
        ["nav-settings", "/settings", true],
        ["nav-dashboard", "/", false],
      ];
      for (const [nav, path, more] of pages) {
        if (size === PHONE && more) await page.getByTestId("nav-more").click();
        await page.getByTestId(nav).click();
        await check(path);
      }
      if (size === PHONE) {
        await page.getByTestId("nav-block").click();
        await check("/blok");
      } else {
        await page.goto("/blok");
        await expect(bar(page)).toBeVisible();
      }
    });

    test(`from /prezentacie to program, to Blank and to a playlist; red only on program`, async ({ page }) => {
      await page.goto("/prezentacie");
      await expect(page.getByTestId("program-source")).toHaveText("Worship", { timeout: 10000 });
      await page.getByTestId("presentation-new-name").fill("vianocny koncert");
      await page.getByTestId("presentation-create").click();
      const own = page.getByTestId("presentation-to-program");
      const id = Number(await own.getAttribute("data-playlist-id"));
      const inBar = cut(page, id);
      await expect(own).toHaveText("Na program");
      expect(await background(own), "not on program: not red").not.toBe(RED);
      expect(await background(inBar)).not.toBe(RED);
      expect(await background(cut(page, 1)), "what is on program").toBe(RED);

      // One click, no question. The presentation plays nothing: on program is
      // the program's own fact, not the player's.
      await own.click();
      await expect(page.getByTestId("program-source")).toHaveText("vianocny koncert");
      expect(await lastCut(page)).toEqual({ source: id });
      await expect(own).toHaveText("● Na programe");
      await expect(own).toHaveAttribute("aria-pressed", "true");
      expect(await background(own)).toBe(RED);
      expect(await background(inBar)).toBe(RED);
      expect(await background(cut(page, 1))).not.toBe(RED);

      await cut(page, -2).click();
      await expect(page.getByTestId("program-source")).toHaveText("Blank");
      expect(await lastCut(page)).toEqual({ source: -2 });
      await expect(own).toHaveText("Na program");
      expect(await background(own)).not.toBe(RED);
      expect(await background(cut(page, -2))).toBe(RED);
      // Nothing on the page still says that the presentation is on program.
      await expect(page.locator("main.content")).not.toContainText("na programe", { ignoreCase: true });

      await cut(page, 1).click();
      await expect(page.getByTestId("program-source")).toHaveText("Worship");
      expect(await lastCut(page)).toEqual({ source: 1 });
      expect(await background(cut(page, 1))).toBe(RED);
      expect(await background(cut(page, -2))).not.toBe(RED);
    });
  });
}

test("desktop: 16 sources in two rows, and no button changes its place when the program is cut", async ({ page }) => {
  let source = 7;
  await realNode(page, () => source);
  await page.setViewportSize(DESKTOP);
  await page.goto("/settings");
  await expect(page.getByTestId("program-source")).toHaveText("ytslow", { timeout: 10000 });
  const cuts = bar(page).getByTestId("program-cut");
  await expect(cuts).toHaveCount(16);
  // It was 192 px on the Program page alone.
  expect((await bar(page).boundingBox())!.height).toBeLessThanOrEqual(82);
  const places = () => cuts.evaluateAll((all) => all.map((b) => JSON.stringify(b.getBoundingClientRect())));
  const before = await places();
  for (let i = 0; i < 15; i++) {
    expect(await inRow(page, cuts.nth(i)), `source ${i} is in view`).toBe(true);
    expect((await cuts.nth(i).boundingBox())!.height).toBeGreaterThanOrEqual(30);
  }
  source = 903;
  await expect(page.getByTestId("program-source")).toHaveText("vianocny koncert");
  expect(await background(cut(page, 903))).toBe(RED);
  expect(await places()).toEqual(before);
});

// CI run 53065961290: a PC whose font is wider than the developer's got a
// third row with the sound icons (#450). 1 px a letter is about 12 %.
test("desktop: 16 sources stay in two rows with a wider font", async ({ page }) => {
  await realNode(page, () => 7);
  await page.setViewportSize(DESKTOP);
  await page.goto("/");
  await expect(page.getByTestId("program-source")).toHaveText("ytslow", { timeout: 10000 });
  await expect(bar(page).getByTestId("program-cut")).toHaveCount(16);
  await page.addStyleTag({ content: ".program-scroll * { letter-spacing: 1px }" });
  expect((await bar(page).boundingBox())!.height).toBeLessThanOrEqual(82);
});

test("the bar reserves its height before the sources are known", async ({ page }) => {
  await realNode(page, () => 7);
  let release = () => {};
  const held = new Promise<void>((r) => (release = r));
  await page.route("**/api/v1/playlists", async (route) => {
    await held;
    await route.fallback();
  });
  await page.setViewportSize(DESKTOP);
  await page.goto("/");
  await expect(page.getByTestId("program-source")).toHaveText("#7", { timeout: 10000 });
  const before = await bar(page).boundingBox();
  release();
  await expect(page.getByTestId("program-source")).toHaveText("ytslow");
  expect(await bar(page).boundingBox()).toEqual(before);
});

test.describe("phone, by touch", () => {
  test.use({ viewport: PHONE, hasTouch: true, isMobile: true });

  const left = (page: Page) => page.getByTestId("program-scroll").evaluate((el) => el.scrollLeft);

  test("one row that opens on the source on program; a swipe shows the rest and cuts nothing", async ({ page }) => {
    const posts: string[] = [];
    page.on("request", (r) => r.method() === "POST" && r.url().includes("/program/") && posts.push(r.url()));
    await realNode(page, () => 7);
    await page.goto("/");
    await expect(page.getByTestId("program-source")).toHaveText("ytslow", { timeout: 10000 });
    const box = (await bar(page).boundingBox())!;
    // It was 350 px on the Program page alone.
    expect(box.height).toBeLessThanOrEqual(84);
    await expect.poll(() => inRow(page, cut(page, 7))).toBe(true);
    const opened = await left(page);
    expect(opened).toBeGreaterThan(0);
    for (const b of await bar(page).getByTestId("program-cut").all()) {
      expect((await b.boundingBox())!.height, "a finger's target").toBeGreaterThanOrEqual(44);
    }

    const cdp = await page.context().newCDPSession(page);
    const swipe = async (dx: number, dy: number) => {
      const row = (await page.getByTestId("program-scroll").boundingBox())!;
      const at = (part: number) => [{ x: row.x + row.width / 2 + dx * part, y: row.y + row.height / 2 + dy * part }];
      await cdp.send("Input.dispatchTouchEvent", { type: "touchStart", touchPoints: at(0) });
      for (let i = 1; i <= 10; i++) {
        await cdp.send("Input.dispatchTouchEvent", { type: "touchMove", touchPoints: at(i / 10) });
      }
      await cdp.send("Input.dispatchTouchEvent", { type: "touchEnd", touchPoints: [] });
      await page.waitForTimeout(100);
    };
    // The page scrolled back by a swipe that starts on a cut button.
    const from = await page.evaluate(() => (scrollTo(0, 400), scrollY));
    expect(from).toBeGreaterThan(200);
    await swipe(0, 200);
    expect(await page.evaluate(() => scrollY), "the page scrolled").toBeLessThan(from - 50);
    // Sideways, to the last source.
    for (let i = 0; i < 20 && !(await inRow(page, cut(page, -3))); i++) await swipe(-140, 0);
    expect(await inRow(page, cut(page, -3)), "the last source is reached").toBe(true);
    expect(posts, "a swipe is no click").toEqual([]);
    await expect(cut(page, -2), "Blank stays in reach").toBeInViewport({ ratio: 1 });

    // Another page: the source on program is in view again.
    await page.getByTestId("nav-live").tap();
    await expect.poll(() => inRow(page, cut(page, 7))).toBe(true);

    // A tap cuts at once.
    await page.unroute("**/api/v1/program");
    await cut(page, -2).tap();
    await expect.poll(() => lastCut(page)).toEqual({ source: -2 });
  });

  test("the row never moves by itself on a cut, nor under a finger", async ({ page }) => {
    let source = 7;
    await realNode(page, () => source);
    await page.goto("/settings");
    await expect(page.getByTestId("program-source")).toHaveText("ytslow", { timeout: 10000 });
    await expect.poll(() => inRow(page, cut(page, 7))).toBe(true);
    const opened = await left(page);

    // Cut elsewhere (Companion) to a source out of view.
    source = 1;
    await expect(page.getByTestId("program-source")).toHaveText("Dabing");
    await page.waitForTimeout(300);
    expect(await left(page)).toBe(opened);

    // A finger on the row while another page opens: it stays.
    const row = (await page.getByTestId("program-scroll").boundingBox())!;
    const cdp = await page.context().newCDPSession(page);
    const point = { x: row.x + 100, y: row.y + 20 };
    await cdp.send("Input.dispatchTouchEvent", { type: "touchStart", touchPoints: [point] });
    await page.getByTestId("nav-live").evaluate((el) => (el as HTMLElement).click());
    await expect(page).toHaveURL(/\/live$/);
    await page.waitForTimeout(300);
    expect(await left(page)).toBe(opened);
    await cdp.send("Input.dispatchTouchEvent", { type: "touchCancel", touchPoints: [] });

    // Lifted: the next page opens on the source on program.
    await page.getByTestId("nav-dashboard").tap();
    await expect.poll(() => inRow(page, cut(page, 1))).toBe(true);
  });
});

test("one poll of the program serves every page", async ({ page }) => {
  test.setTimeout(60_000);
  let polls = 0;
  page.on("request", (r) => {
    if (r.method() === "GET" && r.url().endsWith("/api/v1/program")) polls++;
  });
  // The pages that polled it themselves: a second poller every 2 s makes 12.
  for (const path of ["/", "/zdielat", "/settings#outputs"]) {
    await page.goto(path);
    await expect(page.getByTestId("program-source")).toHaveText("Worship", { timeout: 10000 });
    polls = 0;
    await page.waitForTimeout(8000);
    expect(polls, `${path}: one a second`).toBeLessThanOrEqual(10);
    expect(polls, `${path}: it runs`).toBeGreaterThanOrEqual(4);
  }
});

test("a program nobody can read is not claimed, and still cuts", async ({ page }) => {
  await page.goto("/prezentacie");
  await expect(page.getByTestId("program-source")).toHaveText("Worship", { timeout: 10000 });
  await page.route("**/api/v1/program", (route) => route.abort());
  await expect(page.getByTestId("program-source")).toHaveText("…", { timeout: 8000 });
  await expect(page.locator(".cut-on")).toHaveCount(0);
  await cut(page, -2).click();
  await expect.poll(() => lastCut(page)).toEqual({ source: -2 });
  await page.unroute("**/api/v1/program");
  await expect(page.getByTestId("program-source")).toHaveText("Blank");
  consoleMessages = consoleMessages.filter((m) => !/Failed to load resource.*ERR_FAILED/.test(m));
});

test("an answer that never comes does not stop the poll", async ({ page }) => {
  await page.goto("/");
  await expect(page.getByTestId("program-source")).toHaveText("Worship", { timeout: 10000 });
  const hung = new Promise<void>((done) => {
    page.route("**/api/v1/program", () => done(), { times: 1 });
  });
  await hung;
  await page.request.post("/api/v1/program/cut", { data: { source: 2 } });
  await expect(page.getByTestId("program-source")).toHaveText("Background", { timeout: 8000 });
});

test("after a click the keyboard does not cut again", async ({ page }) => {
  const cuts: unknown[] = [];
  page.on("request", (r) => r.url().endsWith("/program/cut") && cuts.push(r.postDataJSON()));
  await page.goto("/");
  await expect(page.getByTestId("program-source")).toHaveText("Worship", { timeout: 10000 });
  await cut(page, 2).click();
  await expect(page.getByTestId("program-source")).toHaveText("Background");
  await page.keyboard.press("Space");
  await page.keyboard.press("Enter");
  // On purpose, by keyboard: a held Enter is one cut.
  await cut(page, 1).focus();
  await page.keyboard.down("Enter");
  await page.keyboard.down("Enter");
  await page.keyboard.down("Enter");
  await page.keyboard.up("Enter");
  await expect(page.getByTestId("program-source")).toHaveText("Worship");
  expect(cuts).toEqual([{ source: 2 }, { source: 1 }]);
});

test("a presentation made in another browser is offered: on program, and when a page is opened", async ({ page }) => {
  await page.goto("/");
  await expect(page.getByTestId("program-source")).toHaveText("Worship", { timeout: 10000 });
  const make = async (name: string) =>
    (await (await page.request.post("/api/v1/presentations", { data: { name } })).json()).id as number;
  const first = await make("Z notebooku");
  await page.request.post("/api/v1/program/cut", { data: { source: first } });
  await expect(page.getByTestId("program-source")).toHaveText("Z notebooku");
  await expect(cut(page, first)).toHaveAttribute("aria-pressed", "true");
  const second = await make("Druhá");
  await page.getByTestId("nav-live").click();
  await expect(cut(page, second)).toHaveText("Druhá");
});

test("the browser's Back returns from /zdielat to the Program page", async ({ page }) => {
  await page.goto("/");
  await page.getByTestId("program-share-link").click();
  await expect(page.getByTestId("share-page")).toBeVisible();
  await page.goBack();
  await expect(page.getByTestId("page-title")).toHaveText("Program");
  await expect(page.getByTestId("share-page")).toHaveCount(0);
});

test("a narrow window with a mouse: every source without a swipe", async ({ page }) => {
  await realNode(page, () => 7);
  await page.setViewportSize({ width: 800, height: 900 });
  await page.goto("/");
  await expect(page.getByTestId("program-source")).toHaveText("ytslow", { timeout: 10000 });
  const cuts = bar(page).getByTestId("program-cut");
  await expect(cuts).toHaveCount(16);
  for (let i = 0; i < 15; i++) expect(await inRow(page, cuts.nth(i)), `source ${i} is in view`).toBe(true);
  expect((await bar(page).boundingBox())!.height).toBeLessThanOrEqual(141);
});

test("with real scrollbars a long page does not move the cut buttons", async ({ playwright, baseURL }) => {
  const browser = await playwright.chromium.launch({ ignoreDefaultArgs: ["--hide-scrollbars"] });
  try {
    // Tall enough for the whole share page: the test starts without a scrollbar.
    const page = await browser.newPage({ baseURL, viewport: { ...DESKTOP, height: 1400 } });
    await page.goto("/zdielat");
    await expect(page.getByTestId("program-source")).toHaveText("Worship", { timeout: 10000 });
    const long = () => page.evaluate(() => document.documentElement.scrollHeight > innerHeight);
    expect(await long()).toBe(false);
    const before = await cut(page, -2).boundingBox();
    await page.getByTestId("nav-dashboard").click();
    await expect.poll(long).toBe(true);
    expect(await cut(page, -2).boundingBox()).toEqual(before);
  } finally {
    await browser.close();
  }
});

test("an answer asked for before the cut never brings the old source back", async ({ page }) => {
  await page.goto("/prezentacie");
  await expect(page.getByTestId("program-source")).toHaveText("Worship", { timeout: 10000 });
  // Hold the next poll's answer (Worship) until the cut is answered.
  let release = () => {};
  const cutDone = new Promise<void>((r) => (release = r));
  let held = () => {};
  const holding = new Promise<void>((r) => (held = r));
  await page.route(
    "**/api/v1/program",
    async (route) => {
      const response = await route.fetch();
      held();
      await cutDone;
      await route.fulfill({ response });
    },
    { times: 1 },
  );
  await holding;
  await page.evaluate(() => {
    const el = document.querySelector('[data-testid="program-source"]')!;
    const seen: string[] = ((window as any).seen = []);
    new MutationObserver(() => seen.push(el.textContent ?? "")).observe(el, {
      subtree: true,
      childList: true,
      characterData: true,
    });
  });
  await cut(page, -2).click();
  await expect(page.getByTestId("program-source")).toHaveText("Blank");
  release();
  // The late answer, and the poll after it.
  await page.waitForResponse((r) => r.url().endsWith("/api/v1/program"));
  await page.waitForResponse((r) => r.url().endsWith("/api/v1/program"));
  expect(await page.evaluate(() => (window as any).seen)).toEqual(["Blank"]);
});

test("a refused cut is said under the bar, moves nothing, and goes away", async ({ page, request }) => {
  await request.post("/__mock/fixture", { data: { mode: "refusals" } });
  await request.post("/__mock/program-refusals-hidden", { data: { hidden: true } });
  try {
    await page.goto("/lyrics");
    await expect(page.getByTestId("program-source")).toHaveText("Worship", { timeout: 10000 });
    const main = page.locator("main.content");
    const before = [await bar(page).boundingBox(), (await main.boundingBox())!.y];
    await cut(page, 30).click();
    const error = page.getByTestId("program-error");
    await expect(error).toContainText("Strih odmietnutý:");
    await expect(error).toBeInViewport({ ratio: 1 });
    expect([await bar(page).boundingBox(), (await main.boundingBox())!.y]).toEqual(before);
    await expect(error).toBeHidden({ timeout: 12000 });
  } finally {
    await request.post("/__mock/fixture", { data: { mode: "default" } });
  }
  // The refusal is the point of the test, not a bug.
  consoleMessages = consoleMessages.filter((m) => !/Failed to load resource.*409/.test(m));
});
