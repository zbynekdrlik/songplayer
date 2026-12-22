import { test, expect, type Page } from "@playwright/test";
import { commitSettings, openCategory, submitSettings } from "./settings-save";

// #405: this PC's name on the rig (dcontroller's Map joins a machine's
// services by it). Nastavenia "Pripojenia" holds the field: saved on change
// and read back after a reload, a name the server would refuse is refused in
// Slovak and nothing is sent, and a save that did not touch it sends nothing
// of it, nor the program transition, which dcontroller sets too. Zero console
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

// Wait until the LOADED settings are in the page (`sp-ui-frontend.md`).
async function openConnections(page: Page) {
  await page.goto("/");
  await page.locator('[data-testid="nav-settings"]').click();
  await openCategory(page, "connections");
  await expect(page.getByTestId("settings-rig-machine")).toBeVisible({ timeout: 10000 });
  await expect(page.getByTestId("settings-gemini-model")).toHaveValue("gemini-2.5-flash", {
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

async function stored(page: Page): Promise<Record<string, string>> {
  return (await (await page.request.get("/api/v1/settings")).json()) as Record<string, string>;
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

test("the machine's rig name is saved on change and read back after a reload (#405)", async ({ page }) => {
  const patches = settingsPatches(page);
  await openConnections(page);
  const box = page.getByTestId("settings-rig-machine");
  await expect(box).toContainText("Počítač v rigu (dcontroller)");
  const name = page.getByTestId("settings-rig-machine-name");
  await expect(name).toHaveValue("");

  await name.click();
  await name.fill("resolume-snv");
  await commitSettings(page);
  expect(patches).toHaveLength(1);
  expect(patches[0].rig_machine_name).toBe("resolume-snv");
  expect((await stored(page)).rig_machine_name).toBe("resolume-snv");

  await openConnections(page);
  await expect(page.getByTestId("settings-rig-machine-name")).toHaveValue("resolume-snv");
  expect(realConsoleErrors()).toEqual([]);
});

test("a name the server would refuse is refused in Slovak and nothing is sent (#405)", async ({ page }) => {
  const patches = settingsPatches(page);
  await openConnections(page);
  const name = page.getByTestId("settings-rig-machine-name");
  await name.click();
  await name.fill("Resolume SNV");
  await expect(page.getByTestId("settings-rig-machine-error")).toContainText("Názov počítača má 1 až 63 znakov");
  await name.blur();
  await expect(page.getByTestId("settings-save-status")).toContainText("Názov počítača má 1 až 63 znakov");
  expect(patches).toHaveLength(0);
  expect((await stored(page)).rig_machine_name ?? "").toBe("");
  expect(realConsoleErrors()).toEqual([]);
});

test("a save that changed neither never puts back a name or a transition set elsewhere (#405)", async ({
  page,
  request,
}) => {
  await request.patch("/api/v1/settings", {
    data: { rig_machine_name: "old-name", program_transition: "fade", program_transition_ms: "700" },
  });
  const patches = settingsPatches(page);
  await openConnections(page);
  await expect(page.getByTestId("settings-rig-machine-name")).toHaveValue("old-name");
  // dcontroller changes the transition, another tab the name, while the page is open.
  await request.patch("/api/v1/settings", {
    data: { rig_machine_name: "new-name", program_transition: "cut", program_transition_ms: "900" },
  });
  await submitSettings(page);
  expect(patches).toHaveLength(1);
  for (const key of ["rig_machine_name", "program_transition", "program_transition_ms"]) {
    expect(patches[0]).not.toHaveProperty(key);
  }
  const now = await stored(page);
  expect([now.rig_machine_name, now.program_transition, now.program_transition_ms]).toEqual(["new-name", "cut", "900"]);
  expect(realConsoleErrors()).toEqual([]);
});

test("a changed fade length never puts back a transition kind set elsewhere (#405)", async ({ page, request }) => {
  await request.patch("/api/v1/settings", {
    data: { program_transition: "fade", program_transition_ms: "700" },
  });
  const patches = settingsPatches(page);
  await openConnections(page);
  await openCategory(page, "program");
  const ms = page.getByTestId("settings-program-transition-ms");
  await expect(ms).toHaveValue("700");
  // dcontroller makes it a cut while the page is open.
  await request.patch("/api/v1/settings", { data: { program_transition: "cut" } });
  await ms.click();
  await ms.fill("500");
  await commitSettings(page);
  expect(patches).toHaveLength(1);
  expect(patches[0]).not.toHaveProperty("program_transition");
  const now = await stored(page);
  expect([now.program_transition, now.program_transition_ms]).toEqual(["cut", "500"]);
  expect(realConsoleErrors()).toEqual([]);
});
