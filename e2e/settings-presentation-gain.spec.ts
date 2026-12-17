import { test, expect, type Page } from "@playwright/test";
import { commitSettings, openCategory } from "./settings-save";

// #389: one volume for every presentation, on top of each one's own
// (Nastavenia "Zvuk playlistov"). A real user types -6 dB and leaves the
// field: ONE PATCH carries `presentation_gain_db: "-6"`, the value survives
// a reload, a save that does not touch it never sends it, 0 dB goes back,
// and the API refuses a gain outside -30..12 with the server's text. Zero
// console errors is the last assertion.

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
  await openCategory(page, "playlist-audio");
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

test("one volume for every presentation is set, sent once and survives a reload (#389)", async ({
  page,
}) => {
  const patches = settingsPatches(page);
  await openSettings(page);
  await expect(page.getByTestId("settings-presentation-gain")).toContainText(
    "Hlasitosť všetkých prezentácií (dB)",
  );
  const field = page.getByTestId("settings-presentation-gain-input");
  await expect(field).toHaveValue("0");

  await field.fill("-6");
  await commitSettings(page);
  expect(patches).toHaveLength(1);
  expect(patches[0]["presentation_gain_db"]).toBe("-6");

  await page.reload();
  await openSettings(page);
  await expect(page.getByTestId("settings-presentation-gain-input")).toHaveValue("-6");

  // A save that does not touch the gain never sends it.
  await openCategory(page, "ai");
  await page.locator('[data-testid="settings-gemini-model"]').fill("gemini-x");
  await commitSettings(page);
  expect(patches).toHaveLength(2);
  expect(patches[1]).not.toHaveProperty("presentation_gain_db");

  // Back to 0 dB.
  await openCategory(page, "playlist-audio");
  await page.getByTestId("settings-presentation-gain-input").fill("0");
  await commitSettings(page);
  expect(patches).toHaveLength(3);
  expect(patches[2]["presentation_gain_db"]).toBe("0");

  expect(realConsoleErrors()).toEqual([]);
});

// #403 review: a number input reports unreadable text ("-", "1e") as "",
// and "" stored is 0 dB, so a stored −6 dB would jump to 0 dB. A blank gain
// is refused in Slovak, the form's save is blocked, nothing changes.
test("a blank presentation gain is refused in Slovak and never saved as 0 dB (#403)", async ({
  page,
  request,
}) => {
  const seeded = await request.patch("/api/v1/settings", { data: { presentation_gain_db: "-6" } });
  expect(seeded.status()).toBe(204);
  const patches = settingsPatches(page);
  await openSettings(page);
  const field = page.getByTestId("settings-presentation-gain-input");
  await expect(field).toHaveValue("-6");
  await field.fill("");
  await page.evaluate(() => (document.activeElement as HTMLElement | null)?.blur());
  const refusal = "Hlasitosť všetkých prezentácií musí byť číslo od −30 do +12 dB";
  await expect(page.getByTestId("settings-presentation-gain-error")).toHaveText(refusal);
  await expect(page.getByTestId("settings-save-status")).toHaveText(refusal);
  expect(patches).toHaveLength(0);
  const stored = await (await request.get("/api/v1/settings")).json();
  expect(stored.presentation_gain_db).toBe("-6");
  expect(realConsoleErrors()).toEqual([]);
});

test("the settings API refuses a presentation gain outside -30..12 (#389)", async ({ request }) => {
  const refused = await request.patch("/api/v1/settings", {
    data: { presentation_gain_db: "-40", gemini_model: "m2" },
  });
  expect(refused.status()).toBe(400);
  expect(await refused.text()).toBe("presentation_gain_db must be a number of dB from -30 to 12");
  const settings = await (await request.get("/api/v1/settings")).json();
  expect(settings.presentation_gain_db).toBeUndefined();
  expect(settings.gemini_model).not.toBe("m2");
  const ok = await request.patch("/api/v1/settings", { data: { presentation_gain_db: " -6 " } });
  expect(ok.status()).toBe(204);
  expect((await (await request.get("/api/v1/settings")).json()).presentation_gain_db).toBe("-6");
  // As the server's `f64` parse: an exponent is a number (10 dB), `inf` and
  // a word are not.
  const exponent = await request.patch("/api/v1/settings", { data: { presentation_gain_db: "1e1" } });
  expect(exponent.status()).toBe(204);
  expect((await (await request.get("/api/v1/settings")).json()).presentation_gain_db).toBe("1e1");
  for (const bad of ["inf", "1e2", "abc"]) {
    const refusedAgain = await request.patch("/api/v1/settings", { data: { presentation_gain_db: bad } });
    expect(refusedAgain.status(), bad).toBe(400);
  }
});
