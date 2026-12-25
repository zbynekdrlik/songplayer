import { test, expect, Page } from "@playwright/test";

// #364: the AirPlay block of `/zdielat` — the operator switches the receiver
// on, names it and sets its PIN; the page then says how an iPhone / iPad
// casts (the name and the PIN, read back from `GET /api/v1/program` →
// `share.airplay`, the app's one poll). A value the server would refuse is
// refused in Slovak with nothing sent.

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

function patches(page: Page): Record<string, string>[] {
  const bodies: Record<string, string>[] = [];
  page.on("request", (req) => {
    if (req.method() === "PATCH" && req.url().endsWith("/api/v1/settings")) {
      bodies.push(req.postDataJSON());
    }
  });
  return bodies;
}

test.beforeEach(async ({ request }) => {
  await request.post("/__mock/settings-reset");
});

test.afterEach(async ({ request }) => {
  await request.post("/__mock/settings-reset");
});

test("switching AirPlay on with a name and a PIN tells the phone how to cast", async ({ page, request }) => {
  const messages = collectConsole(page);
  const sent = patches(page);
  await page.goto("/zdielat");
  const block = page.getByTestId("share-airplay");
  await expect(block).toBeVisible();
  await expect(page.getByTestId("share-airplay-status")).toContainText("AirPlay je vypnutý");
  await expect(page.getByTestId("share-airplay-save")).toBeEnabled();

  await page.getByTestId("share-airplay-enabled").check();
  await page.getByTestId("share-airplay-name").fill("Sála SNV");
  await page.getByTestId("share-airplay-pin").fill("0719");
  await page.getByTestId("share-airplay-save").click();

  await expect(page.getByTestId("share-airplay-saved")).toHaveText("Uložené — príjem z telefónov sa o chvíľu prispôsobí.");
  expect(sent).toEqual([{ airplay_enabled: "true", airplay_name: "Sála SNV", airplay_pin: "0719" }]);
  const stored = await (await request.get("/api/v1/settings")).json();
  expect([stored.airplay_enabled, stored.airplay_name, stored.airplay_pin]).toEqual(["true", "Sála SNV", "0719"]);

  // the next poll of the program says how to cast
  await expect(page.getByTestId("share-airplay-status")).toHaveText(
    "Na iPhone / iPade: Ovládacie centrum → Zrkadlenie obrazovky → „Sála SNV“, PIN 0719. " +
      "Telefón musí byť na Wi-Fi sály.",
  );

  // a reload shows the stored values in the fields
  await page.reload();
  await expect(page.getByTestId("share-airplay-name")).toHaveValue("Sála SNV");
  await expect(page.getByTestId("share-airplay-pin")).toHaveValue("0719");
  await expect(page.getByTestId("share-airplay-enabled")).toBeChecked();

  expect(messages.filter((m) => !ALLOWED_CONSOLE.some((r) => r.test(m)))).toEqual([]);
});

test("switched on with no PIN, the receiver's own PIN is shown", async ({ page }) => {
  const messages = collectConsole(page);
  await page.goto("/zdielat");
  await expect(page.getByTestId("share-airplay-save")).toBeEnabled();
  await page.getByTestId("share-airplay-enabled").check();
  await page.getByTestId("share-airplay-save").click();
  await expect(page.getByTestId("share-airplay-status")).toContainText("„SongPlayer“, PIN 4826");
  expect(messages.filter((m) => !ALLOWED_CONSOLE.some((r) => r.test(m)))).toEqual([]);
});

test("a PIN that is not four digits or a name with a quote is refused in Slovak, nothing sent", async ({
  page,
  request,
}) => {
  const messages = collectConsole(page);
  const sent = patches(page);
  await page.goto("/zdielat");
  await expect(page.getByTestId("share-airplay-save")).toBeEnabled();

  await page.getByTestId("share-airplay-pin").fill("12a");
  await page.getByTestId("share-airplay-save").click();
  await expect(page.getByTestId("share-airplay-saved")).toHaveText("PIN: štyri číslice (prázdne = vytvorí sa sám).");

  await page.getByTestId("share-airplay-pin").fill("");
  await page.getByTestId("share-airplay-name").fill('Sála "A"');
  await page.getByTestId("share-airplay-save").click();
  await expect(page.getByTestId("share-airplay-saved")).toHaveText(
    "Názov: 1 až 40 znakov, bez úvodzoviek a spätnej lomky, nie na začiatku „-“.",
  );

  // a round trip through the page before "nothing sent" is read
  await expect(page.getByTestId("share-airplay-status")).toContainText("AirPlay je vypnutý");
  expect(sent).toEqual([]);
  const stored = await (await request.get("/api/v1/settings")).json();
  expect(stored.airplay_pin ?? "").toBe("");
  expect(messages.filter((m) => !ALLOWED_CONSOLE.some((r) => r.test(m)))).toEqual([]);
});

