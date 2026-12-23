import { test, expect, type Page } from "@playwright/test";
import { commitSettings, openCategory } from "./settings-save";

// #403: a gain per program OUTPUT. Nastavenia "Zvukové výstupy": each row's
// "Zisk (dB)" is saved with the list ("Uložiť výstupy"), survives a reload
// and shows on GET /api/v1/program `outputs[i].gain_db`; a gain out of
// range is refused in Slovak before anything is sent. The NDI SP-program
// audio's own gain is a field of the form (saved on change), read back on
// `ndi.gain_db`. Zero console errors is each test's last assertion.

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

const ONE_OUTPUT = JSON.stringify([
  { id: "out-1", name: "FOH", type: "vban", vban: { host: "fohabl.lan", port: 6980 } },
]);

// Wait until the LOADED settings are in the page (`sp-ui-frontend.md`).
async function openOutputs(page: Page) {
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

test("an output's gain is edited, saved with the list, and read back after a reload (#403)", async ({
  page,
  request,
}) => {
  const seeded = await request.patch("/api/v1/settings", { data: { audio_outputs_stamp: ONE_OUTPUT } });
  expect(seeded.status()).toBe(204);
  const patches = settingsPatches(page);
  await openOutputs(page);
  const row = page.locator('[data-testid="audio-output-row"][data-id="out-1"]');
  const gain = row.locator('[data-testid="audio-output-gain"]');
  await expect(gain).toHaveValue("0");
  const label = row.locator('label:has([data-testid="audio-output-gain"])');
  await expect(label).toContainText("Zisk (dB)");
  await expect(label).toHaveAttribute("title", /systém pripojený na tento výstup/);

  await gain.fill("-20.5");
  await page.locator('[data-testid="audio-outputs-save"]').click();
  await expect(page.locator('[data-testid="audio-outputs-message"]')).toHaveText("Uložené");
  expect(patches).toHaveLength(1);
  const sent = JSON.parse(String(patches[0].audio_outputs_stamp));
  expect(sent[0].gain_db).toBe(-20.5);

  const program = await (await request.get("/api/v1/program")).json();
  expect(program.outputs[0].gain_db).toBe(-20.5);

  await openOutputs(page);
  await expect(
    page.locator('[data-testid="audio-output-row"][data-id="out-1"] [data-testid="audio-output-gain"]'),
  ).toHaveValue("-20.5");
  expect(realConsoleErrors()).toEqual([]);
});

test("a gain out of range is refused in Slovak and nothing is sent (#403)", async ({ page, request }) => {
  await request.patch("/api/v1/settings", { data: { audio_outputs_stamp: ONE_OUTPUT } });
  const patches = settingsPatches(page);
  await openOutputs(page);
  const gain = page.locator('[data-testid="audio-output-row"][data-id="out-1"] [data-testid="audio-output-gain"]');
  await gain.fill("13");
  await page.locator('[data-testid="audio-outputs-save"]').click();
  await expect(page.locator('[data-testid="audio-outputs-message"]')).toHaveText(
    "Výstup 1 (out-1): pole „zisk“ musí byť číslo od −60 do +12 dB",
  );
  expect(patches).toHaveLength(0);
  const program = await (await request.get("/api/v1/program")).json();
  expect(program.outputs[0].gain_db).toBe(0);
  expect(realConsoleErrors()).toEqual([]);
});

test("the NDI SP-program audio gain is saved on change and read back after a reload (#403)", async ({
  page,
  request,
}) => {
  const patches = settingsPatches(page);
  await openOutputs(page);
  const box = page.locator('[data-testid="settings-program-ndi-gain"]');
  await expect(box).toContainText("Zisk zvuku NDI SP-program (dB)");
  await expect(box).toContainText("systémy, ktoré berú NDI SP-program");
  const input = page.locator('[data-testid="settings-program-ndi-gain-input"]');
  await expect(input).toHaveValue("0");
  let program = await (await request.get("/api/v1/program")).json();
  expect(program.ndi.gain_db).toBe(0);

  await input.fill("-12");
  await commitSettings(page);
  expect(patches.some((p) => p.program_ndi_gain_db === "-12")).toBe(true);
  program = await (await request.get("/api/v1/program")).json();
  expect(program.ndi.gain_db).toBe(-12);

  await openOutputs(page);
  await expect(page.locator('[data-testid="settings-program-ndi-gain-input"]')).toHaveValue("-12");
  expect(realConsoleErrors()).toEqual([]);
});

// #403 review: a number input reports unreadable text ("-", "1e") as "", and
// "" stored is 0 dB, so a stored −20 dB would jump +20 dB. A blank NDI gain
// is refused in Slovak, the form's save is blocked, nothing changes.
test("a blank NDI gain is refused in Slovak and never saved as 0 dB (#403)", async ({
  page,
  request,
}) => {
  const seeded = await request.patch("/api/v1/settings", { data: { program_ndi_gain_db: "-20" } });
  expect(seeded.status()).toBe(204);
  const patches = settingsPatches(page);
  await openOutputs(page);
  const input = page.locator('[data-testid="settings-program-ndi-gain-input"]');
  await expect(input).toHaveValue("-20");
  await input.fill("");
  await page.evaluate(() => (document.activeElement as HTMLElement | null)?.blur());
  const refusal = "Zisk zvuku NDI SP-program musí byť číslo od −60 do +12 dB";
  await expect(page.locator('[data-testid="settings-program-ndi-gain-error"]')).toHaveText(refusal);
  await expect(page.getByTestId("settings-save-status")).toHaveText(refusal);
  expect(patches).toHaveLength(0);
  const program = await (await request.get("/api/v1/program")).json();
  expect(program.ndi.gain_db).toBe(-20);
  expect(realConsoleErrors()).toEqual([]);
});

test("the server's rules refuse a bad NDI gain (#403)", async ({ request }) => {
  for (const bad of ["13", "abc"]) {
    const answer = await request.patch("/api/v1/settings", { data: { program_ndi_gain_db: bad } });
    expect(answer.status()).toBe(400);
    expect(await answer.text()).toBe("program_ndi_gain_db must be a number of dB from -60 to 12");
  }
  const bad = JSON.stringify([
    { id: "out-1", name: "a", type: "vban", gain_db: "-6", vban: { host: "h", port: 6980 } },
  ]);
  const answer = await request.patch("/api/v1/settings", { data: { audio_outputs_stamp: bad } });
  expect(answer.status()).toBe(400);
  expect(await answer.text()).toBe("entry 1 (id out-1): gain_db has the wrong type");
});
