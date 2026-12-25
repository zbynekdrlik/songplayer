import { test, expect, type APIRequestContext, type Page } from "@playwright/test";

// #415: what the specs of a web page in the Player's preview share. Zero
// console errors is each test's last assertion.

const ALLOWED_CONSOLE = [
  /WebSocket connection/,
  /favicon/,
  /wasm.*instantiate/,
  /module specifier/,
  /integrity.*attribute.*ignored/,
];

let consoleMessages: string[] = [];
let allowed: RegExp[] = [];

/** In this test the browser itself writes `line`: a request is refused on purpose. */
export const allowConsole = (line: RegExp) => allowed.push(line);

/** Call it once at the top of a spec. */
export function webPageTests() {
  test.beforeEach(async ({ page, request }) => {
    consoleMessages = [];
    allowed = [];
    page.on("console", (msg) => {
      if (msg.type() === "error" || msg.type() === "warning") consoleMessages.push(`[${msg.type()}] ${msg.text()}`);
    });
    page.on("pageerror", (e) => consoleMessages.push(`[pageerror] ${e.message}`));
    await request.post("/__mock/presentations-reset");
    await request.post("/__mock/web-host", { data: { on: true } });
  });

  test.afterEach(async ({ request }) => {
    await request.post("/__mock/presentations-reset");
    expect(consoleMessages.filter((m) => ![...ALLOWED_CONSOLE, ...allowed].some((r) => r.test(m)))).toEqual([]);
  });
}

export type Said = { item: number; type: string; x?: number; y?: number; count?: number; dx?: number; dy?: number; key?: string; text?: string; ask?: number; answer?: unknown };

export const mock = async (request: APIRequestContext): Promise<{ said: Said[]; logouts: number; opens: number; open: number[] }> =>
  (await request.get("/__mock/web-page")).json();

/** Let the mock's pages do `what` (`/__mock/web-page`). */
export const pageDoes = (request: APIRequestContext, what: object) => request.post("/__mock/web-page", { data: what });

export const said = async (request: APIRequestContext, type: string) =>
  (await mock(request)).said.filter((s) => s.type === type);

/** A presentation with two web pages, the strip of 1920×700 first; its id and theirs. */
export async function pages(page: Page, request: APIRequestContext) {
  const made = await (await request.post("/api/v1/presentations", { data: { name: "Konferencia" } })).json();
  const items: number[] = [];
  for (const [title, height] of [["Slido", 700], ["Video", 1080]] as const) {
    const added = await request.post(`/api/v1/presentations/${made.id}/web-pages`, {
      data: { title, page: { url: "https://app.sli.do/event/x", height } },
    });
    items.push((await added.json()).item_id);
  }
  await page.goto("/prezentacie");
  await expect(page.getByTestId("presentation-item")).toHaveCount(2);
  return { id: made.id as number, items };
}

export const tile = (page: Page, n: number) => page.getByTestId("presentation-item").nth(n);

export async function open(page: Page, n: number) {
  await tile(page, n).getByTestId("presentation-item-menu").click();
  await tile(page, n).getByTestId("presentation-item-open").click();
}

/** The colour in the middle of the shown picture. */
export const colour = (page: Page) =>
  page.getByTestId("player-page-picture").evaluate((el) => {
    const small = new OffscreenCanvas(1, 1).getContext("2d", { willReadFrequently: true })!;
    const c = el as HTMLCanvasElement;
    small.drawImage(c, c.width >> 1, c.height >> 1, 1, 1, 0, 0, 1, 1);
    const [r, g] = small.getImageData(0, 0, 1, 1).data;
    return r > 150 && g < 80 ? "red" : g > 150 && r < 80 ? "green" : `${r},${g}`;
  });
