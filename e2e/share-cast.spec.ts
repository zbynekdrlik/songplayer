import { test, expect, Page } from "@playwright/test";

// #429 / #364: the Win+K / Android block of `/zdielat`: one switch, saved when
// it is changed; the page then says how to cast, or that the receiver waits
// (its technical reason in the tooltip).

const ALLOWED_CONSOLE = [/favicon/, /wasm.*instantiate/, /module specifier/, /integrity.*attribute.*ignored/];

function collectConsole(page: Page): string[] {
  const messages: string[] = [];
  page.on("console", (msg) => {
    if (msg.type() === "error" || msg.type() === "warning") {
      messages.push(`[${msg.type()}] ${msg.text()}`);
    }
  });
  return messages;
}

const clean = (messages: string[]) => messages.filter((m) => !ALLOWED_CONSOLE.some((r) => r.test(m)));

test.beforeEach(async ({ request }) => {
  await request.post("/__mock/settings-reset");
});

test.afterEach(async ({ request }) => {
  await request.post("/__mock/settings-reset");
});

test("the switch is saved at once and the page says how to cast", async ({ page, request }) => {
  const messages = collectConsole(page);
  await page.goto("/zdielat");
  const line = page.getByTestId("share-cast-status");
  await expect(line).toHaveText("Príjem je vypnutý.");
  const box = page.getByTestId("share-cast-enabled");
  await expect(box).toBeEnabled();

  await box.check();
  await expect(page.getByTestId("share-cast-message")).toHaveText("Uložené.");
  expect((await (await request.get("/api/v1/settings")).json()).cast_enabled).toBe("true");
  await expect(line).toHaveText(
    "Windows: klávesy Win + K → „SongPlayer“. Android: Prenášať obrazovku → „SongPlayer“.",
  );

  await page.reload();
  await expect(box).toBeChecked();
  await box.uncheck();
  await expect(line).toHaveText("Príjem je vypnutý.");
  expect((await (await request.get("/api/v1/settings")).json()).cast_enabled).toBe("false");
  expect(clean(messages)).toEqual([]);
});

test("a receiver that waits says so, with its reason in the tooltip", async ({ page, request }) => {
  const messages = collectConsole(page);
  const why = "Miracast is not available: the Wi-Fi card is off";
  await request.patch("/api/v1/settings", { data: { cast_enabled: "true" } });
  await request.post("/__mock/cast-waiting", { data: { reason: why } });
  await page.goto("/zdielat");
  const line = page.getByTestId("share-cast-status");
  await expect(line).toHaveText("Príjem čaká na nové spustenie (dôvod v bublinovej nápovede).");
  await expect(line).toHaveAttribute("title", why);
  expect(clean(messages)).toEqual([]);
});