test("the mock refuses what the server refuses", async ({ request }) => {
  for (const [key, value] of [
    ["airplay_enabled", "yes"],
    ["airplay_pin", "123"],
    ["airplay_name", "a\\b"],
    ["airplay_name", "-x"],
  ]) {
    const r = await request.patch("/api/v1/settings", { data: { [key]: value } });
    expect(r.status(), key).toBe(400);
  }
});

test("a second save keeps the PIN the receiver made, so a rename never changes it", async ({ page, request }) => {
  const messages = collectConsole(page);
  const sent = patches(page);
  await page.goto("/zdielat");
  await expect(page.getByTestId("share-airplay-save")).toBeEnabled();
  await page.getByTestId("share-airplay-enabled").check();
  await page.getByTestId("share-airplay-save").click();
  await expect(page.getByTestId("share-airplay-status")).toContainText("PIN 4826");
  // the save read back the PIN it made
  await expect(page.getByTestId("share-airplay-pin")).toHaveValue("4826");
  await page.getByTestId("share-airplay-name").fill("Sála");
  await page.getByTestId("share-airplay-save").click();
  await expect(page.getByTestId("share-airplay-status")).toContainText("„Sála“, PIN 4826");
  expect(sent.length).toBe(2);
  // a rename sends the name alone (#229: only what changed)
  expect(sent[1]).toEqual({ airplay_name: "Sála" });
  expect((await (await request.get("/api/v1/settings")).json()).airplay_pin).toBe("4826");
  expect(messages.filter((m) => !ALLOWED_CONSOLE.some((r) => r.test(m)))).toEqual([]);
});

test("a name that starts like an option is refused in Slovak, nothing sent", async ({ page }) => {
  const sent = patches(page);
  await page.goto("/zdielat");
  await expect(page.getByTestId("share-airplay-save")).toBeEnabled();
  await page.getByTestId("share-airplay-name").fill("-Sála");
  await page.getByTestId("share-airplay-save").click();
  await expect(page.getByTestId("share-airplay-saved")).toHaveText(
    "Názov: 1 až 40 znakov, bez úvodzoviek a spätnej lomky, nie na začiatku „-“.",
  );
  expect(sent).toEqual([]);
});

test("a PIN the operator blanks stays blank while a phone casts", async ({ page, request }) => {
  const messages = collectConsole(page);
  await page.goto("/zdielat");
  await expect(page.getByTestId("share-airplay-save")).toBeEnabled();
  await page.getByTestId("share-airplay-enabled").check();
  await page.getByTestId("share-airplay-save").click();
  // the save read back the PIN it made
  await expect(page.getByTestId("share-airplay-pin")).toHaveValue("4826");
  // a phone casts: the status the page polls changes every second
  await request.post("/__mock/airplay-casting", { data: { on: true } });
  await page.getByTestId("share-airplay-pin").fill("");
  // witness: the page read three changed statuses after the field was blanked
  let polls = 0;
  page.on("response", (r) => {
    if (r.url().endsWith("/api/v1/program") && r.request().method() === "GET") polls += 1;
  });
  await expect.poll(() => polls, { timeout: 10_000 }).toBeGreaterThanOrEqual(3);
  await expect(page.getByTestId("share-airplay-pin")).toHaveValue("");
  expect(messages.filter((m) => !ALLOWED_CONSOLE.some((r) => r.test(m)))).toEqual([]);
});

test("a PIN the operator typed and saved stays blank when blanked, and the next save makes a new one", async ({ page, request }) => {
  const messages = collectConsole(page);
  const sent = patches(page);
  await page.goto("/zdielat");
  await expect(page.getByTestId("share-airplay-save")).toBeEnabled();
  await page.getByTestId("share-airplay-enabled").check();
  await page.getByTestId("share-airplay-pin").fill("1234");
  await page.getByTestId("share-airplay-save").click();
  await expect(page.getByTestId("share-airplay-status")).toContainText("PIN 1234");
  await request.post("/__mock/airplay-casting", { data: { on: true } });
  await page.getByTestId("share-airplay-pin").fill("");
  // witness: the page read three changed statuses after the field was blanked
  let polls = 0;
  page.on("response", (r) => {
    if (r.url().endsWith("/api/v1/program") && r.request().method() === "GET") polls += 1;
  });
  await expect.poll(() => polls, { timeout: 10_000 }).toBeGreaterThanOrEqual(3);
  await expect(page.getByTestId("share-airplay-pin")).toHaveValue("");
  // the blank saved: the PATCH makes a new PIN and the save reads it back
  await page.getByTestId("share-airplay-save").click();
  await expect(page.getByTestId("share-airplay-pin")).toHaveValue("4826");
  expect(sent.map((b) => b.airplay_pin)).toEqual(["1234", ""]);
  expect((await (await request.get("/api/v1/settings")).json()).airplay_pin).toBe("4826");
  expect(messages.filter((m) => !ALLOWED_CONSOLE.some((r) => r.test(m)))).toEqual([]);
});

