import { test, expect, type Page } from "@playwright/test";
import { commitSettings, openCategory } from "./settings-save";

// #404: the node's own HTTPS on :443. Nastavenia "Pripojenia" holds its public
// name, the Cloudflare token its certificate is asked with (a secret: only
// ever shown as the mask) and one Slovak state line, read from
// `GET /api/v1/status` `web_tls` every 5 s. A value the server would refuse is
// refused in Slovak and nothing is sent. The share page, opened on a plain
// http address, names that same address with a link. Runs against the mock
// (`/__mock/web-tls {…}` sets the state's fields). Zero console errors is each
// test's last assertion.

const MASK = "********";
const NAME = "spsnv.example.org";
const TOKEN = "example-acme-token-for-tests";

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

// Wait until the LOADED settings are in the page (`sp-ui-frontend.md`).
async function openConnections(page: Page) {
  await page.goto("/settings");
  await openCategory(page, "connections");
  await expect(page.getByTestId("settings-web-tls")).toBeVisible({ timeout: 10_000 });
  await expect(page.getByTestId("settings-gemini-model")).toHaveValue("gemini-2.5-flash", {
    timeout: 10_000,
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

/** Unix seconds as the line names them, read by the PAGE's own zone. */
async function local(page: Page, seconds: number): Promise<{ day: string; time: string }> {
  return page.evaluate((s) => {
    const d = new Date(s * 1000);
    const two = (n: number) => String(n).padStart(2, "0");
    return {
      day: `${d.getDate()}.${d.getMonth() + 1}.`,
      time: `${two(d.getHours())}:${two(d.getMinutes())}`,
    };
  }, seconds);
}

const webTls = async (request: import("@playwright/test").APIRequestContext) =>
  (await (await request.get("/api/v1/status")).json()).web_tls;

test("the name and the token are saved, the token only ever reads as the mask (#404)", async ({
  page,
  request,
}) => {
  const patches = settingsPatches(page);
  await openConnections(page);
  const state = page.getByTestId("settings-web-tls-state");
  await expect(state).toHaveText("HTTPS: vypnuté — názov nie je nastavený");

  const name = page.getByTestId("settings-web-tls-name");
  await expect(name).toHaveValue("");
  await name.fill(NAME);
  await commitSettings(page);
  expect(patches.at(-1)?.web_tls_name).toBe(NAME);
  expect(patches.at(-1)).not.toHaveProperty("acme_cf_token");
  await expect(state).toHaveText(
    `HTTPS: https://${NAME} čaká — chýba token Cloudflare pre certifikát`,
    { timeout: 10_000 },
  );

  const token = page.getByTestId("settings-web-tls-token");
  await expect(token).toHaveAttribute("type", "password");
  await token.fill(TOKEN);
  await commitSettings(page);
  expect(patches.at(-1)?.acme_cf_token).toBe(TOKEN);
  expect(patches.at(-1)).not.toHaveProperty("web_tls_name");
  const status = await webTls(request);
  expect(status.state).toBe("serving");
  const end = await local(page, status.not_after);
  await expect(state).toHaveText(`HTTPS: https://${NAME} beží, certifikát platí do ${end.day}`, {
    timeout: 10_000,
  });

  const stored = await (await request.get("/api/v1/settings")).json();
  expect(stored.web_tls_name).toBe(NAME);
  expect(stored.acme_cf_token).toBe(MASK);
  await openConnections(page);
  await expect(page.getByTestId("settings-web-tls-name")).toHaveValue(NAME);
  await expect(page.getByTestId("settings-web-tls-token")).toHaveValue(MASK);

  // A cleared name switches it off again; the kept token is not sent.
  await page.getByTestId("settings-web-tls-name").fill("");
  await commitSettings(page);
  expect(patches.at(-1)?.web_tls_name).toBe("");
  expect(patches.at(-1)).not.toHaveProperty("acme_cf_token");
  await expect(page.getByTestId("settings-web-tls-state")).toHaveText(
    "HTTPS: vypnuté — názov nie je nastavený",
    { timeout: 10_000 },
  );
  expect(realConsoleErrors()).toEqual([]);
});

test("a name or a token the server would refuse is refused in Slovak, nothing is sent (#404)", async ({
  page,
  request,
}) => {
  const patches = settingsPatches(page);
  await openConnections(page);
  const error = page.getByTestId("settings-web-tls-error");
  const saved = page.getByTestId("settings-save-status");
  await expect(error).toHaveText("");
  const name = page.getByTestId("settings-web-tls-name");
  const nameRefusal =
    "Verejný názov musí byť jeden názov malými písmenami, napr. spsnv.newlevel.media — bez https://, portu a cesty";
  for (const bad of [`https://${NAME}`, `${NAME}:443`, "*.example.org", "example.org"]) {
    await name.fill(bad);
    await name.blur();
    await expect(error).toHaveText(nameRefusal);
    await expect(saved).toHaveText(nameRefusal);
  }
  await name.fill("");
  await commitSettings(page);
  await page.getByTestId("settings-web-tls-token").fill("short");
  await page.getByTestId("settings-web-tls-token").blur();
  const tokenRefusal = "Token Cloudflare má 20 až 256 znakov: písmená, číslice, _ alebo -";
  await expect(error).toHaveText(tokenRefusal);
  await expect(saved).toHaveText(tokenRefusal);
  const sent = patches.filter((p) => "web_tls_name" in p || "acme_cf_token" in p);
  expect(sent).toEqual([]);
  const stored = await (await request.get("/api/v1/settings")).json();
  expect(stored.web_tls_name ?? "").toBe("");
  expect(stored.acme_cf_token ?? "").toBe("");

  // The server's own rules, past the page.
  for (const [key, bad, why] of [
    ["web_tls_name", `https://${NAME}`, /^web_tls_name must be one lower-case host name/],
    ["web_tls_name", "10.77.9.201", /^web_tls_name must be one lower-case host name/],
    ["acme_cf_token", "short", /^acme_cf_token must be 20 to 256/],
  ] as const) {
    const answer = await request.patch("/api/v1/settings", { data: { [key]: bad } });
    expect(answer.status(), `${key} ${bad}`).toBe(400);
    expect(await answer.text()).toMatch(why);
  }
  expect(realConsoleErrors()).toEqual([]);
});

test("the line says why it does not serve and when it is tried again (#404)", async ({
  page,
  request,
}) => {
  const seeded = await request.patch("/api/v1/settings", {
    data: { web_tls_name: NAME, acme_cf_token: TOKEN },
  });
  expect(seeded.status()).toBe(204);
  const now = Math.floor(Date.now() / 1000);
  const next = now + 3600;
  const end = now + 10 * 86_400;
  await request.post("/__mock/web-tls", {
    data: {
      state: "serving_renewal_failed",
      not_after: end,
      last_error: "ACME order: API error: rate limited",
      next_attempt: next,
    },
  });
  await openConnections(page);
  const state = page.getByTestId("settings-web-tls-state");
  const at = await local(page, next);
  const until = await local(page, end);
  await expect(state).toHaveText(
    `HTTPS: https://${NAME} beží, certifikát platí do ${until.day}, ale obnova zlyhala, ďalší pokus ${at.day} ${at.time}`,
    { timeout: 10_000 },
  );
  await expect(state).toHaveAttribute("title", "ACME order: API error: rate limited");

  await request.post("/__mock/web-tls", {
    data: { state: "waiting", listening: false, last_error: "port 443 cannot be opened: in use" },
  });
  await expect(state).toHaveText(
    `HTTPS: https://${NAME} nebeží — port 443 sa nedá otvoriť, skúša sa každú minútu`,
    { timeout: 10_000 },
  );
  expect(realConsoleErrors()).toEqual([]);
});

test("the share page on a plain http address names this node's own https address (#404)", async ({
  page,
  request,
}) => {
  // 127.0.0.1 is a secure context; `http://sp.local:8920` is none.
  await page.addInitScript(() => {
    Object.defineProperty(window, "isSecureContext", { value: false });
  });
  await page.goto("/zdielat");
  const text = page.getByTestId("share-insecure");
  await expect(text).toHaveText(
    "Zdieľanie funguje len cez https adresu — na http adrese ho prehliadač nepovolí.",
    { timeout: 10_000 },
  );
  await expect(page.getByTestId("share-https-link")).toHaveCount(0);

  await request.patch("/api/v1/settings", { data: { web_tls_name: NAME } });
  await page.reload();
  await expect(text).toHaveText(
    `Zdieľanie funguje len cez https adresu (${NAME}) — na http adrese ho prehliadač nepovolí.`,
    { timeout: 10_000 },
  );
  const link = page.getByTestId("share-https-link");
  await expect(link).toHaveText(`https://${NAME}/zdielat`);
  await expect(link).toHaveAttribute("href", `https://${NAME}/zdielat`);
  expect(realConsoleErrors()).toEqual([]);
});
