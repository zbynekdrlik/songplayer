import { test, expect, Page } from "@playwright/test";
import {
  audibleStreak,
  averageDb,
  rmsToDbfs,
  quietStreak,
  longestSilentRunMs,
} from "./audio-helpers.mjs";

// ── #206: pure audio-assertion helpers (run on ubuntu, no box) ────────────────
// The two content/state-dependent post-deploy audio assertions used to read ONE
// live sample and flaked on luck (3 red jobs on 22.9.2026). The determinism now
// lives in two pure helpers, unit-tested here with exact values.

test("audibleStreak — a run of N samples strictly above the threshold (#206)", () => {
  // Reached: index 1,2,3 are each > 0.01 → the 3-streak completes at index 3.
  expect(audibleStreak([0, 0.02, 0.03, 0.02], 0.01, 3)).toBe(3);
  // Reached as early as possible: the earliest qualifying streak wins.
  expect(audibleStreak([0.5, 0.5, 0.5, 0.5], 0.01, 3)).toBe(2);
  // n = 1 completes at the first audible sample.
  expect(audibleStreak([0, 0, 0.5], 0.01, 1)).toBe(2);
  // Never reached: a silent sample keeps breaking the run before it hits 3.
  expect(audibleStreak([0.02, 0, 0.02, 0, 0.02], 0.01, 3)).toBe(-1);
  // Threshold is STRICT: samples EQUAL to the threshold do not count.
  expect(audibleStreak([0.01, 0.01, 0.01], 0.01, 3)).toBe(-1);
  expect(audibleStreak([0.011, 0.011, 0.011], 0.01, 3)).toBe(2);
  // Empty input never reaches a streak.
  expect(audibleStreak([], 0.01, 3)).toBe(-1);
});

test("averageDb — mean of finite dB samples, non-finite dropped (#206)", () => {
  expect(averageDb([-10, -20, -30])).toBe(-20);
  // null / NaN / -Infinity (a codec-less runner or an empty spectral band) drop.
  expect(averageDb([-10, null, -30])).toBe(-20);
  expect(averageDb([-10, Number.NEGATIVE_INFINITY, -30, Number.NaN])).toBe(-20);
  // No finite entries → null (never NaN).
  expect(averageDb([])).toBeNull();
  expect(averageDb([null, Number.NEGATIVE_INFINITY, Number.NaN])).toBeNull();
});

// ── #184 round G2: helpers of the owner-path post-deploy spec ────────────────

test("rmsToDbfs — linear RMS to dBFS, silence is -Infinity (#184 G2)", () => {
  expect(rmsToDbfs(1)).toBe(0);
  expect(rmsToDbfs(0.1)).toBeCloseTo(-20, 9);
  expect(rmsToDbfs(0.001)).toBeCloseTo(-60, 9);
  expect(rmsToDbfs(10 ** (-50 / 20))).toBeCloseTo(-50, 9);
  // Digital silence / a missing read is below every threshold, never NaN.
  expect(rmsToDbfs(0)).toBe(Number.NEGATIVE_INFINITY);
  expect(rmsToDbfs(-1)).toBe(Number.NEGATIVE_INFINITY);
  expect(rmsToDbfs(Number.NaN)).toBe(Number.NEGATIVE_INFINITY);
  expect(rmsToDbfs(null)).toBe(Number.NEGATIVE_INFINITY);
});

test("quietStreak — a run of N samples strictly BELOW the threshold (#184 G2)", () => {
  // The mirror of audibleStreak: completes at the index of the Nth quiet sample.
  expect(quietStreak([-20, -70, -80, -90], -60, 3)).toBe(3);
  expect(quietStreak([-70, -70, -70, -70], -60, 3)).toBe(2);
  expect(quietStreak([-20, -70], -60, 1)).toBe(1);
  // A loud sample breaks the run.
  expect(quietStreak([-70, -20, -70, -70, -20], -60, 3)).toBe(-1);
  // STRICT: equal to the threshold is not quiet.
  expect(quietStreak([-60, -60, -60], -60, 3)).toBe(-1);
  expect(quietStreak([-60.1, -60.1, -60.1], -60, 3)).toBe(2);
  // -Infinity (digital silence) is quiet; NaN / null reads are not proof of quiet.
  expect(quietStreak([Number.NEGATIVE_INFINITY, Number.NEGATIVE_INFINITY], -60, 2)).toBe(1);
  expect(quietStreak([-70, Number.NaN, -70], -60, 2)).toBe(-1);
  expect(quietStreak([-70, null, -70], -60, 2)).toBe(-1);
  expect(quietStreak([], -60, 1)).toBe(-1);
  expect(() => quietStreak([-70], -60, 0)).toThrow();
});

