import { test, expect } from "@playwright/test";

// #448: the page must carry no subresource integrity. Trunk put it on the
// modules' preloads but not on the import that uses them: Chromium warned
// about it for months, and the one on songs-snv (1.1.2027) made it an error
// on every open ("previously requested with different integrity metadata").
// The files come from the same server as the page, so a hash proves nothing.
test("the page names no integrity hash, so a preload and its import agree", async ({ request }) => {
  const html = await (await request.get("/")).text();
  expect(html).toContain('rel="modulepreload"');
  expect(html).not.toContain("integrity=");
});