test("a blank PIN saved with AirPlay on reads back the PIN the save made", async ({ page, request }) => {
  const messages = collectConsole(page);
  await page.goto("/zdielat");
  await expect(page.getByTestId("share-airplay-save")).toBeEnabled();
  await page.getByTestId("share-airplay-enabled").check();
  await page.getByTestId("share-airplay-save").click();
  await expect(page.getByTestId("share-airplay-saved")).toHaveText("Uložené — príjem z telefónov sa o chvíľu prispôsobí.");
  await expect(page.getByTestId("share-airplay-pin")).toHaveValue("4826");
  expect((await (await request.get("/api/v1/settings")).json()).airplay_pin).toBe("4826");
  expect(messages.filter((m) => !ALLOWED_CONSOLE.some((r) => r.test(m)))).toEqual([]);
});

test("the PIN field is never filled from the status, even after the PIN changed elsewhere", async ({ page, request }) => {
  const messages = collectConsole(page);
  await page.goto("/zdielat");
  await expect(page.getByTestId("share-airplay-save")).toBeEnabled();
  await page.getByTestId("share-airplay-enabled").check();
  await page.getByTestId("share-airplay-pin").fill("1234");
  await page.getByTestId("share-airplay-save").click();
  await expect(page.getByTestId("share-airplay-status")).toContainText("PIN 1234");
  // another tab saves a blank PIN: the server makes a new one
  await request.patch("/api/v1/settings", { data: { airplay_pin: "" } });
  await expect(page.getByTestId("share-airplay-status")).toContainText("PIN 4826");
  await request.post("/__mock/airplay-casting", { data: { on: true } });
  await page.getByTestId("share-airplay-pin").fill("");
  let polls = 0;
  page.on("response", (r) => {
    if (r.url().endsWith("/api/v1/program") && r.request().method() === "GET") polls += 1;
  });
  await expect.poll(() => polls, { timeout: 10_000 }).toBeGreaterThanOrEqual(3);
  await expect(page.getByTestId("share-airplay-pin")).toHaveValue("");
  // saved blank: the save makes the PIN and the field reads it back
  await page.getByTestId("share-airplay-save").click();
  await expect(page.getByTestId("share-airplay-pin")).toHaveValue("4826");
  expect(messages.filter((m) => !ALLOWED_CONSOLE.some((r) => r.test(m)))).toEqual([]);
});

test("a stale tab sends only what the operator changed, and nothing when nothing changed", async ({ page, request }) => {
  const messages = collectConsole(page);
  const sent = patches(page);
  await page.goto("/zdielat");
  await expect(page.getByTestId("share-airplay-save")).toBeEnabled();
  // another tab switches AirPlay on with its own PIN
  await request.patch("/api/v1/settings", { data: { airplay_enabled: "true", airplay_pin: "1111" } });
  // this tab still shows what it loaded (off, no PIN) and renames
  await page.getByTestId("share-airplay-name").fill("Sála");
  await page.getByTestId("share-airplay-save").click();
  await expect(page.getByTestId("share-airplay-saved")).toHaveText("Uložené — príjem z telefónov sa o chvíľu prispôsobí.");
  expect(sent).toEqual([{ airplay_name: "Sála" }]);
  const stored = await (await request.get("/api/v1/settings")).json();
  expect([stored.airplay_enabled, stored.airplay_name, stored.airplay_pin]).toEqual(["true", "Sála", "1111"]);
  // the save read the keys back: the other tab's switch and PIN show
  await expect(page.getByTestId("share-airplay-pin")).toHaveValue("1111");
  await expect(page.getByTestId("share-airplay-enabled")).toBeChecked();
  // nothing changed since: nothing is sent
  await page.getByTestId("share-airplay-save").click();
  await expect(page.getByTestId("share-airplay-saved")).toHaveText("Nič sa nezmenilo — nie je čo uložiť.");
  expect(sent.length).toBe(1);
  expect(messages.filter((m) => !ALLOWED_CONSOLE.some((r) => r.test(m)))).toEqual([]);
});