test("longestSilentRunMs — the longest span of consecutive silent samples (#184 G2)", () => {
  const at = (pairs: Array<[number, number | null]>) => pairs.map(([t, db]) => ({ t, db }));
  // No silent sample → 0.
  expect(longestSilentRunMs(at([[0, -20], [500, -30]]), -60)).toBe(0);
  // One silent sample alone spans 0 ms.
  expect(longestSilentRunMs(at([[0, -20], [500, -70], [1000, -20]]), -60)).toBe(0);
  // A run from t=500 to t=2000 → 1500 ms; the longer of two runs wins.
  expect(
    longestSilentRunMs(
      at([[0, -20], [500, -70], [1000, -80], [1500, -65], [2000, -61], [2500, -20], [3000, -70], [3500, -70]]),
      -60,
    ),
  ).toBe(1500);
  // A run still open at the end counts to the last sample.
  expect(longestSilentRunMs(at([[0, -20], [500, -70], [6000, -70]]), -60)).toBe(5500);
  // STRICT threshold: exactly -60 is not silent.
  expect(longestSilentRunMs(at([[0, -60], [4000, -60]]), -60)).toBe(0);
  // -Infinity and a null read (no signal at all) count as silent.
  expect(
    longestSilentRunMs(at([[0, Number.NEGATIVE_INFINITY], [1000, null], [2000, -20]]), -60),
  ).toBe(1000);
  expect(longestSilentRunMs([], -60)).toBe(0);
});

const ALLOWED_CONSOLE = [
  /WebSocket connection/, // WS reconnect messages are expected
  /favicon/, // favicon not served by mock
  /wasm.*instantiate/, // WASM instantiation warnings in test env
  /module specifier/, // module resolution in test env
  /integrity.*attribute.*ignored/, // Chrome SRI preload warning (crbug.com/981419)
];

// #164 genlock fixtures. `pacing.enabled` decides badge visibility: a
// pacing-disabled output shows NO badge; a pacing-enabled output shows one only
// while its state is Playing/Paused. All three names match a playlist card
// (SP-worship→Worship, SP-background→Background, SP-live→ytlive).
const GENLOCK_ENABLED_FIXTURE = [
  {
    ndi_name: "SP-worship", playlist_id: 1, state: "Playing",
    lock_state: "LOCKED", lock_reason: "locked",
    clock: { is_locked: true, mode: "LOCK", offset_ns: 100, clock_ok: true },
    pacing: { enabled: true }, audio: {},
  },
  {
    ndi_name: "SP-background", playlist_id: 2, state: "Playing",
    lock_state: "DEGRADED", lock_reason: "resync in 60 s",
    clock: { is_locked: true, mode: "LOCK", offset_ns: 120, clock_ok: true },
    pacing: { enabled: true }, audio: {},
  },
  {
    ndi_name: "SP-live", playlist_id: 184, state: "Idle",
    lock_state: "UNLOCKED", lock_reason: "pacing disabled",
    clock: { is_locked: false, mode: "", offset_ns: null, clock_ok: false },
    pacing: { enabled: false }, audio: {},
  },
];

const GENLOCK_ALL_DISABLED_FIXTURE = [
  {
    ndi_name: "SP-worship", playlist_id: 1, state: "Playing",
    lock_state: "UNLOCKED", lock_reason: "pacing disabled",
    clock: { is_locked: false, mode: "", offset_ns: null, clock_ok: false },
    pacing: { enabled: false }, audio: {},
  },
  {
    ndi_name: "SP-background", playlist_id: 2, state: "Playing",
    lock_state: "UNLOCKED", lock_reason: "pacing disabled",
    clock: { is_locked: false, mode: "", offset_ns: null, clock_ok: false },
    pacing: { enabled: false }, audio: {},
  },
  {
    ndi_name: "SP-live", playlist_id: 184, state: "Idle",
    lock_state: "UNLOCKED", lock_reason: "pacing disabled",
    clock: { is_locked: false, mode: "", offset_ns: null, clock_ok: false },
    pacing: { enabled: false }, audio: {},
  },
];

