import { test, expect, type APIRequestContext, type Page } from "@playwright/test";
import { openCategory } from "./settings-save";

// #289 step 4: Nastavenia "Zvukové výstupy" — an output's "Oneskorenie (ms)"
// counts from the picture's stamp to the sound leaving the device, takes
// fractions, and says when it is shorter than the output can play. A card's
// entry from before the change says its number still counts the old way until
// the operator types one. #334: a Dante output's own latency, optional. Zero
// console errors is each test's last assertion.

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

// Wait until the LOADED settings are in the page (`sp-ui-frontend.md`).
async function openSettings(page: Page) {
  await page.goto("/");
  await page.locator('[data-testid="nav-settings"]').click();
  await openCategory(page, "outputs");
  await expect(page.locator('[data-testid="settings-audio-outputs"]')).toBeVisible({ timeout: 10000 });
  await expect(page.locator('[data-testid="settings-gemini-model"]')).toHaveValue("gemini-2.5-flash", {
    timeout: 10000,
  });
}

function settingsPatches(page: Page): Record<string, unknown>[] {
  const bodies: Record<string, unknown>[] = [];
  page.on("request", (req) => {
    if (req.method() === "PATCH" && /\/api\/v1\/settings$/.test(req.url())) {
      bodies.push(req.postDataJSON());
    }
  });
  return bodies;
}

async function saveOutputs(page: Page) {
  await page.locator('[data-testid="audio-outputs-save"]').click();
  await expect(page.locator('[data-testid="audio-outputs-message"]')).toHaveText("Uložené");
}

test.beforeEach(async ({ page, request }) => {
  consoleMessages = [];
  page.on("console", (msg) => {
    if (msg.type() === "error" || msg.type() === "warning") {
      consoleMessages.push(`[${msg.type()}] ${msg.text()}`);
    }
  });
  await request.post("/__mock/settings-reset");
});

test.afterEach(async ({ request }) => {
  await request.post("/__mock/settings-reset");
});

const ROW = '[data-testid="audio-output-row"]';
const DELAY = '[data-testid="audio-output-delay"]';
const NOTE = '[data-testid="audio-output-delay-note"]';
const DANTE_LATENCY = '[data-testid="audio-output-dante-latency"]';
const MESSAGE = '[data-testid="audio-outputs-message"]';
const OLD_NUMBER = /číslo platí ešte po starom/;

const vban = (over: object) => ({
  id: "out-1",
  name: "lv1",
  type: "vban",
  rate: 48000,
  vban: { host: "lv1.lan", port: 6980 },
  ...over,
});
const dante = (over: object) => ({
  id: "out-4",
  name: "Dante",
  type: "dante",
  dante: { device: "songplayer-snv", ip: "10.77.9.210" },
  ...over,
});

async function seed(request: APIRequestContext, list: object[]) {
  const seeded = await request.patch("/api/v1/settings", { data: { audio_outputs_stamp: JSON.stringify(list) } });
  expect(seeded.status()).toBe(204);
}

function sent(patches: Record<string, unknown>[]) {
  return JSON.parse(patches[patches.length - 1]["audio_outputs_stamp"] as string);
}

test("a delay takes fractions, is saved as typed and is what the output plays at (#289)", async ({ page, request }) => {
  await seed(request, [vban({ delay_ms: 66.667 })]);
  const patches = settingsPatches(page);
  await openSettings(page);
  const row = page.locator(ROW);
  await expect(row.locator(DELAY)).toHaveValue("66.667");
  await expect(page.locator(`label:has(${DELAY})`)).toHaveAttribute("title", /Čas od značky obrazu/);
  await expect(page.locator('[data-testid="settings-audio-low-latency"]')).toHaveCount(0);
  await row.locator(DELAY).fill("");
  await row.locator(DELAY).pressSequentially("84.312");
  await expect(row.locator(DELAY)).toHaveValue("84.312");
  await saveOutputs(page);
  expect(sent(patches)[0].delay_ms).toBe(84.312);
  const program = await (await request.get("/api/v1/program")).json();
  expect(program.outputs[0].latency_ms).toBe(84.312);
  expect(program.audio_low_latency).toBeUndefined();
  await expect(row.locator('[data-testid="audio-output-state"]')).toHaveText("beží · oneskorenie 84 ms", {
    timeout: 10000,
  });
  await expect(row.locator(NOTE)).toBeHidden();
  await row.locator(DELAY).fill("2500.5");
  await page.locator('[data-testid="audio-outputs-save"]').click();
  await expect(page.locator(MESSAGE)).toHaveText(
    "Výstup 1 (out-1): pole „oneskorenie“ musí byť číslo od 0 do 2500 ms",
  );
  expect(patches).toHaveLength(1);
  expect(realConsoleErrors()).toEqual([]);
});