test("the panel stays busy until the read-back after a save lands", async ({ page, request }) => {
  const messages = collectConsole(page);
  await page.goto("/zdielat");
  const save = page.getByTestId("share-airplay-save");
  await expect(save).toBeEnabled();
  await page.getByTestId("share-airplay-name").fill("Sála");
  await request.post("/__mock/settings-next-get", { data: { delay_ms: 1500 } });
  const readBack = page.waitForRequest(
    (r) => r.url().endsWith("/api/v1/settings") && r.method() === "GET",
  );
  await save.click();
  await readBack;
  await expect(save).toBeDisabled();
  await expect(page.getByTestId("share-airplay-saved")).toHaveText("Ukladám…");
  await expect(page.getByTestId("share-airplay-saved")).toHaveText("Uložené — príjem z telefónov sa o chvíľu prispôsobí.");
  await expect(save).toBeEnabled();
  expect(messages.filter((m) => !ALLOWED_CONSOLE.some((r) => r.test(m)))).toEqual([]);
});

test("a read-back that fails after a save says so and keeps saving off", async ({ page, request }) => {
  const messages = collectConsole(page);
  await page.goto("/zdielat");
  const save = page.getByTestId("share-airplay-save");
  await expect(save).toBeEnabled();
  await page.getByTestId("share-airplay-name").fill("Sála");
  await request.post("/__mock/settings-next-get", { data: { fail: true } });
  await save.click();
  await expect(page.getByTestId("share-airplay-saved")).toHaveText(
    "Uložené, ale nastavenia sa nenačítali — obnovte stránku.",
  );
  await expect(save).toBeDisabled();
  expect((await (await request.get("/api/v1/settings")).json()).airplay_name).toBe("Sála");
  // the deliberate 500 of the read-back is the point of this test
  const unexpected = messages.filter(
    (m) => !ALLOWED_CONSOLE.some((r) => r.test(m)) && !/status of 500/.test(m),
  );
  expect(unexpected).toEqual([]);
});

test("the fields cannot be edited while a save and its read-back run", async ({ page, request }) => {
  const messages = collectConsole(page);
  await page.goto("/zdielat");
  const save = page.getByTestId("share-airplay-save");
  await expect(save).toBeEnabled();
  await page.getByTestId("share-airplay-name").fill("Sála");
  await request.post("/__mock/settings-next-get", { data: { delay_ms: 1500 } });
  const readBack = page.waitForRequest(
    (r) => r.url().endsWith("/api/v1/settings") && r.method() === "GET",
  );
  await save.click();
  await readBack;
  for (const id of ["share-airplay-enabled", "share-airplay-name", "share-airplay-pin"]) {
    await expect(page.getByTestId(id), id).toBeDisabled();
  }
  await expect(page.getByTestId("share-airplay-saved")).toHaveText("Uložené — príjem z telefónov sa o chvíľu prispôsobí.");
  for (const id of ["share-airplay-enabled", "share-airplay-name", "share-airplay-pin"]) {
    await expect(page.getByTestId(id), id).toBeEnabled();
  }
  expect(messages.filter((m) => !ALLOWED_CONSOLE.some((r) => r.test(m)))).toEqual([]);
});

test("the same switch lets Android phones in and shows a guest the steps with the address", async ({ page, request }) => {
  const messages = collectConsole(page);
  await page.goto("/zdielat");
  const line = page.getByTestId("share-android-status");
  const steps = page.getByTestId("share-android-steps").locator("li");
  await expect(line).toHaveText("Telefóny sú vypnuté — zapnite ich vyššie, ak chcete zdieľať z Androidu.");
  await expect(steps).toHaveCount(0);

  await expect(page.getByTestId("share-airplay-save")).toBeEnabled();
  await page.getByTestId("share-airplay-enabled").check();
  await page.getByTestId("share-airplay-pin").fill("0719");
  await page.getByTestId("share-airplay-save").click();

  await expect(line).toHaveText("Telefón musí byť na Wi-Fi sály. Postup na ňom:");
  await expect(steps).toHaveCount(5);
  await expect(steps.nth(2)).toContainText("rtsp://tv:0719@10.77.9.21:8554/tv");

  // on a phone's width the address wraps, the page does not scroll sideways
  await page.setViewportSize({ width: 390, height: 800 });
  const wide = await page.evaluate(() => document.documentElement.scrollWidth - window.innerWidth);
  expect(wide).toBeLessThanOrEqual(0);

  // counters moving under a cast redraw nothing: a marked step stays the node
  await steps.nth(2).evaluate((el) => el.setAttribute("data-kept", "1"));
  await request.post("/__mock/airplay-casting", { data: { on: true } });
  await page.waitForResponse((r) => r.url().endsWith("/api/v1/program"));
  await page.waitForResponse((r) => r.url().endsWith("/api/v1/program"));
  await expect(steps.nth(2)).toHaveAttribute("data-kept", "1");

  expect(messages.filter((m) => !ALLOWED_CONSOLE.some((r) => r.test(m)))).toEqual([]);
});
