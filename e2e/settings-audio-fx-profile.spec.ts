import { test, expect, type Page } from "@playwright/test";

// #355: a joint SNV + PP event — every playlist plays with the volume + EQ
// PP's SongPlayer has set (PP pushes it to SNV, stored as profile `pp`).
// Nastavenia "Zvuk playlistov": SNV's own set (default) or PP's. A real user
// picks "Spoločná akcia s PP" and saves: ONE PATCH carries
// `audio_fx_profile: "pp"`, the choice survives a reload, a save that does
// not touch it never sends it, a bad value is refused. Under the select:
// when PP's set last came and what it left out. The Dashboard's "Zvuk
// playlistu" panel then shows PP's copy READ-ONLY for a playlist PP sent,
// and stays editable (with a note) for one it did not. Zero console errors
// is each test's last assertion.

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

async function saveForm(page: Page) {
  const saved = page.waitForRequest(
    (req) => req.method() === "PATCH" && /\/api\/v1\/settings$/.test(req.url()),
  );
  await page.locator('.settings-form button[type="submit"]').click();
  await saved;
  await expect(page.locator(".save-status")).toHaveText("Uložené");
}

test.beforeEach(async ({ page, request }) => {
  consoleMessages = [];
  page.on("console", (msg) => {
    if (msg.type() === "error" || msg.type() === "warning") {
      consoleMessages.push(`[${msg.type()}] ${msg.text()}`);
    }
  });
  await request.post("/__mock/settings-reset");
  await request.post("/__mock/playlist-audio-reset");
});

test.afterEach(async ({ request }) => {
  await request.post("/__mock/settings-reset");
  await request.post("/__mock/playlist-audio-reset");
});

test("the profile is SNV's own, PP's set is chosen, sent once and survives a reload (#355)", async ({
  page,
  request,
}) => {
  const patches = settingsPatches(page);
  await openSettings(page);
  const select = page.getByTestId("settings-audio-fx-profile-select");
  await expect(select).toHaveValue("snv");
  await expect(page.getByTestId("settings-audio-fx-profile")).toContainText("Zvuk playlistov");
  await expect(page.getByTestId("settings-audio-fx-profile-received")).toHaveText(
    "Nastavenie z PP ešte neprišlo.",
  );
  // Nothing came: no playlist "lacks" PP's copy (the server's rule too).
  await expect(page.getByTestId("settings-audio-fx-profile-missing")).toHaveText("");
  let status = await (await request.get("/api/v1/status")).json();
  expect(status.audio_fx_profile.without_pp_copy).toEqual([]);

  await select.selectOption("pp");
  await saveForm(page);
  expect(patches).toHaveLength(1);
  expect(patches[0]["audio_fx_profile"]).toBe("pp");
  status = await (await request.get("/api/v1/status")).json();
  expect(status.audio_fx_profile.active).toBe("pp");

  await page.reload();
  await openSettings(page);
  await expect(page.getByTestId("settings-audio-fx-profile-select")).toHaveValue("pp");

  // A save that does not touch the choice never sends it.
  await page.locator('[data-testid="settings-gemini-model"]').fill("gemini-x");
  await saveForm(page);
  expect(patches).toHaveLength(2);
  expect(patches[1]).not.toHaveProperty("audio_fx_profile");

  // Back to SNV: "snv".
  await page.getByTestId("settings-audio-fx-profile-select").selectOption("snv");
  await saveForm(page);
  expect(patches).toHaveLength(3);
  expect(patches[2]["audio_fx_profile"]).toBe("snv");
  status = await (await request.get("/api/v1/status")).json();
  expect(status.audio_fx_profile.active).toBe("snv");

  expect(realConsoleErrors()).toEqual([]);
});

test("Nastavenia says when PP's set came and what it left out (#355)", async ({ page, request }) => {
  await request.post("/__mock/playlist-fx-pp", {
    data: {
      copies: { "1": { gain_db: -6, eq: [] } },
      received_at_ms: Date.now() - 5 * 60_000 - 1_000,
      unmatched: ["yt90s"],
    },
  });
  await openSettings(page);
  await expect(page.getByTestId("settings-audio-fx-profile-received")).toHaveText(
    "Nastavenie z PP prišlo pred 5 min (uzol pp, playlistov: 1). Nespárované z PP: yt90s.",
  );
  await expect(page.getByTestId("settings-audio-fx-profile-missing")).toContainText(
    "Bez nastavenia z PP (hrajú nastavenie SNV):",
  );
  expect(realConsoleErrors()).toEqual([]);
});