let consoleMessages: string[] = [];

test.beforeEach(async ({ page }) => {
  consoleMessages = [];
  page.on("console", (msg) => {
    if (msg.type() === "error" || msg.type() === "warning") {
      consoleMessages.push(`[${msg.type()}] ${msg.text()}`);
    }
  });
});

test.afterEach(async () => {
  const real = consoleMessages.filter(
    (m) => !ALLOWED_CONSOLE.some((r) => r.test(m)),
  );
  expect(real).toEqual([]);
});

test("dashboard loads and shows title", async ({ page }) => {
  await page.goto("/");
  await expect(page.locator(".brand", { hasText: "MediaPlayer" })).toBeVisible({ timeout: 10000 });
});

test("dashboard shows a selector row per playlist and one work area (#165)", async ({
  page,
}) => {
  // #165: the dashboard is a selector (one row per playlist) + ONE work area
  // showing the selected playlist — not a grid of every card. The mock marks
  // playlist 1 (Worship) Playing, so it is preselected in the work area.
  await page.goto("/");
  await expect(page.getByTestId("playlist-workspace")).toBeVisible({
    timeout: 10000,
  });
  // A selector row exists for each of the 3 mock playlists.
  await expect(
    page.getByTestId("playlist-picker-item").filter({ hasText: "Worship" }),
  ).toBeVisible();
  await expect(
    page.getByTestId("playlist-picker-item").filter({ hasText: "Background" }),
  ).toBeVisible();
  await expect(
    page.getByTestId("playlist-picker-item").filter({ hasText: "ytlive" }),
  ).toBeVisible();
  // Exactly one work area, and it shows the playing playlist (Worship).
  await expect(page.getByTestId("playlist-workspace")).toHaveCount(1);
  await expect(page.getByTestId("workspace-title")).toHaveText("Worship", {
    timeout: 10000,
  });
});

test("settings tab navigates", async ({ page }) => {
  await page.goto("/");
  await expect(page.locator(".brand", { hasText: "MediaPlayer" })).toBeVisible({ timeout: 10000 });
  await page.click('[data-testid="nav-settings"]');
  // #248: Nastavenia opens on its first category, "Program a prechody".
  await expect(page.getByTestId("settings-program-transition")).toBeVisible({
    timeout: 5000,
  });
});

test("status endpoint returns json", async ({ request }) => {
  const resp = await request.get("/api/v1/status");
  expect(resp.status()).toBe(200);
  const json = await resp.json();
  expect(json).toHaveProperty("obs_connected");
});

test("playlists endpoint returns data", async ({ request }) => {
  const resp = await request.get("/api/v1/playlists");
  expect(resp.status()).toBe(200);
  const json = await resp.json();
  // Mock-api ships 3 playlists — Worship, Background, and the ytlive
  // custom playlist added in v0.22.0 to exercise the /live page.
  expect(json).toHaveLength(3);
  const names = json.map((p: { name: string }) => p.name);
  expect(names).toContain("Worship");
  expect(names).toContain("Background");
  expect(names).toContain("ytlive");
});

test("settings endpoint returns data", async ({ request }) => {
  const resp = await request.get("/api/v1/settings");
  expect(resp.status()).toBe(200);
  const json = await resp.json();
  expect(json).toHaveProperty("obs_websocket_url");
  expect(json).toHaveProperty("gemini_model");
});

test("dashboard navbar shows version label matching backend (#85)", async ({
  page,
  request,
}) => {
  // Foundation per ~/devel/airuleset/modules/quality/version-on-dashboard.md:
  // every web dashboard must display the deployed version visibly on every
  // page, build-time injected from the same source as the backend.
  await page.goto("/");
  await expect(page.locator(".brand", { hasText: "MediaPlayer" })).toBeVisible({ timeout: 10000 });

  const label = page.locator('[data-testid="version"]');
  await expect(label).toBeVisible();
  const text = (await label.textContent())?.trim() ?? "";
  expect(text).toMatch(/^v\d+\.\d+\.\d+(-dev\.\d+)?$/);

  const statusResp = await request.get("/api/v1/status");
  expect(statusResp.status()).toBe(200);
  const status = await statusResp.json();
  expect(status).toHaveProperty("version");
  expect(text).toBe(`v${status.version}`);
});

