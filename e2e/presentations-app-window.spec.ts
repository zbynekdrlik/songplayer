import { test, expect, type Page } from "@playwright/test";

// #430: in the app's own window (WebView2 in a Tauri app that runs as
// administrator) `<input type="file">` opens nothing: the owner clicked
// "Pridať súbory" eight times before a service. There the button asks the
// app, which opens the Windows dialog itself. The app's side is stood in for
// by the object Tauri puts into its window (`src-tauri/src/picker.rs`).
// Zero console errors is each test's last assertion.

const ALLOWED_CONSOLE = [/WebSocket connection/, /favicon/, /wasm.*instantiate/, /module specifier/, /integrity.*attribute.*ignored/];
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
});

type Chosen = { name: string; size: number }[] | string;

async function openInApp(page: Page, chosen: Chosen) {
  await page.addInitScript((chosen) => {
    const calls: unknown[] = [];
    Object.assign(window, {
      __calls: calls,
      __TAURI_INTERNALS__: {
        invoke: async (cmd: string, args: { key: number; start: number; len: number }) => {
          calls.push([cmd, args]);
          if (cmd === "pick_files") {
            if (typeof chosen === "string") throw chosen;
            return chosen.map((f, key) => ({ key, ...f }));
          }
          if (cmd === "picked_part") {
            const size = (chosen as { size: number }[])[args.key].size;
            return new Uint8Array(Math.min(args.len, size - args.start)).fill(args.key + 1).buffer;
          }
          throw `unknown command ${cmd}`;
        },
      },
    });
  }, chosen);
  await page.goto("/");
  await page.getByTestId("nav-presentations").click();
  await page.getByTestId("presentation-new-name").fill("V aplikácii");
  await page.getByTestId("presentation-create").click();
  await expect(page.getByTestId("presentation-status")).toHaveText("Prezentácia vytvorená.");
}

function done() {
  expect(consoleMessages.filter((m) => !ALLOWED_CONSOLE.some((r) => r.test(m)))).toEqual([]);
}

test("in the app's window the button asks the app for the files and sends them in order (#430)", async ({ page, request }) => {
  const choosers: unknown[] = [];
  page.on("filechooser", (c) => choosers.push(c));
  // The second one is 1 byte longer than a part: it goes in two.
  await openInApp(page, [{ name: "Prvá.jpg", size: 2000 }, { name: "Druhá.mp4", size: 8 * 1024 * 1024 + 1 }]);
  await page.locator("label.presentation-files").click();
  await expect(page.locator('[data-testid="presentation-item"] [data-testid="presentation-item-title"]')).toHaveText(["Prvá", "Druhá"]);
  const mock = await (await request.get("/__mock/presentations")).json();
  const stored = Object.values(mock.presentations)[0] as { items: { title: string }[] };
  expect(stored.items.map((i) => i.title)).toEqual(["Prvá", "Druhá"]);
  const calls = await page.evaluate(() => (window as unknown as { __calls: unknown[] }).__calls);
  expect(calls).toEqual([
    ["pick_files", {}],
    ["picked_part", { key: 0, start: 0, len: 2000 }],
    ["picked_part", { key: 1, start: 0, len: 8 * 1024 * 1024 }],
    ["picked_part", { key: 1, start: 8 * 1024 * 1024, len: 1 }],
  ]);
  expect(choosers, "the browser's own dialog is not asked for").toEqual([]);
  done();
});

test("a dialog closed without a choice adds nothing, and a failure is told (#430)", async ({ page }) => {
  await openInApp(page, []);
  await page.locator("label.presentation-files").click();
  await expect.poll(() => page.evaluate(() => (window as unknown as { __calls: unknown[] }).__calls.length)).toBe(1);
  await expect(page.getByTestId("presentation-sending")).toHaveCount(0);
  await expect(page.getByTestId("presentation-status")).toHaveText("Prezentácia vytvorená.");
  await page.evaluate(() => {
    (window as unknown as { __TAURI_INTERNALS__: { invoke: unknown } }).__TAURI_INTERNALS__.invoke = async () => {
      throw "okno sa neotvorilo";
    };
  });
  await page.locator("label.presentation-files").click();
  await expect(page.getByTestId("presentation-status")).toHaveText("Súbory sa nedajú vybrať: okno sa neotvorilo");
  done();
});

test("in a browser the button opens the browser's own dialog as before (#430)", async ({ page }) => {
  await page.goto("/");
  await page.getByTestId("nav-presentations").click();
  await page.getByTestId("presentation-new-name").fill("V prehliadači");
  await page.getByTestId("presentation-create").click();
  await expect(page.getByTestId("presentation-status")).toHaveText("Prezentácia vytvorená.");
  const chooser = page.waitForEvent("filechooser");
  await page.locator("label.presentation-files").click();
  await (await chooser).setFiles([{ name: "Tretia.png", mimeType: "image/png", buffer: Buffer.alloc(500, 1) }]);
  await expect(page.locator('[data-testid="presentation-item"] [data-testid="presentation-item-title"]')).toHaveText(["Tretia"]);
  done();
});