test("the settings API refuses a profile that is not snv, pp or empty (#355)", async ({ request }) => {
  const refused = await request.patch("/api/v1/settings", {
    data: { audio_fx_profile: "joint", gemini_model: "m2" },
  });
  expect(refused.status()).toBe(400);
  expect(await refused.text()).toBe("audio_fx_profile must be snv or pp");
  const settings = await (await request.get("/api/v1/settings")).json();
  expect(settings.audio_fx_profile).toBeUndefined();
  expect(settings.gemini_model).not.toBe("m2");
  const ok = await request.patch("/api/v1/settings", { data: { audio_fx_profile: " PP " } });
  expect(ok.status()).toBe(204);
  expect((await (await request.get("/api/v1/settings")).json()).audio_fx_profile).toBe("pp");
});

async function openPanel(page: Page) {
  await page.goto("/?playlist=1");
  const toggle = page.getByTestId("playlist-audio-toggle");
  await expect(toggle).toBeVisible({ timeout: 15000 });
  await toggle.click();
}

test("under PP's set the panel shows PP's copy read-only and saves nothing (#355)", async ({
  page,
  request,
}) => {
  await request.post("/__mock/playlist-audio-set", {
    data: { id: 1, fx: { gain_db: -2, eq: [] } },
  });
  await request.post("/__mock/playlist-fx-pp", {
    data: {
      copies: {
        "1": {
          gain_db: -6,
          eq: [{ kind: "high_pass", freq_hz: 80, gain_db: 0, q: 0.707, enabled: true }],
        },
      },
    },
  });
  await request.patch("/api/v1/settings", { data: { audio_fx_profile: "pp" } });
  await openPanel(page);
  await expect(page.getByTestId("playlist-audio-pp-note")).toHaveText(
    "Nastavenie z PP (spoločná akcia) — len na čítanie, upravuje sa na PP.",
  );
  await expect(page.getByTestId("playlist-audio-pp-gain")).toHaveText("−6,0 dB");
  await expect(page.getByTestId("playlist-audio-pp-band")).toHaveCount(1);
  await expect(page.getByTestId("playlist-audio-pp-band")).toContainText("80 Hz");
  // Nothing to edit: no curve, no volume slider, no add buttons.
  await expect(page.getByTestId("playlist-audio-curve")).toHaveCount(0);
  await expect(page.getByTestId("playlist-audio-gain")).toHaveCount(0);
  await expect(page.locator('[data-testid^="playlist-audio-add-"]')).toHaveCount(0);
  const mock = await (await request.get("/__mock/playlist-audio")).json();
  expect(mock.puts).toHaveLength(0);
  expect(realConsoleErrors()).toEqual([]);
});

test("under PP's set a playlist PP did not send stays editable, with a note (#355)", async ({
  page,
  request,
}) => {
  await request.post("/__mock/playlist-fx-pp", {
    data: { copies: { "2": { gain_db: -6, eq: [] } } },
  });
  await request.patch("/api/v1/settings", { data: { audio_fx_profile: "pp" } });
  await openPanel(page);
  await expect(page.getByTestId("playlist-audio-pp-missing")).toHaveText(
    "Spoločná akcia s PP: PP tento playlist neposlalo — hrá nastavenie SNV.",
  );
  await expect(page.getByTestId("playlist-audio-curve")).toBeVisible();
  await expect(page.getByTestId("playlist-audio-pp")).toHaveCount(0);
  expect(realConsoleErrors()).toEqual([]);
});

test("under SNV's own set the panel is as before, no PP note (#355)", async ({ page, request }) => {
  await request.post("/__mock/playlist-fx-pp", {
    data: { copies: { "1": { gain_db: -6, eq: [] } } },
  });
  await openPanel(page);
  await expect(page.getByTestId("playlist-audio-curve")).toBeVisible({ timeout: 10000 });
  await expect(page.getByTestId("playlist-audio-pp")).toHaveCount(0);
  await expect(page.getByTestId("playlist-audio-pp-missing")).toHaveCount(0);
  expect(realConsoleErrors()).toEqual([]);
});

test("a switch made while the panel is closed shows at its next open (#355)", async ({ page, request }) => {
  await request.post("/__mock/playlist-fx-pp", {
    data: { copies: { "1": { gain_db: -6, eq: [] } } },
  });
  await openPanel(page);
  await expect(page.getByTestId("playlist-audio-curve")).toBeVisible({ timeout: 10000 });
  const toggle = page.getByTestId("playlist-audio-toggle");
  await toggle.click();
  await expect(toggle).toHaveText("▶ Zvuk playlistu");
  await request.patch("/api/v1/settings", { data: { audio_fx_profile: "pp" } });
  await toggle.click();
  await expect(page.getByTestId("playlist-audio-pp-gain")).toHaveText("−6,0 dB", { timeout: 10000 });
  await expect(page.getByTestId("playlist-audio-curve")).toHaveCount(0);
  expect(realConsoleErrors()).toEqual([]);
});