test("navigating away from the Dashboard does not panic a disposed signal", async ({
  page,
}) => {
  // Regression for the reactive_graph "access a reactive value that has
  // already been disposed" panic. The Dashboard's ResolumeHealthCard polls
  // /api/v1/resolume/health every 5 s from a spawn_local loop; navigating
  // away disposes the page (and the loop's page-owned signals) while the
  // loop is parked in its 5 s timer, and the loop then read a disposed
  // signal on its next wake and panicked the WASM runtime. The panic
  // surfaces via console_error_panic_hook as a console.error, which the
  // beforeEach/afterEach console collector asserts is absent.
  await page.goto("/");
  await expect(page.getByTestId("page-title")).toHaveText("Program", {
    timeout: 10000,
  });

  await page.locator('[data-testid="nav-settings"]').click();
  // #248: Nastavenia opens on its first category, "Program a prechody".
  await expect(page.getByTestId("settings-program-transition")).toBeVisible({
    timeout: 5000,
  });

  await page.locator('[data-testid="nav-lyrics"]').click();
  await expect(page).toHaveURL(/\/lyrics$/);

  await page.locator('[data-testid="nav-dashboard"]').click();
  await expect(page.getByTestId("page-title")).toHaveText("Program", {
    timeout: 5000,
  });

  // Wait LONGER than the 5 s poll interval: the disposed Dashboard's loop
  // fires its timer ~5 s after that page first mounted, so a shorter wait
  // (e.g. 2 s) would finish before the panic and pass falsely. 7 s guarantees
  // the disposed loop's timer fires inside the console-collection window.
  await page.waitForTimeout(7000);
});

// ── #164: genlock LockBadge hidden while pacing disabled ──────────────────────

test("per-card lock badge shows only on live pacing-enabled outputs (#164)", async ({
  page,
  request,
}) => {
  // SP-worship LOCKED + Playing + pacing enabled, SP-background DEGRADED +
  // Playing + pacing enabled, SP-live UNLOCKED + Idle + pacing DISABLED. The
  // badge must appear on the two live pacing-enabled cards and NOT on the
  // pacing-disabled SP-live card (#164: no '● UNLOCKED — pacing disabled' noise).
  const set = await request.post("/__mock/ndi-health", {
    data: GENLOCK_ENABLED_FIXTURE,
  });
  expect(set.ok()).toBeTruthy();

  await page.goto("/");
  await expect(page.getByTestId("playlist-workspace")).toBeVisible({
    timeout: 10000,
  });

  // #165: the per-playlist badge now lives in the SELECTOR rows (not the single
  // work area). Same #164 gating rule applies.
  const worshipBadge = page
    .getByTestId("playlist-picker-item")
    .filter({ hasText: "Worship" })
    .locator(".lock-badge");
  await expect(worshipBadge).toBeVisible({ timeout: 5000 });
  await expect(worshipBadge).toHaveText("● LOCKED");
  await expect(worshipBadge).toHaveClass(/lock-locked/);

  const bgBadge = page
    .getByTestId("playlist-picker-item")
    .filter({ hasText: "Background" })
    .locator(".lock-badge");
  await expect(bgBadge).toBeVisible();
  await expect(bgBadge).toContainText("DEGRADED");
  await expect(bgBadge).toContainText("resync in 60 s");
  await expect(bgBadge).toHaveClass(/lock-degraded/);

  // The pacing-disabled SP-live (ytlive) row carries NO badge at all.
  const liveBadge = page
    .getByTestId("playlist-picker-item")
    .filter({ hasText: "ytlive" })
    .locator(".lock-badge");
  await expect(liveBadge).toHaveCount(0);
});