test("the keys of an older version are refused with what to do (#289)", async ({ request }) => {
  await seed(request, [vban({ delay_ms: 66.667 })]);
  for (const [key, value] of [
    ["audio_outputs", "[]"],
    ["audio_low_latency", "true"],
  ]) {
    const old = await request.patch("/api/v1/settings", { data: { [key]: value } });
    expect(old.status()).toBe(400);
    expect(await old.text()).toContain(`${key} is kept as it was for older versions of SongPlayer`);
  }
  const stored = await (await request.get("/api/v1/settings")).json();
  expect(JSON.parse(stored.audio_outputs_stamp)[0].delay_ms).toBe(66.667);
});

test("a delay shorter than the output can play is named, and it plays at the least one (#289)", async ({
  page,
  request,
}) => {
  await seed(request, [vban({ delay_ms: 3 })]);
  await openSettings(page);
  const row = page.locator(ROW);
  await expect(row.locator(NOTE)).toHaveText(
    "nastavené oneskorenie 3 ms je kratšie, než tento výstup dokáže — hrá s 15 ms",
    { timeout: 10000 },
  );
  await expect(row.locator('[data-testid="audio-output-state"]')).toHaveText("beží · oneskorenie 15 ms");
  await row.locator(DELAY).fill("15");
  await expect(row.locator(NOTE)).toBeHidden();
  expect(realConsoleErrors()).toEqual([]);
});

test("an old card's number says so, survives a save untouched, and a typed one counts the new way (#289)", async ({
  page,
  request,
}) => {
  await seed(request, [dante({ enabled: false, delay_ms: 0, hand_off_delay: true })]);
  const patches = settingsPatches(page);
  await openSettings(page);
  const row = page.locator(ROW);
  await expect(row.locator(NOTE)).toHaveText(OLD_NUMBER);
  // Until then a new latency would move the sound: the number adds to it.
  await expect(row.locator(DANTE_LATENCY)).toBeDisabled();
  await expect(page.locator(`label:has(${DANTE_LATENCY})`)).toHaveAttribute("title", /sa dá zmeniť, až keď/);
  await row.locator('[data-testid="audio-output-name"]').fill("FOH");
  await saveOutputs(page);
  expect(sent(patches)[0]).toMatchObject({ name: "FOH", delay_ms: 0, hand_off_delay: true });
  await row.locator(DELAY).fill("90");
  await expect(row.locator(NOTE)).toBeHidden();
  await expect(row.locator(DANTE_LATENCY)).toBeEnabled();
  await saveOutputs(page);
  expect(sent(patches)[0].delay_ms).toBe(90);
  expect(sent(patches)[0]).not.toHaveProperty("hand_off_delay");
  expect(realConsoleErrors()).toEqual([]);
});

test("a Dante output's own latency is optional, 6 to 100 ms (#334)", async ({ page, request }) => {
  await seed(request, [dante({})]);
  const patches = settingsPatches(page);
  await openSettings(page);
  const row = page.locator(ROW);
  await expect(row.locator(DANTE_LATENCY)).toHaveValue("");
  await expect(page.locator(`label:has(${DANTE_LATENCY})`)).toHaveAttribute(
    "title",
    /zvuk posunie len vtedy, keď oneskorenie prestane stačiť/,
  );
  await row.locator(DANTE_LATENCY).fill("3");
  await page.locator('[data-testid="audio-outputs-save"]').click();
  await expect(page.locator(MESSAGE)).toHaveText(
    "Výstup 1 (out-4): pole „latencia Dante“ musí byť celé číslo od 6 do 100 ms",
  );
  await row.locator(DANTE_LATENCY).fill("7.5");
  await page.locator('[data-testid="audio-outputs-save"]').click();
  await expect(page.locator(MESSAGE)).toHaveText("Výstup 1 (out-4): pole „latencia Dante“ nie je celé číslo");
  expect(patches).toHaveLength(0);
  await row.locator(DANTE_LATENCY).fill("25");
  await saveOutputs(page);
  expect(sent(patches)[0].dante.latency_ms).toBe(25);
  await page.reload();
  await expect(page.locator(DANTE_LATENCY)).toHaveValue("25");
  await page.locator(DANTE_LATENCY).fill("");
  await saveOutputs(page);
  expect(sent(patches)[0].dante).not.toHaveProperty("latency_ms");
  expect(realConsoleErrors()).toEqual([]);
});
