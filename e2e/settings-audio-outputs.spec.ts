import { test, expect, type APIRequestContext, type Page } from "@playwright/test";
import { commitSettings, openCategory } from "./settings-save";

// #233: Nastavenia "Zvukové výstupy" — the program's audio outputs as ONE
// list (`audio_outputs_stamp`) and the network rate. A real user adds a VBAN
// output, fills it, saves; the save is ONE PATCH carrying exactly the two
// keys; the values survive a reload and the output shows its live state from
// GET /api/v1/program. A bad entry is refused in Slovak before anything is
// sent. Saving the OTHER settings keeps the outputs list (Review Focus 1),
// and neither section's save drops the other's unsaved edits. A stored row
// shows its OWN rate and format after a load (the selects' options are built
// after the value is set: every option carries `selected`). Zero console
// errors is each test's last assertion.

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

// Wait until the LOADED settings are in the page (`sp-ui-frontend.md`): the
// fixture's Gemini model differs from the form's default.
async function openSettings(page: Page) {
  await page.goto("/");
  await page.locator('[data-testid="nav-settings"]').click();
  await openCategory(page, "outputs");
  await expect(page.locator('[data-testid="settings-audio-outputs"]')).toBeVisible({ timeout: 10000 });
  await expect(page.locator('[data-testid="settings-gemini-model"]')).toHaveValue("gemini-2.5-flash", {
    timeout: 10000,
  });
}

// The two save handlers reached PAST their disabled buttons, so a test sees
// their own `loaded` guards (a click on a disabled button reaches no handler):
// - the outputs save: its button re-enabled by hand, clicked, and disabled
//   again as it was (Leptos re-applies `prop:disabled` only when its signals,
//   `loaded` and `load_error`, change — so a later `toBeEnabled()` still
//   reads what Leptos set);
// - the form: `requestSubmit()` fires `submit` (it has no button, #248). It
//   runs constraint validation first, so the helper returns whether `submit`
//   really fired — a test asserts it, or an invalid default would make the
//   check pass without reaching the guard.
async function clickOutputsSavePastTheButton(page: Page) {
  await page.evaluate(() => {
    const button = document.querySelector('[data-testid="audio-outputs-save"]') as HTMLButtonElement;
    const was = button.disabled;
    button.disabled = false;
    button.click();
    button.disabled = was;
  });
}