test("global genlock summary reports the worst live pacing-enabled output (#164)", async ({
  page,
  request,
}) => {
  // Two live pacing-enabled outputs; the worst is DEGRADED SP-background. The
  // header shows ONE summary with the state, an n/m count, and the reason — not
  // nine identical dots.
  const set = await request.post("/__mock/ndi-health", {
    data: GENLOCK_ENABLED_FIXTURE,
  });
  expect(set.ok()).toBeTruthy();

  await page.goto("/");
  await expect(page.getByTestId("page-title")).toHaveText("Program", {
    timeout: 10000,
  });

  const global = page.locator(".genlock-status .lock-badge");
  await expect(global).toBeVisible({ timeout: 5000 });
  await expect(global).toContainText("DEGRADED");
  await expect(global).toContainText("1/2");
  await expect(global).toContainText("resync in 60 s");
  await expect(global).toHaveClass(/lock-degraded/);
});

test("global genlock summary flips to LOCKED after an all-locked fixture (#164)", async ({
  page,
  request,
}) => {
  const start = await request.post("/__mock/ndi-health", {
    data: GENLOCK_ENABLED_FIXTURE,
  });
  expect(start.ok()).toBeTruthy();

  await page.goto("/");
  await expect(page.getByTestId("page-title")).toHaveText("Program", {
    timeout: 10000,
  });

  const global = page.locator(".genlock-status .lock-badge");
  await expect(global).toContainText("DEGRADED", { timeout: 6000 });

  // Replace with every live output LOCKED + pacing enabled; the 1 s poll picks
  // it up and the summary flips to LOCKED n/m within a few seconds.
  const resp = await request.post("/__mock/ndi-health", {
    data: [
      {
        ndi_name: "SP-worship", playlist_id: 1, state: "Playing",
        lock_state: "LOCKED", lock_reason: "locked",
        clock: { is_locked: true, mode: "LOCK", offset_ns: 100, clock_ok: true },
        pacing: { enabled: true }, audio: {},
      },
      {
        ndi_name: "SP-background", playlist_id: 2, state: "Playing",
        lock_state: "LOCKED", lock_reason: "locked",
        clock: { is_locked: true, mode: "LOCK", offset_ns: 120, clock_ok: true },
        pacing: { enabled: true }, audio: {},
      },
    ],
  });
  expect(resp.ok()).toBeTruthy();

  await expect(global).toContainText("LOCKED", { timeout: 4000 });
  await expect(global).toContainText("2/2");
  await expect(global).toHaveClass(/lock-locked/);

  // Both live locked outputs also carry a per-row badge in the selector.
  await expect(
    page
      .getByTestId("playlist-picker-item")
      .filter({ hasText: "Worship" })
      .locator(".lock-badge"),
  ).toBeVisible();
});

test("pacing disabled everywhere shows GENLOCK OFF in the header, no per-card badge (#176)", async ({
  page,
  request,
}) => {
  // No output reports pacing (#221 lane 3: pacing is the only path). #176 revises #164:
  // the header now ALWAYS shows the explicit grey '● GENLOCK OFF' so the owner
  // can tell at a glance the box is not genlocked; per-card badges stay hidden.
  const set = await request.post("/__mock/ndi-health", {
    data: GENLOCK_ALL_DISABLED_FIXTURE,
  });
  expect(set.ok()).toBeTruthy();

  await page.goto("/");
  await expect(page.getByRole("heading", { name: "Worship" })).toBeVisible({
    timeout: 10000,
  });

  const global = page.getByTestId("genlock-global-badge");
  await expect(global).toBeVisible({ timeout: 6000 });
  await expect(global).toContainText("● GENLOCK OFF");
  await expect(global).toHaveClass(/lock-off/);
  // The OFF tooltip explains the state (no output reports pacing yet).
  await expect(global).toHaveAttribute("title", /pacing vypnuté/);

  // No per-card badge anywhere while pacing is off (the header badge is the only
  // one). Retries while the 1 s poll settles.
  await expect(
    page.locator(".playlist-selector-row .lock-badge"),
  ).toHaveCount(0, { timeout: 6000 });
});

