import { test, expect } from "@playwright/test";

import { mock, open, pages, said, webPageTests } from "./web-page-view";

// #415 phase 3: what a whole browser does beyond clicking and typing: marking
// and dragging, copying out, the page's own questions, giving it a file, and
// signing out of all pages.

webPageTests();

test("the mouse button goes down and up as it does here, held it drags (#415)", async ({ page, request }) => {
  await page.setViewportSize({ width: 1600, height: 1000 });
  await pages(page, request);
  await open(page, 1);
  await expect.poll(async () => (await mock(request)).opens).toBe(1);
  const canvas = page.getByTestId("player-page-picture");
  await canvas.scrollIntoViewIfNeeded();
  const box = (await canvas.boundingBox())!;
  const at = (x: number, y: number) => [box.x + (x * box.width) / 1920, box.y + (y * box.height) / 1080] as const;
  const near = (a: number, b: number) => expect(Math.abs(a - b), `${a} is not ${b}`).toBeLessThanOrEqual(3);

  await page.mouse.move(...at(200, 300));
  await page.mouse.down();
  await expect.poll(async () => (await said(request, "press")).length).toBe(1);
  expect(await said(request, "release"), "it stays down").toEqual([]);
  await page.mouse.move(...at(900, 500), { steps: 10 });
  // Out of the page: it stays at the page's edge.
  await page.mouse.move(box.x - 60, at(0, 700)[1], { steps: 5 });
  await page.mouse.up();
  await expect.poll(async () => (await said(request, "release")).length).toBe(1);
  const all = (await mock(request)).said.filter((s) => ["press", "move", "release"].includes(s.type));
  const down = all.findIndex((s) => s.type === "press");
  near(all[down].x!, 200);
  near(all[down].y!, 300);
  const way = all.slice(down + 1);
  expect(way.filter((s) => s.type === "move").length).toBeGreaterThan(0);
  const up = way.at(-1)!;
  expect(up.type, "the last word").toBe("release");
  expect(up.x).toBe(0);
  near(up.y!, 700);
  // Up again: the mouse only goes over the page, and beside it says nothing.
  await page.mouse.move(...at(100, 100));
  await expect.poll(async () => (await said(request, "move")).at(-1)!.x).toBeGreaterThan(90);
  const moves = (await said(request, "move")).length;
  await page.mouse.move(box.x - 60, box.y + 60);
  await page.waitForTimeout(200);
  expect(await said(request, "move")).toHaveLength(moves);
});
