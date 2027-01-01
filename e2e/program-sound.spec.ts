import { test, expect, Page, Locator } from "@playwright/test";

// #450 (the owner, 31.12.2026): every scene has a sound icon; a click on it
// puts only that scene's SOUND on program and the picture stays. His case:
// the sound of ytfast under the photos of a presentation, in either order of
// the clicks. Against the mock: playlists 1 Worship (on program), 2
// Background, 184 ytlive.

const ALLOWED_CONSOLE = [
  /WebSocket connection/,
  /favicon/,
  /wasm.*instantiate/,
  /module specifier/,
  /integrity.*attribute.*ignored/,
];

function collectConsole(page: Page): string[] {
  const messages: string[] = [];
  page.on("console", (msg) => {
    const real = msg.type() === "error" || msg.type() === "warning";
    if (real && !ALLOWED_CONSOLE.some((r) => r.test(msg.text()))) messages.push(msg.text());
  });
  return messages;
}

test.beforeEach(async ({ request }) => {
  for (const r of ["program-reset", "settings-reset", "presentations-reset"]) {
    await request.post(`/__mock/${r}`);
  }
});
test.afterEach(async ({ request }) => {
  for (const r of ["program-reset", "presentations-reset"]) await request.post(`/__mock/${r}`);
});

const cut = (page: Page, id: number) =>
  page.locator(`[data-testid="program-cut"][data-playlist-id="${id}"]`);
const sound = (page: Page, id: number) =>
  page.locator(`[data-testid="program-sound"][data-playlist-id="${id}"]`);

/** Click the middle of `button` with the real mouse. */
async function click(page: Page, button: Locator) {
  await button.scrollIntoViewIfNeeded();
  const box = (await button.boundingBox())!;
  await page.mouse.click(box.x + box.width / 2, box.y + box.height / 2);
}

async function program(page: Page) {
  const p = await (await page.request.get("/api/v1/program")).json();
  return [p.source, p.sound_source, p.sound_held];
}

async function photos(page: Page): Promise<number> {
  const made = await page.request.post("/api/v1/presentations", { data: { name: "fotky afrika" } });
  return (await made.json()).id as number;
}

test("the sound of a song's scene under the photos, in either order of the clicks", async ({ page }) => {
  const messages = collectConsole(page);
  const pid = await photos(page);
  await page.setViewportSize({ width: 1600, height: 1000 });
  await page.goto("/");
  const name = page.getByTestId("program-source");
  await expect(name).toHaveText("Worship", { timeout: 10000 });
  await expect(sound(page, 1)).toHaveClass(/sound-follows/);
  await expect(sound(page, 2)).toHaveAttribute("aria-pressed", "false");

  // The photos first, then the sound alone.
  await click(page, cut(page, pid));
  await expect(name).toHaveText("fotky afrika");
  await click(page, sound(page, 2));
  await expect(name).toHaveText("fotky afrika + zvuk Background");
  await expect(sound(page, 2)).toHaveAttribute("aria-pressed", "true");
  await expect(cut(page, pid)).toHaveAttribute("aria-pressed", "true");
  await expect(cut(page, 2)).toHaveAttribute("aria-pressed", "false");
  const last = await (await page.request.get("/__mock/program-last-cut")).json();
  expect(last.body).toEqual({ sound: 2 });
  expect(await program(page)).toEqual([pid, 2, true]);

  // A song's scene brings its own sound.
  await click(page, cut(page, 1));
  await expect(name).toHaveText("Worship");
  await expect(sound(page, 2)).toHaveAttribute("aria-pressed", "false");
  expect(await program(page)).toEqual([1, 1, false]);

  // The sound first, then the photos.
  await click(page, sound(page, 2));
  await expect(name).toHaveText("Worship + zvuk Background");
  await click(page, cut(page, pid));
  await expect(name).toHaveText("fotky afrika + zvuk Background");
  expect(await program(page)).toEqual([pid, 2, true]);

  // A second click on the lit icon gives the sound back to the picture.
  await click(page, sound(page, 2));
  await expect(name).toHaveText("fotky afrika");
  await expect(sound(page, pid)).toHaveClass(/sound-follows/);
  expect(await program(page)).toEqual([pid, pid, false]);

  expect(messages).toEqual([]);
});

test("the icon follows a switch made elsewhere, and Space never presses it", async ({ page }) => {
  const messages = collectConsole(page);
  await page.goto("/");
  await expect(page.getByTestId("program-source")).toHaveText("Worship", { timeout: 10000 });
  await page.request.post("/api/v1/program/cut", { data: { sound: 184 } });
  await expect(sound(page, 184)).toHaveAttribute("aria-pressed", "true", { timeout: 5000 });
  await sound(page, 2).focus();
  await page.keyboard.press("Space");
  expect(await program(page)).toEqual([1, 184, true]);
  await page.keyboard.press("Enter");
  await expect(sound(page, 2)).toHaveAttribute("aria-pressed", "true");
  expect(await program(page)).toEqual([1, 2, true]);
  // Blank and the share have no sound of their own.
  await expect(sound(page, -2)).toHaveCount(0);
  expect(messages).toEqual([]);
});

test.describe("on a phone", () => {
  test.use({ viewport: { width: 390, height: 844 }, hasTouch: true, isMobile: true });
  test("the icon is a full touch target beside its scene", async ({ page }) => {
    const messages = collectConsole(page);
    await page.goto("/");
    await expect(page.getByTestId("program-source")).toHaveText("Worship", { timeout: 10000 });
    const icon = (await sound(page, 2).boundingBox())!;
    const scene = (await cut(page, 2).boundingBox())!;
    expect(icon.width).toBeGreaterThanOrEqual(44);
    expect(icon.height).toBeGreaterThanOrEqual(44);
    expect(Math.abs(icon.x - (scene.x + scene.width))).toBeLessThan(1);
    expect(icon.y).toBe(scene.y);
    await sound(page, 2).tap();
    await expect(page.getByTestId("program-source")).toHaveText("Worship + zvuk Background");
    expect(messages).toEqual([]);
  });
});