test("a live pacing-enabled UNLOCKED output turns the header badge red UNLOCKED (#176)", async ({
  page,
  request,
}) => {
  // A single live, pacing-enabled output whose clock is not ok → the worst-of
  // global state is UNLOCKED (red), with the reason in the badge text.
  const set = await request.post("/__mock/ndi-health", {
    data: [
      {
        ndi_name: "SP-worship",
        playlist_id: 1,
        state: "Playing",
        lock_state: "UNLOCKED",
        lock_reason: "clock not ok",
        clock: { is_locked: false, mode: "", offset_ns: null, clock_ok: false },
        pacing: { enabled: true },
        audio: {},
      },
    ],
  });
  expect(set.ok()).toBeTruthy();

  await page.goto("/");
  await expect(page.getByTestId("page-title")).toHaveText("Program", {
    timeout: 10000,
  });

  const global = page.getByTestId("genlock-global-badge");
  await expect(global).toBeVisible({ timeout: 6000 });
  await expect(global).toContainText("UNLOCKED", { timeout: 6000 });
  await expect(global).toContainText("clock not ok");
  await expect(global).toHaveClass(/lock-unlocked/);
});

// ── #152: per-song SK translation gender toggle ───────────────────────────────

test("lyrics song row gender toggle cycles auto→♂→♀ and PATCHes (#152)", async ({
  page,
  request,
}) => {
  // The mock keeps the override across tests: start from auto.
  await request.patch("/api/v1/lyrics/songs/1/translation-gender", { data: { gender: null } });
  // The translator prompt frames first-person lines as spoken by a specific
  // grandparent so gendered Slovak forms come out right; the per-song toggle
  // overrides that gender. Navigate via the Dashboard nav — a direct /lyrics
  // deep link renders no sections (the page iterates store.playlists, seeded
  // by the Dashboard's own fetch — see .claude/rules/sp-ui-frontend.md).
  await page.goto("/");
  await expect(page.getByTestId("page-title")).toHaveText("Program", {
    timeout: 10000,
  });

  await page.locator('[data-testid="nav-lyrics"]').click();
  await expect(page).toHaveURL(/\/lyrics$/);

  const toggle = page.locator(".translation-gender-btn").first();
  await expect(toggle).toBeVisible({ timeout: 5000 });
  // Auto (no override yet) shows both glyphs.
  await expect(toggle).toHaveText("♂♀");

  // First click → masculine; a PATCH must fire with gender "m".
  const [maleReq] = await Promise.all([
    page.waitForRequest(
      (r) => r.url().includes("/translation-gender") && r.method() === "PATCH",
    ),
    toggle.click(),
  ]);
  expect(JSON.parse(maleReq.postData() || "{}").gender).toBe("m");
  await expect(toggle).toHaveText("♂");

  // Second click → feminine.
  const [femaleReq] = await Promise.all([
    page.waitForRequest(
      (r) => r.url().includes("/translation-gender") && r.method() === "PATCH",
    ),
    toggle.click(),
  ]);
  expect(JSON.parse(femaleReq.postData() || "{}").gender).toBe("f");
  await expect(toggle).toHaveText("♀");
});

// ── #163: subtitles block must not resize the card ────────────────────────────

test("the shared lyrics-view is always in the Player and layout-stable (#163/#194)", async ({
  page,
}) => {
  // #194: lyrics are unified onto the shared LyricsView in the Player's lyrics
  // slot (one surface on every page). The block is ALWAYS in the DOM (empty ->
  // `.lyrics-empty` "Ziadny text", else the tappable `<ol>`) with a reserved
  // min-height, so the card never jumps when lyrics load/clear (#163). The old
  // Dashboard-only 4-line karaoke word-highlight panel is gone.
  await page.goto("/");
  await expect(page.getByRole("heading", { name: "Worship" })).toBeVisible({
    timeout: 10000,
  });
  const card = page.locator(".playlist-card", {
    has: page.getByRole("heading", { name: "Worship" }),
  });
  // The now-playing title lives in the shared Player; wait for the WS NowPlaying.
  await expect(card.getByTestId("player-title")).toContainText(
    "Never Gonna Give You Up",
    { timeout: 10000 },
  );
  // The shared lyrics-view is inside the Player and always present + visible.
  const lyricsView = card.getByTestId("lyrics-view");
  await expect(lyricsView).toBeVisible({ timeout: 10000 });
  const box = await lyricsView.boundingBox();
  expect(box?.height ?? 0).toBeGreaterThan(0);
});