async function submitFormPastTheButton(page: Page): Promise<boolean> {
  return page.evaluate(() => {
    const form = document.querySelector("form.settings-form") as HTMLFormElement;
    let fired = false;
    form.addEventListener(
      "submit",
      () => {
        fired = true;
      },
      { once: true },
    );
    form.requestSubmit();
    return fired;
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

const TWO = JSON.stringify([
  {
    id: "out-1",
    name: "FOH",
    type: "vban",
    enabled: true,
    rate: 48000,
    delay_ms: 0,
    vban: { host: "fohabl.lan", port: 6980, stream_name: "sp-program", format: "int24" },
  },
  {
    id: "out-2",
    name: "lv1",
    type: "vban",
    enabled: true,
    rate: "network",
    delay_ms: 20,
    vban: { host: "lv1.lan", port: 6980, stream_name: "sp-program", format: "int16" },
  },
]);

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

test("an empty list: add, fill and save one VBAN output; it survives a reload with its live state (#233)", async ({
  page,
  request,
}) => {
  const patches = settingsPatches(page);
  await openSettings(page);
  await expect(page.locator('[data-testid="audio-output-row"]')).toHaveCount(0);
  await expect(page.locator('[data-testid="settings-audio-network-rate"]')).toHaveValue("48000");

  await page.locator('[data-testid="audio-outputs-add-vban"]').click();
  const row = page.locator('[data-testid="audio-output-row"]');
  await expect(row).toHaveCount(1);
  await expect(row).toHaveAttribute("data-id", "out-1");
  await expect(row.locator('[data-testid="audio-output-name"]')).toHaveValue("VBAN 1");
  await expect(row.locator('[data-testid="audio-output-rate"]')).toHaveValue("network");
  await expect(row.locator('[data-testid="audio-output-vban-port"]')).toHaveValue("6980");
  await expect(row.locator('[data-testid="audio-output-state"]')).toHaveText("neuložený");
  await row.locator('[data-testid="audio-output-vban-host"]').fill("dev1.lan");
  await row.locator('[data-testid="audio-output-rate"]').selectOption("96000");
  await page.locator('[data-testid="settings-audio-network-rate"]').selectOption("96000");
  await page.locator('[data-testid="audio-outputs-save"]').click();
  await expect(page.locator('[data-testid="audio-outputs-message"]')).toHaveText("Uložené");

  expect(patches).toHaveLength(1);
  expect(Object.keys(patches[0]).sort()).toEqual(["audio_network_rate", "audio_outputs_stamp"]);
  expect(JSON.parse(patches[0]["audio_outputs_stamp"] as string)).toEqual([
    {
      id: "out-1",
      name: "VBAN 1",
      type: "vban",
      enabled: true,
      rate: 96000,
      delay_ms: 85,
      vban: { host: "dev1.lan", port: 6980, stream_name: "sp-program", format: "int24" },
    },
  ]);
  expect(patches[0]["audio_network_rate"]).toBe("96000");

  // Backend effect: the program lists it.
  const program = await (await request.get("/api/v1/program")).json();
  expect(program.outputs.map((o: { id: string; rate: number }) => [o.id, o.rate])).toEqual([["out-1", 96000]]);
  expect(program.audio_network_rate).toBe(96000);
  expect(program.vban).toBeUndefined();

  await page.reload();
  await openSettings(page);
  await expect(page.locator('[data-testid="audio-output-vban-host"]')).toHaveValue("dev1.lan");
  await expect(page.locator('[data-testid="audio-output-rate"]')).toHaveValue("96000");
  await expect(page.locator('[data-testid="audio-output-vban-format"]')).toHaveValue("int24");
  await expect(page.locator('[data-testid="settings-audio-network-rate"]')).toHaveValue("96000");
  // #233 review round 2: a VBAN row's latency reads like an ASIO row's
  // (#289: the delay itself, the converter inside it).
  await expect(page.locator('[data-testid="audio-output-state"]')).toHaveText("beží · oneskorenie 85 ms", {
    timeout: 10000,
  });
  expect(realConsoleErrors()).toEqual([]);
});

test("a bad entry is refused in Slovak before anything is sent (#233)", async ({ page }) => {
  const patches = settingsPatches(page);
  await openSettings(page);
  await page.locator('[data-testid="audio-outputs-add-vban"]').click();
  await page.locator('[data-testid="audio-outputs-save"]').click();
  await expect(page.locator('[data-testid="audio-outputs-message"]')).toHaveText(
    "Výstup 1 (out-1): pole „cieľ“ je prázdne",
  );
  expect(patches).toHaveLength(0);
  expect(realConsoleErrors()).toEqual([]);
});

test("an output is removed and another switched off; the save carries exactly the rest (#233)", async ({
  page,
  request,
}) => {
  const seeded = await request.patch("/api/v1/settings", { data: { audio_outputs_stamp: TWO } });
  expect(seeded.status()).toBe(204);
  const patches = settingsPatches(page);
  await openSettings(page);
  const rows = page.locator('[data-testid="audio-output-row"]');
  await expect(rows).toHaveCount(2);
  await expect(rows.nth(0).locator('[data-testid="audio-output-name"]')).toHaveValue("FOH");
  // FOH's own values, neither of them its select's first option.
  await expect(rows.nth(0).locator('[data-testid="audio-output-rate"]')).toHaveValue("48000");
  await expect(rows.nth(0).locator('[data-testid="audio-output-vban-format"]')).toHaveValue("int24");
  await expect(rows.nth(1).locator('[data-testid="audio-output-rate"]')).toHaveValue("network");
  await expect(rows.nth(1).locator('[data-testid="audio-output-delay"]')).toHaveValue("20");
  await expect(rows.nth(1).locator('[data-testid="audio-output-vban-format"]')).toHaveValue("int16");
  await rows.nth(0).locator('[data-testid="audio-output-remove"]').click();
  await expect(rows).toHaveCount(1);
  await rows.nth(0).locator('[data-testid="audio-output-enabled"]').uncheck();
  await page.locator('[data-testid="audio-outputs-save"]').click();
  await expect(page.locator('[data-testid="audio-outputs-message"]')).toHaveText("Uložené");
  expect(patches).toHaveLength(1);
  const saved = JSON.parse(patches[0]["audio_outputs_stamp"] as string);
  expect(saved.map((e: { id: string; enabled: boolean }) => [e.id, e.enabled])).toEqual([["out-2", false]]);
  const program = await (await request.get("/api/v1/program")).json();
  expect(program.outputs[0].state).toBe("disabled");
  await expect(page.locator('[data-testid="audio-output-state"]')).toContainText("vypnutý", { timeout: 10000 });
  expect(realConsoleErrors()).toEqual([]);
});

test("saving the other settings keeps the outputs list (#233)", async ({ page, request }) => {
  const seeded = await request.patch("/api/v1/settings", { data: { audio_outputs_stamp: TWO } });
  expect(seeded.status()).toBe(204);
  const patches = settingsPatches(page);
  await openSettings(page);
  // ONE `.save-status` on the page (the form's): the specs of the other
  // Nastavenia fields read it unscoped (Playwright strict mode).
  await expect(page.locator(".save-status")).toHaveCount(1);
  await expect(page.locator('[data-testid="audio-output-row"]')).toHaveCount(2);
  await openCategory(page, "ai");
  await page.locator('[data-testid="settings-gemini-model"]').fill("gemini-x");
  await commitSettings(page);
  expect(patches).toHaveLength(1);
  expect(patches[0]).not.toHaveProperty("audio_outputs_stamp");
  expect(patches[0]).not.toHaveProperty("vban_targets");
  await openCategory(page, "outputs");
  await expect(page.locator('[data-testid="audio-output-row"]')).toHaveCount(2);
  const stored = await (await request.get("/api/v1/settings")).json();
  expect(JSON.parse(stored.audio_outputs_stamp)).toHaveLength(2);
  expect(realConsoleErrors()).toEqual([]);
});

test("neither section's save drops the other's unsaved edits (#233)", async ({ page, request }) => {
  const seeded = await request.patch("/api/v1/settings", { data: { audio_outputs_stamp: TWO } });
  expect(seeded.status()).toBe(204);
  const patches = settingsPatches(page);
  await openSettings(page);
  const rows = page.locator('[data-testid="audio-output-row"]');
  await expect(rows).toHaveCount(2);

  // An output added but not saved survives a save of the form (#248: the
  // form saves its field when it is committed, in its own category).
  await page.locator('[data-testid="audio-outputs-add-vban"]').click();
  await expect(rows).toHaveCount(3);
  await rows.nth(2).locator('[data-testid="audio-output-vban-host"]').fill("dev1.lan");
  await openCategory(page, "ai");
  await page.locator('[data-testid="settings-gemini-model"]').fill("gemini-x");
  await commitSettings(page);
  expect(patches).toHaveLength(1);
  await openCategory(page, "outputs");
  await expect(rows).toHaveCount(3);
  await expect(rows.nth(2).locator('[data-testid="audio-output-vban-host"]')).toHaveValue("dev1.lan");

  // A field of the form keeps its value through a save of the outputs.
  await page.locator('[data-testid="audio-outputs-save"]').click();
  await expect(page.locator('[data-testid="audio-outputs-message"]')).toHaveText("Uložené");
  expect(patches).toHaveLength(2);
  // #233 release review: the rate was not touched, so it is not sent.
  expect(Object.keys(patches[1])).toEqual(["audio_outputs_stamp"]);
  expect(JSON.parse(patches[1]["audio_outputs_stamp"] as string)).toHaveLength(3);
  await expect(page.locator('[data-testid="settings-gemini-model"]')).toHaveValue("gemini-x");
  await expect(rows).toHaveCount(3);
  expect(realConsoleErrors()).toEqual([]);
});

test("a saved entry the server does not run reads so, with the server's reason (#233)", async ({
  page,
  request,
}) => {
  const seeded = await request.patch("/api/v1/settings", { data: { audio_outputs_stamp: TWO } });
  expect(seeded.status()).toBe(204);
  await request.post("/__mock/outputs-skip", { data: { ids: ["out-2"] } });
  await openSettings(page);
  const rows = page.locator('[data-testid="audio-output-row"]');
  await expect(rows).toHaveCount(2);
  await expect(rows.nth(0).locator('[data-testid="audio-output-state"]')).toContainText("beží", { timeout: 10000 });
  const skipped = rows.nth(1).locator('[data-testid="audio-output-state"]');
  await expect(skipped).toHaveText("uložený, nespustený", { timeout: 10000 });
  await expect(skipped).toHaveAttribute("title", "Hlásenie servera: entry 2 (id out-2): type must be vban or asio");
  // A row added here and not saved yet is still "neuložený".
  await page.locator('[data-testid="audio-outputs-add-vban"]').click();
  await expect(rows.nth(2).locator('[data-testid="audio-output-state"]')).toHaveText("neuložený");
  expect(realConsoleErrors()).toEqual([]);
});

test("Nastavenia whose settings did not load saves nothing (#233)", async ({ page, request }) => {
  const patches = settingsPatches(page);
  await request.post("/__mock/fail-mode", { data: { kind: "settings", enabled: true } });
  try {
    await page.goto("/");
    await page.locator('[data-testid="nav-settings"]').click();
    await openCategory(page, "outputs");
    await expect(page.locator('[data-testid="settings-audio-outputs"]')).toBeVisible({ timeout: 10000 });
    await expect(page.locator('[data-testid="audio-outputs-load-error"]')).toHaveText(
      "Nastavenia sa nenačítali — výstupy sa nedajú uložiť",
      { timeout: 10000 },
    );
    await expect(page.locator('[data-testid="audio-outputs-save"]')).toBeDisabled();
    await expect(page.locator(".save-status")).toHaveText("Nastavenia sa nenačítali — uloženie je vypnuté");
    // An output added in this state keeps the save disabled.
    await page.locator('[data-testid="audio-outputs-add-vban"]').click();
    const rows = page.locator('[data-testid="audio-output-row"]');
    await expect(rows).toHaveCount(1);
    await expect(page.locator('[data-testid="audio-outputs-save"]')).toBeDisabled();
    // Each handler's own guard: an EMPTY list passes `validate_list`, so only
    // the guard can stop the outputs save here.
    await rows.nth(0).locator('[data-testid="audio-output-remove"]').click();
    await expect(rows).toHaveCount(0);
    await clickOutputsSavePastTheButton(page);
    await expect(page.locator('[data-testid="audio-outputs-message"]')).toHaveText("");
    expect(await submitFormPastTheButton(page), "the form's submit handler ran").toBe(true);
    // A round trip through the page after the attempts, then: no PATCH.
    await page.locator('[data-testid="audio-outputs-add-vban"]').click();
    await expect(rows).toHaveCount(1);
    expect(patches).toHaveLength(0);
  } finally {
    await request.post("/__mock/fail-mode", { data: { kind: "settings", enabled: false } });
  }
  // The refused GET is the point of the test: the browser logs its 500.
  expect(realConsoleErrors().filter((m) => !/Failed to load resource.*500/.test(m))).toEqual([]);
});

test("Nastavenia saves nothing while its settings are still loading (#233)", async ({ page }) => {
  const patches = settingsPatches(page);
  // Hold the page's GET /api/v1/settings until the test releases it.
  let release = () => {};
  const held = new Promise<void>((resolve) => {
    release = resolve;
  });
  await page.route("**/api/v1/settings", async (route) => {
    if (route.request().method() === "GET") await held;
    await route.continue();
  });
  try {
    await page.goto("/");
    await page.locator('[data-testid="nav-settings"]').click();
    await openCategory(page, "outputs");
    await expect(page.locator('[data-testid="settings-audio-outputs"]')).toBeVisible({ timeout: 10000 });
    const saveOutputs = page.locator('[data-testid="audio-outputs-save"]');
    await expect(saveOutputs).toBeDisabled();
    await expect(page.locator('[data-testid="audio-outputs-load-error"]')).toHaveCount(0);
    // Both handlers reached past their disabled buttons while the load runs
    // (no row yet: an empty list, so only the guard can stop the save).
    await clickOutputsSavePastTheButton(page);
    await expect(page.locator('[data-testid="audio-outputs-message"]')).toHaveText("");
    expect(await submitFormPastTheButton(page), "the form's submit handler ran").toBe(true);
    release();
    await expect(page.locator('[data-testid="settings-gemini-model"]')).toHaveValue("gemini-2.5-flash", {
      timeout: 10000,
    });
    await expect(saveOutputs).toBeEnabled();
    expect(patches, "nothing was sent while the settings loaded").toHaveLength(0);
  } finally {
    release();
    await page.unroute("**/api/v1/settings");
  }
  expect(realConsoleErrors()).toEqual([]);
});

test("an output added after one was removed takes a new id (#233)", async ({ page, request }) => {
  const seeded = await request.patch("/api/v1/settings", { data: { audio_outputs_stamp: TWO } });
  expect(seeded.status()).toBe(204);
  await openSettings(page);
  const rows = page.locator('[data-testid="audio-output-row"]');
  await expect(rows).toHaveCount(2);
  await expect(rows.nth(1).locator('[data-testid="audio-output-state"]')).toContainText("beží", { timeout: 10000 });
  // out-2 is removed but not saved: it still runs under its id.
  await rows.nth(1).locator('[data-testid="audio-output-remove"]').click();
  await expect(rows).toHaveCount(1);
  await page.locator('[data-testid="audio-outputs-add-vban"]').click();
  await expect(rows).toHaveCount(2);
  await expect(rows.nth(1)).toHaveAttribute("data-id", "out-3");
  await expect(rows.nth(1).locator('[data-testid="audio-output-state"]')).toHaveText("neuložený");
  expect(realConsoleErrors()).toEqual([]);
});

test("a refused save keeps the edits and stores nothing (#233)", async ({ page, request }) => {
  const seeded = await request.patch("/api/v1/settings", { data: { audio_outputs_stamp: TWO } });
  expect(seeded.status()).toBe(204);
  await openSettings(page);
  // The server refuses this PATCH (as it refuses a list it cannot take).
  await page.route("**/api/v1/settings", async (route) => {
    if (route.request().method() === "PATCH") {
      await route.fulfill({ status: 400, contentType: "text/plain", body: "entry 2 (id out-2): vban.host is empty" });
      return;
    }
    await route.continue();
  });
  try {
    const rows = page.locator('[data-testid="audio-output-row"]');
    await expect(rows).toHaveCount(2);
    await rows.nth(1).locator('[data-testid="audio-output-delay"]').fill("30");
    await page.locator('[data-testid="audio-outputs-save"]').click();
    await expect(page.locator('[data-testid="audio-outputs-message"]')).toHaveText("Chyba pri ukladaní");
    await expect(rows.nth(1).locator('[data-testid="audio-output-delay"]')).toHaveValue("30");
  } finally {
    await page.unroute("**/api/v1/settings");
  }
  // The refused PATCH is the point of the test: the browser logs its 400.
  expect(realConsoleErrors().filter((m) => !/Failed to load resource.*400/.test(m))).toEqual([]);
});

test("a stored list the dashboard cannot read is never saved over (#233)", async ({ page }) => {
  const patches = settingsPatches(page);
  // The stored list holds an entry this dashboard cannot read (a later
  // version's type, after a rollback), served through the page's GET only.
  // (An ASIO entry is readable since lane 3: a later transport stands in.)
  await page.route("**/api/v1/settings", async (route) => {
    if (route.request().method() !== "GET") {
      await route.continue();
      return;
    }
    const response = await route.fetch();
    const body = await response.json();
    body.audio_outputs_stamp = JSON.stringify([{ id: "out-1", name: "AES67", type: "aes67" }]);
    await route.fulfill({ response, json: body });
  });
  try {
    await openSettings(page);
    await expect(page.locator('[data-testid="audio-outputs-load-error"]')).toHaveText(
      "Uložený zoznam výstupov sa nedá načítať — neukladajte ho",
    );
    await expect(page.locator('[data-testid="audio-output-row"]')).toHaveCount(0);
    await expect(page.locator('[data-testid="audio-outputs-save"]')).toBeDisabled();
    // The save handler's own guard: reached past the disabled button, with
    // the EMPTY list the section shows (it would pass `validate_list` and
    // replace the unreadable stored list, FOH's entry with it).
    await clickOutputsSavePastTheButton(page);
    await expect(page.locator('[data-testid="audio-outputs-message"]')).toHaveText("");
    // A round trip through the page after the attempt, then: no PATCH.
    await page.locator('[data-testid="audio-outputs-add-vban"]').click();
    await expect(page.locator('[data-testid="audio-output-row"]')).toHaveCount(1);
    expect(patches).toHaveLength(0);
  } finally {
    await page.unroute("**/api/v1/settings");
  }
  expect(realConsoleErrors()).toEqual([]);
});

// #233 lane 3: ASIO outputs. The mock lists two drivers
// (`GET /api/v1/audio/asio-drivers`) and runs an enabled ASIO entry at the
// network rate with its `asio` telemetry; `/__mock/asio-state {id,
// reason_code, reason, retry_in_s}` holds one waiting (reset by
// settings-reset).

test("an ASIO output: pick the driver, channels 3 and 4, save; it runs and reloads as saved (#233)", async ({
  page,
  request,
}) => {
  const patches = settingsPatches(page);
  await openSettings(page);
  await page.locator('[data-testid="audio-outputs-add-asio"]').click();
  const row = page.locator('[data-testid="audio-output-row"]');
  await expect(row).toHaveCount(1);
  await expect(row.locator('[data-testid="audio-output-type"]')).toHaveText("ASIO");
  await expect(row.locator('[data-testid="audio-output-name"]')).toHaveValue("ASIO 1");
  // The VBAN fields are not an ASIO output's; its rate is the driver's.
  await expect(row.locator('[data-testid="audio-output-vban-host"]')).toHaveCount(0);
  await expect(row.locator('[data-testid="audio-output-rate"]')).toHaveCount(0);
  await expect(row.locator('[data-testid="audio-output-asio-rate"]')).toHaveText("Frekvencia: podľa ovládača");
  // The first listed driver, channels 1 and 2 (shown 1-based).
  const driver = row.locator('[data-testid="audio-output-asio-driver"]');
  await expect(driver).toHaveValue("Dante Virtual Soundcard (x64)");
  await expect(row.locator('[data-testid="audio-output-asio-left"]')).toHaveValue("1");
  await expect(row.locator('[data-testid="audio-output-asio-right"]')).toHaveValue("2");
  await driver.selectOption("Blackmagic ASIO");
  await row.locator('[data-testid="audio-output-asio-left"]').fill("3");
  await row.locator('[data-testid="audio-output-asio-right"]').fill("4");
  await page.locator('[data-testid="audio-outputs-save"]').click();
  await expect(page.locator('[data-testid="audio-outputs-message"]')).toHaveText("Uložené");
  expect(patches).toHaveLength(1);
  expect(JSON.parse(patches[0]["audio_outputs_stamp"] as string)).toEqual([
    {
      id: "out-1",
      name: "ASIO 1",
      type: "asio",
      enabled: true,
      rate: "network",
      delay_ms: 85,
      asio: { driver: "Blackmagic ASIO", channels: [2, 3] },
    },
  ]);
  // Backend effect: the program lists it running with its telemetry.
  const program = await (await request.get("/api/v1/program")).json();
  expect(program.outputs[0].type).toBe("asio");
  expect(program.outputs[0].asio.driver).toBe("Blackmagic ASIO");
  // #233 (the owner): the correction is on the row's resampling line now.
  await expect(page.locator('[data-testid="asio-correction"]')).toContainText("ppm", { timeout: 10000 });
  await expect(page.locator('[data-testid="audio-output-state"]')).toContainText("výpadky 0");

  await page.reload();
  await openSettings(page);
  // The saved driver is not the select's first option: the reload must show it.
  await expect(page.locator('[data-testid="audio-output-asio-driver"]')).toHaveValue("Blackmagic ASIO");
  await expect(page.locator('[data-testid="audio-output-asio-left"]')).toHaveValue("3");
  await expect(page.locator('[data-testid="audio-output-asio-right"]')).toHaveValue("4");
  expect(realConsoleErrors()).toEqual([]);
});

test("two ASIO outputs on one driver are refused in Slovak (#233)", async ({ page }) => {
  const patches = settingsPatches(page);
  await openSettings(page);
  await page.locator('[data-testid="audio-outputs-add-asio"]').click();
  await page.locator('[data-testid="audio-outputs-add-asio"]').click();
  await expect(page.locator('[data-testid="audio-output-row"]')).toHaveCount(2);
  await page.locator('[data-testid="audio-outputs-save"]').click();
  await expect(page.locator('[data-testid="audio-outputs-message"]')).toHaveText(
    "Výstup 2 (out-2): pole „ovládač“ je už použité iným výstupom ASIO (ovládač berie jedného klienta)",
  );
  expect(patches).toHaveLength(0);
  expect(realConsoleErrors()).toEqual([]);
});

test("a VBAN and an ASIO output side by side, each with its own fields (#233)", async ({ page }) => {
  const patches = settingsPatches(page);
  await openSettings(page);
  await page.locator('[data-testid="audio-outputs-add-vban"]').click();
  await page.locator('[data-testid="audio-outputs-add-asio"]').click();
  const rows = page.locator('[data-testid="audio-output-row"]');
  await expect(rows).toHaveCount(2);
  await expect(rows.nth(0).locator('[data-testid="audio-output-type"]')).toHaveText("VBAN");
  await expect(rows.nth(0).locator('[data-testid="audio-output-asio-driver"]')).toHaveCount(0);
  await expect(rows.nth(1).locator('[data-testid="audio-output-type"]')).toHaveText("ASIO");
  await expect(rows.nth(1)).toHaveAttribute("data-id", "out-2");
  await rows.nth(0).locator('[data-testid="audio-output-vban-host"]').fill("dev1.lan");
  // Typing in the VBAN row keeps the ASIO row's own values.
  await expect(rows.nth(1).locator('[data-testid="audio-output-asio-driver"]')).toHaveValue(
    "Dante Virtual Soundcard (x64)",
  );
  await rows.nth(1).locator('[data-testid="audio-output-delay"]').fill("40");
  await page.locator('[data-testid="audio-outputs-save"]').click();
  await expect(page.locator('[data-testid="audio-outputs-message"]')).toHaveText("Uložené");
  const saved = JSON.parse(patches[0]["audio_outputs_stamp"] as string);
  expect(saved.map((e: { id: string; type: string }) => [e.id, e.type])).toEqual([
    ["out-1", "vban"],
    ["out-2", "asio"],
  ]);
  expect(saved[1].delay_ms).toBe(40);
  expect(saved[1]).not.toHaveProperty("vban");
  expect(saved[0]).not.toHaveProperty("asio");
  expect(realConsoleErrors()).toEqual([]);
});

test("a stored ASIO driver this box does not list is shown as not found (#233)", async ({ page, request }) => {
  const stored = JSON.stringify([
    { id: "out-4", name: "Old card", type: "asio", asio: { driver: "Old Card ASIO", channels: [0, 1] } },
  ]);
  const seeded = await request.patch("/api/v1/settings", { data: { audio_outputs_stamp: stored } });
  expect(seeded.status()).toBe(204);
  await openSettings(page);
  const driver = page.locator('[data-testid="audio-output-asio-driver"]');
  await expect(driver).toHaveValue("Old Card ASIO");
  await expect(driver.locator("option:checked")).toHaveText("Old Card ASIO (nenájdený)");
  await expect(driver.locator("option")).toHaveCount(3);
  expect(realConsoleErrors()).toEqual([]);
});

test("a waiting ASIO output says why in Slovak, with its next try (#233)", async ({ page, request }) => {
  const stored = JSON.stringify([
    { id: "out-1", name: "DVS", type: "asio", asio: { driver: "Dante Virtual Soundcard (x64)", channels: [0, 1] } },
  ]);
  const seeded = await request.patch("/api/v1/settings", { data: { audio_outputs_stamp: stored } });
  expect(seeded.status()).toBe(204);
  const held = await request.post("/__mock/asio-state", {
    data: {
      id: "out-1",
      reason_code: "busy",
      reason: "the driver refused to start (in use by another program?): init failed",
      retry_in_s: 10,
    },
  });
  expect(held.status()).toBe(200);
  await openSettings(page);
  const state = page.locator('[data-testid="audio-output-state"]');
  await expect(state).toHaveText("čaká · ovládač používa iný program · ďalší pokus o 10 s", { timeout: 10000 });
  await expect(state).toHaveAttribute(
    "title",
    "Hlásenie servera: the driver refused to start (in use by another program?): init failed",
  );
  expect(realConsoleErrors()).toEqual([]);
});

// #233 review round 1: "(nenájdený)" is a claim about the box's list, made
// only once the list was read (#225: the dashboard claims only what it was
// told).
const OLD_CARD = JSON.stringify([
  { id: "out-4", name: "Old card", type: "asio", asio: { driver: "Old Card ASIO", channels: [0, 1] } },
]);

test("a stored ASIO driver is not called not found before the driver list is read (#233)", async ({
  page,
  request,
}) => {
  const seeded = await request.patch("/api/v1/settings", { data: { audio_outputs_stamp: OLD_CARD } });
  expect(seeded.status()).toBe(204);
  // Hold the page's driver list until the test releases it.
  let release = () => {};
  const held = new Promise<void>((resolve) => {
    release = resolve;
  });
  await page.route("**/api/v1/audio/asio-drivers", async (route) => {
    await held;
    await route.continue();
  });
  try {
    await openSettings(page);
    const driver = page.locator('[data-testid="audio-output-asio-driver"]');
    await expect(driver).toHaveValue("Old Card ASIO");
    await expect(driver.locator("option")).toHaveCount(1);
    await expect(driver.locator("option:checked")).toHaveText("Old Card ASIO");
    await expect(page.locator('[data-testid="audio-outputs-add-asio"]')).toBeDisabled();
    release();
    await expect(driver.locator("option:checked")).toHaveText("Old Card ASIO (nenájdený)");
    await expect(driver.locator("option")).toHaveCount(3);
    await expect(page.locator('[data-testid="audio-outputs-add-asio"]')).toBeEnabled();
  } finally {
    release();
    await page.unroute("**/api/v1/audio/asio-drivers");
  }
  expect(realConsoleErrors()).toEqual([]);
});

test("a driver list that could not be read marks no driver and offers no ASIO output (#233)", async ({
  page,
  request,
}) => {
  const seeded = await request.patch("/api/v1/settings", { data: { audio_outputs_stamp: OLD_CARD } });
  expect(seeded.status()).toBe(204);
  await request.post("/__mock/fail-mode", { data: { kind: "asio-drivers", enabled: true } });
  try {
    await openSettings(page);
    const add = page.locator('[data-testid="audio-outputs-add-asio"]');
    await expect(add).toHaveAttribute("title", "Zoznam ovládačov ASIO sa nenačítal", { timeout: 10000 });
    await expect(add).toBeDisabled();
    const driver = page.locator('[data-testid="audio-output-asio-driver"]');
    await expect(driver).toHaveValue("Old Card ASIO");
    await expect(driver.locator("option")).toHaveCount(1);
    await expect(driver.locator("option:checked")).toHaveText("Old Card ASIO");
  } finally {
    await request.post("/__mock/fail-mode", { data: { kind: "asio-drivers", enabled: false } });
  }
  // The refused GET is the point of the test: the browser logs its 500.
  expect(realConsoleErrors().filter((m) => !/Failed to load resource.*500/.test(m))).toEqual([]);
});

// #233 review round 1: the channels are shown 1-based; a typed 0 is no
// channel and is refused in Slovak, never silently read as channel 1.
test("an ASIO channel typed as 0 is refused, never read as channel 1 (#233)", async ({ page }) => {
  const patches = settingsPatches(page);
  await openSettings(page);
  await page.locator('[data-testid="audio-outputs-add-asio"]').click();
  const left = page.locator('[data-testid="audio-output-asio-left"]');
  await expect(left).toHaveValue("1");
  await left.fill("0");
  await expect(left).toHaveValue("0");
  await page.locator('[data-testid="audio-outputs-save"]').click();
  await expect(page.locator('[data-testid="audio-outputs-message"]')).toHaveText(
    "Výstup 1 (out-1): pole „kanály“ musí byť 1 až 512",
  );
  expect(patches).toHaveLength(0);
  expect(realConsoleErrors()).toEqual([]);
});

// #233 review round 2: a box that lists no ASIO driver offers no ASIO
// output (a row with an empty driver select would only be refused).
test("a box with no ASIO driver offers no ASIO output, and says why (#233)", async ({ page }) => {
  await page.route("**/api/v1/audio/asio-drivers", (route) => route.fulfill({ json: { drivers: [] } }));
  try {
    await openSettings(page);
    const add = page.locator('[data-testid="audio-outputs-add-asio"]');
    await expect(add).toHaveAttribute("title", "V systéme nie je žiadny ovládač ASIO", { timeout: 10000 });
    await expect(add).toBeDisabled();
    await expect(page.locator('[data-testid="audio-outputs-add-vban"]')).toBeEnabled();
  } finally {
    await page.unroute("**/api/v1/audio/asio-drivers");
  }
  expect(realConsoleErrors()).toEqual([]);
});

// #233 review round 4: right after an open the servo has measured no
// window yet and the server reads the latency 0 — the row says it is being
// measured, never "0 ms".
test("a running ASIO output whose latency is not measured yet says so (#233)", async ({ page, request }) => {
  const stored = JSON.stringify([
    { id: "out-1", name: "DVS", type: "asio", asio: { driver: "Dante Virtual Soundcard (x64)", channels: [0, 1] } },
  ]);
  const seeded = await request.patch("/api/v1/settings", { data: { audio_outputs_stamp: stored } });
  expect(seeded.status()).toBe(204);
  const measuring = await request.post("/__mock/asio-measuring", { data: { ids: ["out-1"] } });
  expect(measuring.status()).toBe(200);
  await openSettings(page);
  await expect(page.locator('[data-testid="audio-output-state"]')).toHaveText(
    "beží · oneskorenie: meria sa · výpadky 0 · núdzové skoky 0",
    { timeout: 10000 },
  );
  expect(realConsoleErrors()).toEqual([]);
});

// #233 review round 4: a parked driver (a callback that never returned)
// promises no next try: only a restart of SongPlayer helps.
test("a parked ASIO driver says only a restart helps, with no next try (#233)", async ({ page, request }) => {
  const stored = JSON.stringify([
    { id: "out-1", name: "DVS", type: "asio", asio: { driver: "Dante Virtual Soundcard (x64)", channels: [0, 1] } },
  ]);
  const seeded = await request.patch("/api/v1/settings", { data: { audio_outputs_stamp: stored } });
  expect(seeded.status()).toBe(204);
  const held = await request.post("/__mock/asio-state", {
    data: {
      id: "out-1",
      reason_code: "parked",
      reason: "a driver callback did not return for 1 s: the driver is parked until SongPlayer restarts",
      // The server sends no retry for a parked driver (review round 5); a
      // retry here pins the dashboard's own guard (`asio_waiting_text`).
      retry_in_s: 60,
    },
  });
  expect(held.status()).toBe(200);
  await openSettings(page);
  await expect(page.locator('[data-testid="audio-output-state"]')).toHaveText(
    "čaká · ovládač zamrzol — pomôže len reštart MediaPlayera",
    { timeout: 10000 },
  );
  expect(realConsoleErrors()).toEqual([]);
});

// #233 release review: the save re-reads the settings right before its PATCH
// and never overwrites what changed on the server since the load; the rate
// goes only when it changed; nothing is saved while the old VBAN keys wait
// for their migration; a number field that is no whole number is refused;
// "Uložené" goes at the next edit; a waiting VBAN row reads its reason in
// Slovak. ("Odobrať" removing ONE row of a repeated id is the unit test of
// `sp_core::audio_outputs_save::remove_one`: a keyed list of duplicate ids
// is no state the page renders reliably.)

const CHANGED =
  "Výstupy sa medzičasom zmenili na serveri — obnovte stránku (F5) a upravte ich znova";

async function storedOutputs(request: APIRequestContext) {
  const all = await (await request.get("/api/v1/settings")).json();
  return JSON.parse(all.audio_outputs_stamp || "[]") as { id: string; name: string; delay_ms: number }[];
}

test("a list changed on the server since the page loaded is never overwritten (#233 release review)", async ({
  page,
  request,
}) => {
  const seeded = await request.patch("/api/v1/settings", { data: { audio_outputs_stamp: TWO } });
  expect(seeded.status()).toBe(204);
  const patches = settingsPatches(page);
  await openSettings(page);
  const rows = page.locator('[data-testid="audio-output-row"]');
  await expect(rows).toHaveCount(2);
  // Elsewhere (the main session's API), after the page loaded: PP's DVS entry.
  const three = JSON.stringify([
    ...JSON.parse(TWO),
    {
      id: "out-3",
      name: "DVS",
      type: "asio",
      enabled: true,
      rate: "network",
      delay_ms: 0,
      asio: { driver: "Dante Virtual Soundcard (x64)", channels: [0, 1] },
    },
  ]);
  expect((await request.patch("/api/v1/settings", { data: { audio_outputs_stamp: three } })).status()).toBe(204);
  await rows.nth(1).locator('[data-testid="audio-output-name"]').fill("lv1 nový");
  await page.locator('[data-testid="audio-outputs-save"]').click();
  await expect(page.locator('[data-testid="audio-outputs-message"]')).toHaveText(CHANGED);
  expect(patches, "the page sent nothing").toHaveLength(0);
  expect((await storedOutputs(request)).map((e) => e.id)).toEqual(["out-1", "out-2", "out-3"]);
  expect(realConsoleErrors()).toEqual([]);
});

test("an untouched network rate is not sent, a rate set elsewhere stays; a changed one is sent (#233 release review)", async ({
  page,
  request,
}) => {
  const patches = settingsPatches(page);
  await openSettings(page);
  await page.locator('[data-testid="audio-outputs-add-vban"]').click();
  const row = page.locator('[data-testid="audio-output-row"]');
  await row.locator('[data-testid="audio-output-vban-host"]').fill("dev1.lan");
  await page.locator('[data-testid="audio-outputs-save"]').click();
  await expect(page.locator('[data-testid="audio-outputs-message"]')).toHaveText("Uložené");
  expect(Object.keys(patches[0])).toEqual(["audio_outputs_stamp"]);
  // A rate set elsewhere meanwhile survives a save that did not touch it.
  expect((await request.patch("/api/v1/settings", { data: { audio_network_rate: "96000" } })).status()).toBe(204);
  await row.locator('[data-testid="audio-output-name"]').fill("dev1");
  await page.locator('[data-testid="audio-outputs-save"]').click();
  await expect(page.locator('[data-testid="audio-outputs-message"]')).toHaveText("Uložené");
  expect(Object.keys(patches[1])).toEqual(["audio_outputs_stamp"]);
  const all = await (await request.get("/api/v1/settings")).json();
  expect(all.audio_network_rate).toBe("96000");
  // A fresh page that changes the rate sends it.
  await page.reload();
  await openSettings(page);
  await expect(page.locator('[data-testid="settings-audio-network-rate"]')).toHaveValue("96000");
  await page.locator('[data-testid="settings-audio-network-rate"]').selectOption("88200");
  await page.locator('[data-testid="audio-outputs-save"]').click();
  await expect(page.locator('[data-testid="audio-outputs-message"]')).toHaveText("Uložené");
  expect(Object.keys(patches[2]).sort()).toEqual(["audio_network_rate", "audio_outputs_stamp"]);
  expect(patches[2]["audio_network_rate"]).toBe("88200");
  expect(realConsoleErrors()).toEqual([]);
});

test("nothing is saved while the old VBAN keys wait for their migration (#233 release review)", async ({
  page,
  request,
}) => {
  const seeded = await request.patch("/api/v1/settings", {
    data: { vban_enabled: "true", vban_targets: "fohabl.lan:6980" },
  });
  expect(seeded.status()).toBe(204);
  const patches = settingsPatches(page);
  await openSettings(page);
  await page.locator('[data-testid="audio-outputs-add-vban"]').click();
  await page.locator('[data-testid="audio-output-vban-host"]').fill("dev1.lan");
  await page.locator('[data-testid="audio-outputs-save"]').click();
  await expect(page.locator('[data-testid="audio-outputs-message"]')).toHaveText(
    "Výstupy sa ešte prenášajú zo starých nastavení — skúste uložiť o pár sekúnd",
  );
  expect(patches).toHaveLength(0);
  const all = await (await request.get("/api/v1/settings")).json();
  expect(all.audio_outputs_stamp).toBeUndefined();
  expect(realConsoleErrors()).toEqual([]);
});

test("a delay that is no number and a channel that is no whole one are refused in Slovak, never stored as 0 (#233 release review)", async ({
  page,
}) => {
  const patches = settingsPatches(page);
  await openSettings(page);
  await page.locator('[data-testid="audio-outputs-add-vban"]').click();
  const rows = page.locator('[data-testid="audio-output-row"]');
  await rows.nth(0).locator('[data-testid="audio-output-vban-host"]').fill("dev1.lan");
  await rows.nth(0).locator('[data-testid="audio-output-delay"]').fill("40");
  await rows.nth(0).locator('[data-testid="audio-output-delay"]').fill("");
  await page.locator('[data-testid="audio-outputs-save"]').click();
  await expect(page.locator('[data-testid="audio-outputs-message"]')).toHaveText(
    "Výstup 1 (out-1): pole „oneskorenie“ nie je číslo",
  );
  expect(patches).toHaveLength(0);
  await rows.nth(0).locator('[data-testid="audio-output-delay"]').fill("25");
  await expect(page.locator('[data-testid="audio-outputs-add-asio"]')).toBeEnabled();
  await page.locator('[data-testid="audio-outputs-add-asio"]').click();
  await rows.nth(1).locator('[data-testid="audio-output-asio-left"]').fill("");
  await page.locator('[data-testid="audio-outputs-save"]').click();
  await expect(page.locator('[data-testid="audio-outputs-message"]')).toHaveText(
    "Výstup 2 (out-2): pole „kanály“ nie je celé číslo",
  );
  expect(patches).toHaveLength(0);
  await rows.nth(1).locator('[data-testid="audio-output-asio-left"]').fill("3");
  await page.locator('[data-testid="audio-outputs-save"]').click();
  await expect(page.locator('[data-testid="audio-outputs-message"]')).toHaveText("Uložené");
  const saved = JSON.parse(patches[0]["audio_outputs_stamp"] as string);
  expect(saved[0].delay_ms).toBe(25);
  expect(saved[1].asio.channels).toEqual([2, 1]);
  expect(realConsoleErrors()).toEqual([]);
});

test("a removed row's unreadable field does not refuse the new row that takes its id (#233 release review)", async ({
  page,
}) => {
  const patches = settingsPatches(page);
  await openSettings(page);
  const rows = page.locator('[data-testid="audio-output-row"]');
  await page.locator('[data-testid="audio-outputs-add-vban"]').click();
  await rows.nth(0).locator('[data-testid="audio-output-delay"]').fill("");
  await rows.nth(0).locator('[data-testid="audio-output-remove"]').click();
  await expect(rows).toHaveCount(0);
  // Nothing stored and no row: the new row is out-1 again.
  await page.locator('[data-testid="audio-outputs-add-vban"]').click();
  await expect(rows.nth(0)).toHaveAttribute("data-id", "out-1");
  await rows.nth(0).locator('[data-testid="audio-output-vban-host"]').fill("dev1.lan");
  await page.locator('[data-testid="audio-outputs-save"]').click();
  await expect(page.locator('[data-testid="audio-outputs-message"]')).toHaveText("Uložené");
  expect(JSON.parse(patches[0]["audio_outputs_stamp"] as string)[0].delay_ms).toBe(85);
  expect(realConsoleErrors()).toEqual([]);
});

test("Uložené goes away at the next edit (#233 release review)", async ({ page }) => {
  await openSettings(page);
  await page.locator('[data-testid="audio-outputs-add-vban"]').click();
  const row = page.locator('[data-testid="audio-output-row"]');
  await row.locator('[data-testid="audio-output-vban-host"]').fill("dev1.lan");
  await page.locator('[data-testid="audio-outputs-save"]').click();
  const message = page.locator('[data-testid="audio-outputs-message"]');
  await expect(message).toHaveText("Uložené");
  await row.locator('[data-testid="audio-output-name"]').fill("dev1 zmenený");
  await expect(message).toHaveText("");
  expect(realConsoleErrors()).toEqual([]);
});

test("a waiting VBAN output reads its reason in Slovak (#233 release review)", async ({ page, request }) => {
  const seeded = await request.patch("/api/v1/settings", { data: { audio_outputs_stamp: TWO } });
  expect(seeded.status()).toBe(204);
  await request.post("/__mock/vban-state", {
    data: { id: "out-2", reason_code: "unresolved", reason: "failed to lookup address information" },
  });
  await openSettings(page);
  const state = page.locator('[data-testid="audio-output-row"]').nth(1).locator('[data-testid="audio-output-state"]');
  await expect(state).toHaveText("čaká · cieľ sa nedá preložiť na adresu", { timeout: 10000 });
  await expect(state).toHaveAttribute("title", "Hlásenie servera: failed to lookup address information");
  expect(realConsoleErrors()).toEqual([]);
});

// #233 (the owner, 8.10.2026): "chýba mi resample informácia" — a running
// ASIO output shows how hard its resampling works, in Slovak, each figure
// with its own tooltip: the conversion, the card's clock against
// SongPlayer's (and the lock), the correction and its sign, the offset the
// ratio drains and its time left, the hard re-centres and the last one.

const DVS_ENTRY = JSON.stringify([
  { id: "out-1", name: "DVS", type: "asio", asio: { driver: "Dante Virtual Soundcard (x64)", channels: [0, 1] } },
]);

async function seedAsio(request: APIRequestContext, networkRate: string) {
  const seeded = await request.patch("/api/v1/settings", {
    data: { audio_outputs_stamp: DVS_ENTRY, audio_network_rate: networkRate },
  });
  expect(seeded.status()).toBe(204);
}

function chip(page: Page, key: string) {
  return page.locator('[data-testid="audio-output-row"]').first().locator(`[data-testid="${key}"]`);
}

test("a running ASIO output shows its resampling in Slovak, each figure with a tooltip (#233)", async ({
  page,
  request,
}) => {
  await seedAsio(request, "96000");
  await openSettings(page);
  await expect(page.locator('[data-testid="audio-output-state"]')).toHaveText(
    "beží · oneskorenie 85 ms · výpadky 0 · núdzové skoky 0",
    { timeout: 10000 },
  );
  for (const [key, text] of [
    ["asio-conversion", "48 → 96 kHz"],
    ["asio-card", "karta +0,4 ppm voči MediaPlayeru (odhad zamknutý)"],
    ["asio-correction", "korekcia +0,4 ppm (pridáva vzorky)"],
    ["asio-slew", "oneskorenie v cieli"],
  ]) {
    await expect(chip(page, key)).toHaveText(text);
  }
  for (const key of [
    "asio-latency",
    "asio-underruns",
    "asio-faults",
    "asio-conversion",
    "asio-card",
    "asio-correction",
    "asio-slew",
  ]) {
    await expect(chip(page, key), key).toHaveAttribute("title", /\S{10,}/);
  }
  await expect(chip(page, "asio-last-fault")).toHaveCount(0);
  expect(realConsoleErrors()).toEqual([]);
});

test("a block that did not come in time shows on the row, the lag it left on the slew chip (#289)", async ({
  page,
  request,
}) => {
  await seedAsio(request, "96000");
  const set = await request.post("/__mock/asio-resampling", {
    data: { id: "out-1", late_blocks: 1, offset_ms: 235.1, slew_eta_s: 850 },
  });
  expect(set.status()).toBe(200);
  await openSettings(page);
  await expect(page.locator('[data-testid="audio-output-state"]')).toHaveText(
    "beží · oneskorenie 85 ms · výpadky 0 · núdzové skoky 0 · oneskorené bloky 1",
    { timeout: 10000 },
  );
  await expect(chip(page, "asio-late-blocks")).toHaveAttribute("title", /neprišiel včas/);
  await expect(chip(page, "asio-slew")).toHaveText("dorovnáva odchýlku +235,1 ms · ešte asi 14 min");
  expect(realConsoleErrors()).toEqual([]);
});

test("while the ratio drains an offset and after a hard re-centre, the row says so (#233)", async ({
  page,
  request,
}) => {
  await seedAsio(request, "96000");
  const set = await request.post("/__mock/asio-resampling", {
    data: {
      id: "out-1",
      rate_ppm: -0.83,
      locked: false,
      ppm: -0.66,
      offset_ms: 12.34,
      slew_eta_s: 44.6,
      underruns: 3,
      hard_recentres: 2,
      last_hard_recentre: { cause: "deficit", ms: 65.04, lateness_ms: -60, ago_s: 185 },
      resyncs: 5,
    },
  });
  expect(set.status()).toBe(200);
  await openSettings(page);
  await expect(page.locator('[data-testid="audio-output-state"]')).toHaveText(
    "beží · oneskorenie 85 ms · výpadky 3 · núdzové skoky 2 · resynchronizácie ovládača 5",
    { timeout: 10000 },
  );
  await expect(chip(page, "asio-resyncs")).toHaveAttribute("title", /požiadal o resynchronizáciu/);
  for (const [key, text] of [
    ["asio-card", "karta voči MediaPlayeru: odhad sa ešte meria"],
    ["asio-correction", "korekcia −0,7 ppm (uberá vzorky)"],
    ["asio-slew", "dorovnáva odchýlku +12,3 ms · ešte asi 45 s"],
    ["asio-last-fault", "posledný núdzový skok pred 3 min: +65,0 ms (v zásobníku chýbal zvuk)"],
  ]) {
    await expect(chip(page, key)).toHaveText(text);
  }
  await expect(chip(page, "asio-last-fault")).toHaveAttribute(
    "title",
    /Blok programu vtedy prišiel −60,0 ms po svojej hranici\./,
  );
  expect(realConsoleErrors()).toEqual([]);
});

test("an ASIO driver at the program's 48 kHz converts nothing (#233)", async ({ page, request }) => {
  await seedAsio(request, "48000");
  await openSettings(page);
  await expect(chip(page, "asio-conversion")).toHaveText("48 kHz bez prevodu", { timeout: 10000 });
  expect(realConsoleErrors()).toEqual([]);
});

test("a Dante output: starts off, needs its address, saves and reloads as saved (#285)", async ({
  page,
}) => {
  const patches = settingsPatches(page);
  await openSettings(page);
  await page.locator('[data-testid="audio-outputs-add-dante"]').click();
  await expect(page.locator('[data-testid="audio-outputs-add-dante"]')).toBeDisabled();
  const row = page.locator('[data-testid="audio-output-row"]');
  await expect(row.locator('[data-testid="audio-output-type"]')).toHaveText("Dante");
  await expect(row.locator('[data-testid="audio-output-enabled"]')).not.toBeChecked();
  await expect(row.locator('[data-testid="audio-output-dante-device"]')).toHaveValue("SongPlayer");
  await expect(row.locator('[data-testid="audio-output-asio-driver"]')).toHaveCount(0);
  await page.locator('[data-testid="audio-outputs-save"]').click();
  await expect(page.locator('[data-testid="audio-outputs-message"]')).toContainText("IPv4");
  expect(patches).toEqual([]);
  await row.locator('[data-testid="audio-output-dante-ip"]').fill("10.77.9.210");
  await page.locator('[data-testid="audio-outputs-save"]').click();
  await expect(page.locator('[data-testid="audio-outputs-message"]')).toHaveText("Uložené");
  const saved = JSON.parse(patches[patches.length - 1].audio_outputs_stamp);
  expect(saved).toEqual([
    {
      id: "out-1",
      name: "Dante",
      type: "dante",
      enabled: false,
      rate: "network",
      delay_ms: 85,
      dante: { device: "SongPlayer", ip: "10.77.9.210" },
    },
  ]);
  await page.reload();
  await expect(page.locator('[data-testid="audio-output-dante-ip"]')).toHaveValue("10.77.9.210");
  expect(realConsoleErrors()).toEqual([]);
});

const DANTE_ENTRY = JSON.stringify([
  { id: "out-1", name: "Dante", type: "dante", dante: { device: "SongPlayer", ip: "10.77.9.210" } },
]);

test("a Dante output names its network adapter instead of an address (#382)", async ({
  page,
  request,
}) => {
  const seeded = await request.patch("/api/v1/settings", { data: { audio_outputs_stamp: DANTE_ENTRY } });
  expect(seeded.status()).toBe(204);
  const patches = settingsPatches(page);
  await openSettings(page);
  const nic = page.locator('[data-testid="audio-output-dante-nic"]');
  const ip = page.locator('[data-testid="audio-output-dante-ip"]');
  const save = async () => {
    await page.locator('[data-testid="audio-outputs-save"]').click();
    await expect(page.locator('[data-testid="audio-outputs-message"]')).toHaveText("Uložené");
    return JSON.parse(patches[patches.length - 1].audio_outputs_stamp)[0].dante;
  };
  // An entry stored before #382 has no adapter, and the name needs no address.
  await expect(nic).toHaveValue("");
  await expect(ip).toHaveValue("10.77.9.210");
  await nic.fill("Dante70");
  await ip.fill("");
  expect(await save()).toEqual({ device: "SongPlayer", ip: "", nic: "Dante70" });
  await page.reload();
  await expect(nic).toHaveValue("Dante70");
  await expect(ip).toHaveValue("");
  // Without the name the address is needed again, and no empty name is kept.
  await nic.fill("");
  await page.locator('[data-testid="audio-outputs-save"]').click();
  await expect(page.locator('[data-testid="audio-outputs-message"]')).toContainText("IPv4");
  await ip.fill("10.77.9.210");
  expect(await save()).toEqual({ device: "SongPlayer", ip: "10.77.9.210" });
  expect(realConsoleErrors()).toEqual([]);
});

test("a Dante output without its adapter's address says it starts by itself (#382)", async ({
  page,
  request,
}) => {
  const entry = { id: "out-1", name: "Dante", type: "dante", dante: { device: "SongPlayer", nic: "Dante70" } };
  const seeded = await request.patch("/api/v1/settings", {
    data: { audio_outputs_stamp: JSON.stringify([entry]) },
  });
  expect(seeded.status()).toBe(204);
  const held = await request.post("/__mock/asio-state", {
    data: { id: "out-1", reason_code: "no_address", reason: "no IPv4 address yet", retry_in_s: 2 },
  });
  expect(held.ok()).toBe(true);
  await openSettings(page);
  await expect(page.locator('[data-testid="audio-output-state"]')).toContainText(
    "sieťový adaptér Dante zatiaľ nemá adresu IP — výstup sa spustí sám, keď ju dostane",
    { timeout: 10000 },
  );
  expect(realConsoleErrors()).toEqual([]);
});

test("a running Dante output reads as Dante, with the stack's figures (#285)", async ({
  page,
  request,
}) => {
  const seeded = await request.patch("/api/v1/settings", {
    data: { audio_outputs_stamp: DANTE_ENTRY, audio_network_rate: "96000" },
  });
  expect(seeded.status()).toBe(204);
  await openSettings(page);
  for (const [key, text] of [
    ["dante-clock", "hodiny Dante v poriadku"],
    ["dante-flows", "prúdy 1"],
    ["dante-late", "paket neskoro max +0,4 ms · odoslanie max +0,1 ms"],
    ["asio-card", "sieť Dante +0,4 ppm voči MediaPlayeru (odhad zamknutý)"],
  ]) {
    await expect(chip(page, key)).toHaveText(text, { timeout: 10000 });
  }
  const row = page.locator('[data-testid="audio-output-row"]').first();
  await expect(row).not.toContainText("karta");
  await expect(row).not.toContainText("ovládač");
  await expect(chip(page, "asio-card")).not.toHaveAttribute("title", /kart/);
  // #285: the device converts the program's 48 kHz to the network's rate,
  // although the worker itself hands it 48 kHz.
  await expect(chip(page, "asio-conversion")).toHaveText("48 → 96 kHz (prevádza zariadenie Dante)");
  await expect(chip(page, "asio-conversion")).toHaveAttribute("title", /zariadenie Dante/);
  await expect(chip(page, "asio-conversion")).not.toHaveAttribute("title", /kart|ovládač|ASIO/);
  expect(realConsoleErrors()).toEqual([]);
});

test("a Dante output on a 48 kHz network converts nothing (#285)", async ({ page, request }) => {
  const seeded = await request.patch("/api/v1/settings", {
    data: { audio_outputs_stamp: DANTE_ENTRY, audio_network_rate: "48000" },
  });
  expect(seeded.status()).toBe(204);
  await openSettings(page);
  await expect(chip(page, "asio-conversion")).toHaveText("48 kHz bez prevodu", { timeout: 10000 });
  await expect(chip(page, "asio-conversion")).toHaveAttribute("title", /nič sa neprevádza/);
  expect(realConsoleErrors()).toEqual([]);
});

test("a waiting Dante output says why, in Dante's words (#285)", async ({ page, request }) => {
  const seeded = await request.patch("/api/v1/settings", {
    data: { audio_outputs_stamp: DANTE_ENTRY },
  });
  expect(seeded.status()).toBe(204);
  const held = await request.post("/__mock/asio-state", {
    data: { id: "out-1", reason_code: "failed", reason: "the address is taken", retry_in_s: 10 },
  });
  expect(held.ok()).toBe(true);
  await openSettings(page);
  await expect(page.locator('[data-testid="audio-output-state"]')).toContainText(
    "chyba zariadenia Dante · ďalší pokus o 10 s",
    { timeout: 10000 },
  );
});
