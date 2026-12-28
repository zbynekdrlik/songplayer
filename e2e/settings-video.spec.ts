import { test, expect, type Page } from "@playwright/test";
import { commitSettings, openCategory, submitSettings } from "./settings-save";

// #223 S13: the Nastavenia "Video: sťahovanie a 4K" fieldset — the download
// cap select ("" = Automaticky), the GPU's clocks held while
// video plays (#317, off unless "true") and the in-place 4K upgrade,
// saved by the form's own Save, each ONLY when changed (#229's rule: a tab
// opened before a change elsewhere never sends the old value back). Its
// status line reads GET /api/v1/video-upgrade. A real user opens the
// Settings page, picks, clicks, saves and reloads; the spec asserts the
// visible result AND the PATCH bodies. Zero console errors is each test's
// last assertion.

const ALLOWED_CONSOLE = [
  /WebSocket connection/,
  /favicon/,
  /wasm.*instantiate/,
  /module specifier/,
  /integrity.*attribute.*ignored/,
];

const VIDEO_KEYS = [
  "max_resolution",
  "gpu_clocks_hold",
  "video_upgrade_enabled",
];

let consoleMessages: string[] = [];

function realConsoleErrors(): string[] {
  return consoleMessages.filter((m) => !ALLOWED_CONSOLE.some((r) => r.test(m)));
}

