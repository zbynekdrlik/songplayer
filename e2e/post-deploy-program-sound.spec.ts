/**
 * Post-deploy gate (#450): the sound of one scene under the picture of
 * another, clicked in the dashboard on the PC. Blank is the picture and
 * `SP-slow` the sound (quiet, and allowed for tests). That it is HEARD, not
 * only named, is read from `health.filled_owned`: every boundary the sound's
 * source did not deliver counts there, ~30 a second for a silent one.
 * The program is put back as it was found.
 */

import { test, expect, type APIRequestContext } from "@playwright/test";

const BLANK = -2;
const WATCH_MS = 4_000;
/** Of ~120 boundaries: the song's own opening after the click is waited for first. */
const MAX_FILLED = 2;

interface Program {
  source: number | null;
  sound_source: number | null;
  sound_held: boolean;
  transition: { active: unknown | null };
  health: { filled_owned: number };
}

async function program(request: APIRequestContext): Promise<Program> {
  const r = await request.get("/api/v1/program", { timeout: 10_000 });
  expect(r.status(), "GET /api/v1/program").toBe(200);
  return (await r.json()) as Program;
}

test("the sound icon puts a scene's sound under another picture (#450)", async ({ page, request }) => {
  const messages: string[] = [];
  page.on("console", (m) => {
    const noise = /WebSocket connection|favicon|integrity.*attribute.*ignored/;
    if ((m.type() === "error" || m.type() === "warning") && !noise.test(m.text())) messages.push(m.text());
  });
  const start = await program(request);
  expect(start.source, "a source to come back to (nothing was changed)").not.toBeNull();
  const lists = (await (await request.get("/api/v1/playlists")).json()) as { id: number; ndi_output_name: string }[];
  const slow = lists.find((p) => p.ndi_output_name === "SP-slow");
  expect(slow, "the playlist SP-slow").toBeTruthy();
  const id = slow!.id;
  try {
    await page.goto("/");
    const icon = page.locator(`[data-testid="program-sound"][data-playlist-id="${id}"]`);
    await expect(icon).toBeVisible({ timeout: 15_000 });
    await page.locator(`[data-testid="program-cut"][data-playlist-id="${BLANK}"]`).click();
    await expect(page.getByTestId("program-source")).toHaveText("Blank");
    await icon.click();
    await expect(icon).toHaveAttribute("aria-pressed", "true");
    const now = await program(request);
    expect([now.source, now.sound_source, now.sound_held]).toEqual([BLANK, id, true]);

    // The song opens and the fade ends; then the sound must not miss.
    await page.waitForTimeout(6_000);
    const before = (await program(request)).health.filled_owned;
    await page.waitForTimeout(WATCH_MS);
    const filled = (await program(request)).health.filled_owned - before;
    console.log(`[program-sound] SP-slow under Blank: ${filled} boundaries without sound in ${WATCH_MS} ms`);
    expect(filled, "boundaries its source did not deliver").toBeLessThanOrEqual(MAX_FILLED);

    await icon.click();
    await expect(icon).toHaveAttribute("aria-pressed", "false");
    expect((await program(request)).sound_source, "the sound follows the picture again").toBe(BLANK);
  } finally {
    const back = { source: start.source, sound: start.sound_held ? start.sound_source : null };
    const r = await request.post("/api/v1/program/cut", { data: back, timeout: 10_000 });
    expect(r.status(), `the program put back to ${JSON.stringify(back)}`).toBe(200);
  }
  expect(messages).toEqual([]);
});