// Open Nastavenia and wait until the loaded settings are IN THE FORM (the
// fixture's `gemini-2.5-flash` differs from the form default).
async function openSettings(page: Page) {
  await page.goto("/");
  await page.locator('[data-testid="nav-settings"]').click();
  await openCategory(page, "video");
  await expect(page.locator('[data-testid="settings-video"]')).toBeVisible({ timeout: 10000 });
  await expect(page.locator('[data-testid="settings-gemini-model"]')).toHaveValue(
    "gemini-2.5-flash",
    { timeout: 10000 },
  );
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

async function save(page: Page) {
  await commitSettings(page);
}

/** The video keys a PATCH body carries. */
function videoKeys(body: Record<string, unknown>): Record<string, unknown> {
  return Object.fromEntries(Object.entries(body).filter(([k]) => VIDEO_KEYS.includes(k)));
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

test("the defaults show automatic, the upgrade off, and the upgrade's status (#223 S13)", async ({
  page,
}) => {
  await openSettings(page);
  const select = page.locator('[data-testid="settings-max-resolution"]');
  // #282: the cap is the operator's switch for playback too.
  await expect(page.locator('[data-testid="settings-video"] label').first()).toContainText(
    "Najvyššie rozlíšenie (sťahovanie aj prehrávanie)",
  );
  await expect(page.locator('[data-testid="settings-max-resolution-hint"]')).toHaveText(
    "Vyššie video sa pri prehrávaní zmenší na túto výšku (grafikou). Platí od ďalšej piesne, bez reštartu. Automaticky = 2160.",
  );
  await expect(select).toHaveValue("");
  await expect(select.locator("option:checked")).toHaveText(
    "Automaticky (4K)",
  );
  await expect(select.locator("option")).toHaveText([
    "Automaticky (4K)",
    "2160 (4K)",
    "1440",
    "1080",
    "720",
  ]);
  // #279 P5: GPU decoding is no setting (a song that cannot decodes in
  // software by itself): the clocks' hold and the upgrade are the only two.
  await expect(page.locator('[data-testid="settings-video"] input[type="checkbox"]')).toHaveCount(2);
  await expect(page.locator('[data-testid="settings-video-upgrade"]')).not.toBeChecked();
  await expect(page.locator('[data-testid="settings-video-upgrade-status"]')).toHaveText(
    "vylepšené 3 · bez vyššej kvality 4 · čaká 339 — vypnuté",
  );
  expect(realConsoleErrors()).toEqual([]);
});

test("a picked cap saves only the cap and survives a reload; a save with nothing changed sends no video key (#223 S13)", async ({
  page,
}) => {
  const patches = settingsPatches(page);
  await openSettings(page);
  await submitSettings(page);
  expect(videoKeys(patches[0])).toEqual({});

  await page.locator('[data-testid="settings-max-resolution"]').selectOption("1080");
  await save(page);
  expect(videoKeys(patches[1])).toEqual({ max_resolution: "1080" });

  await page.reload();
  await openSettings(page);
  await expect(page.locator('[data-testid="settings-max-resolution"]')).toHaveValue("1080");
  await page.locator('[data-testid="settings-max-resolution"]').selectOption("");
  await save(page);
  expect(videoKeys(patches[patches.length - 1])).toEqual({ max_resolution: "" });
  expect(realConsoleErrors()).toEqual([]);
});

test("the clocks' hold and the 4K upgrade save only when clicked; the status follows the switch (#223 S13)", async ({
  page,
}) => {
  const patches = settingsPatches(page);
  await openSettings(page);
  // #248: each click saves at once, and only what it changed.
  await page.locator('[data-testid="settings-gpu-clocks-hold"]').check();
  await save(page);
  await page.locator('[data-testid="settings-video-upgrade"]').check();
  await save(page);
  expect(patches.map(videoKeys)).toEqual([
    { gpu_clocks_hold: "true" },
    { video_upgrade_enabled: "true" },
  ]);

  await page.reload();
  await openSettings(page);
  await expect(page.locator('[data-testid="settings-gpu-clocks-hold"]')).toBeChecked();
  await expect(page.locator('[data-testid="settings-video-upgrade"]')).toBeChecked();
  await expect(page.locator('[data-testid="settings-video-upgrade-status"]')).toHaveText(
    "vylepšené 3 · bez vyššej kvality 4 · čaká 339",
  );
  await page.locator('[data-testid="settings-video-upgrade"]').uncheck();
  await save(page);
  expect(videoKeys(patches[patches.length - 1])).toEqual({ video_upgrade_enabled: "false" });
  expect(realConsoleErrors()).toEqual([]);
});

test("the GPU's clocks are held only when switched on, saved only when clicked (#317)", async ({
  page,
  request,
}) => {
  const patches = settingsPatches(page);
  await openSettings(page);
  const hold = page.locator('[data-testid="settings-gpu-clocks-hold"]');
  await expect(hold).not.toBeChecked();
  await expect(page.locator('[data-testid="settings-video"] label').nth(1)).toContainText(
    "Držať takty grafiky, kým hrá video",
  );
  await expect(page.locator('[data-testid="settings-gpu-clocks-hold-hint"]')).toHaveText(
    "Stena sa nezastaví na konci 4K piesne. Grafika berie o pár wattov viac, kým niečo hrá. Zapnúť len na PC, kde sa to overilo.",
  );
  await submitSettings(page);
  expect(videoKeys(patches[0])).toEqual({});

  const clocks = async () => (await (await request.get("/api/v1/status")).json()).gpu_clocks;
  expect(await clocks()).toMatchObject({ enabled: false, state: "off" });
  await hold.check();
  await save(page);
  expect(videoKeys(patches[1])).toEqual({ gpu_clocks_hold: "true" });
  expect(await clocks()).toMatchObject({ enabled: true, state: "idle" });

  await page.reload();
  await openSettings(page);
  await expect(hold).toBeChecked();
  await hold.uncheck();
  await save(page);
  expect(videoKeys(patches[patches.length - 1])).toEqual({ gpu_clocks_hold: "false" });
  expect(await clocks()).toMatchObject({ enabled: false, state: "off" });
  expect(realConsoleErrors()).toEqual([]);
});

/** A cap set through the API that is no choice shows as itself, and a save
 * that does not touch it never sends it back. */
test("a cap set through the API shows as itself and is never overwritten by a save (#223 S13)", async ({
  page,
  request,
}) => {
  const set = await request.patch("/api/v1/settings", { data: { max_resolution: "1800" } });
  expect(set.status()).toBe(204);
  const patches = settingsPatches(page);
  await openSettings(page);
  const select = page.locator('[data-testid="settings-max-resolution"]');
  await expect(select).toHaveValue("1800");
  await expect(select.locator("option:checked")).toHaveText("1800 (vlastné)");
  await submitSettings(page);
  expect(videoKeys(patches[0])).toEqual({});
  expect(realConsoleErrors()).toEqual([]);
});
