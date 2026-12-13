/**
 * Post-deploy gate (#362): a presentation on the REAL box, through the
 * real "Prezentácie" page — the box's own ffmpeg makes the items, the
 * presentation's own pipeline plays one OFF program.
 *
 * It never cuts the program (`post-deploy-program-state.md`): a
 * presentation's pipeline is not SP-program's source unless an operator
 * cuts to it, so nothing it plays reaches the wall or the hall.
 *
 * 1. Make a presentation named `E2E prezentácia <time>` on the page.
 * 2. Add a picture (a 1×1 PNG) and a sound (a 20 s 48 kHz WAV, 440 Hz) with
 *    the page's file input — each goes in parts and the box imports it.
 * 3. Both items become ready (`GET /api/v1/presentations/{id}`), the
 *    picture as `image` held 2 h, the sound as `audio` of ~20 s; no import
 *    failed.
 * 4. #376: the sound is given a start (5 s) and an end (12 s) in the page;
 *    its tap plays it off program from the one to the other, then it ends by
 *    itself and no open failure is counted.
 * 5. A tap on the picture plays it: the presentation's pipeline decodes
 *    (`/api/v1/ndi/health` `transport == "Playing"` — never the frame count,
 *    which genlock pacing keeps up on an idle output too).
 * 6. `finally`: pause it and delete the presentation (`DELETE
 *    /api/v1/playlists/{id}`), whatever failed.
 *
 * #378, a second test: three photos made on the box stand and advance by
 * themselves, off program. Slideshow off, a tapped photo stands (its
 * pipeline keeps decoding, its NowPlaying never moves on); on at 3 s a photo
 * with loop, a tap plays photo 1, 2, 3 and photo 1 again, each change read
 * from the server's own NowPlaying messages on `/api/v1/ws`, ~3 s apart,
 * the pipeline's `pacing.crossfade_boundaries` growing by the fades and its
 * `audio.underruns` unchanged.
 *
 * Zero console errors is the last assertion.
 */

import { test, expect, type APIRequestContext } from "@playwright/test";

import { healthRow } from "./box-api";

const PNG_1X1 = Buffer.from(
  "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==",
  "base64",
);

/** A 20 s 48 kHz 16-bit stereo WAV of a 440 Hz tone at −12 dBFS. */
function wav(): Buffer {
  const rate = 48_000;
  const frames = rate * 20;
  const data = Buffer.alloc(frames * 4);
  for (let i = 0; i < frames; i++) {
    const v = Math.round(Math.sin((2 * Math.PI * 440 * i) / rate) * 0.25 * 32767);
    data.writeInt16LE(v, i * 4);
    data.writeInt16LE(v, i * 4 + 2);
  }
  const head = Buffer.alloc(44);
  head.write("RIFF", 0);
  head.writeUInt32LE(36 + data.length, 4);
  head.write("WAVEfmt ", 8);
  head.writeUInt32LE(16, 16);
  head.writeUInt16LE(1, 20);
  head.writeUInt16LE(2, 22);
  head.writeUInt32LE(rate, 24);
  head.writeUInt32LE(rate * 4, 28);
  head.writeUInt16LE(4, 32);
  head.writeUInt16LE(16, 34);
  head.write("data", 36);
  head.writeUInt32LE(data.length, 40);
  return Buffer.concat([head, data]);
}

type Item = { id: number; video_id: number; kind: string; ready: boolean; duration_ms: number | null };
type Pres = { items: Item[]; imports: { name: string; state: string; error?: string }[] };

async function read(request: APIRequestContext, id: number): Promise<Pres> {
  const resp = await request.get(`/api/v1/presentations/${id}`);
  expect(resp.status(), `GET /api/v1/presentations/${id}`).toBe(200);
  return (await resp.json()) as Pres;
}

test("the box serves the installable app and its share target (#362, Android Web Share Target)", async ({
  request,
}) => {
  const manifest = await request.get("/manifest.webmanifest");
  expect(manifest.status()).toBe(200);
  expect((await manifest.json()).share_target?.action).toBe("/share-target");
  const sw = await request.get("/sw.js");
  expect(sw.status()).toBe(200);
  expect(sw.headers()["content-type"]).toMatch(/javascript/);
  expect(await sw.text()).toContain("/share-target");
  for (const icon of ["/icon-192.png", "/icon-512.png"]) {
    const r = await request.get(icon);
    expect(r.status(), icon).toBe(200);
    expect(r.headers()["content-type"], icon).toBe("image/png");
  }
});

// #380: the box's own ffmpeg knows every argument of the seek bar's pictures.
// Two short contained runs that only read a song's file; nothing is played. A
// strip is kept once made, so each run asks for another song's.
test("the box makes the seek bar's pictures of a song (#380)", async ({ request }) => {
  test.setTimeout(240_000);
  const playlists: { id: number; kind?: string }[] = await (await request.get("/api/v1/playlists")).json();
  const songs: number[] = [];
  for (const p of playlists.filter((p) => p.kind !== "presentation")) {
    const videos: { id: number; normalized: boolean }[] = await (
      await request.get(`/api/v1/playlists/${p.id}/videos`)
    ).json();
    songs.push(...videos.filter((v) => v.normalized).map((v) => v.id));
  }
  expect(songs.length, "downloaded songs").toBeGreaterThan(0);
  const now = Math.floor(Date.now() / 1000);
  const song = songs[now % songs.length];
  // A strip kept from an earlier run is read from the cache: take the first
  // one ffmpeg makes now (`x-scrub-made`), at most all ten.
  // That first answer is the proof: asked again, the strip comes from the
  // cache it was just written to (made=false), as it should.
  let strip = "";
  let made = Buffer.alloc(0);
  for (let n = 0; n < 10 && !strip; n++) {
    const asked = `${(now + n) % 10}`;
    const answer = await request.get(`/api/v1/videos/${song}/scrub/${asked}`, { timeout: 40_000 });
    console.log(`#380 video ${song} strip ${asked}: ${answer.status()} made=${answer.headers()["x-scrub-made"]}`);
    if (answer.status() === 200 && answer.headers()["x-scrub-made"] === "true") made = await answer.body();
    if (answer.status() !== 200 || answer.headers()["x-scrub-made"] === "true") strip = asked;
  }
  expect(strip, "a strip not kept yet (all ten of this song were)").not.toBe("");
  if (made.length > 0) expect(made.subarray(0, 2).toString("hex"), "a JPEG").toBe("ffd8");
  // A strip that answered 204 (no memory just now) is asked until made; the
  // picture at a place is never kept, so each answer is made.
  for (const what of made.length > 0 ? ["at/30000"] : [strip, "at/30000"]) {
    let jpeg = Buffer.alloc(0);
    // 204 = too little free memory just now (a heavy job runs), or no picture.
    await expect
      .poll(
        async () => {
          const started = Date.now();
          const picture = await request.get(`/api/v1/videos/${song}/scrub/${what}`, { timeout: 40_000 });
          console.log(`#380 video ${song} scrub/${what}: ${picture.status()} in ${Date.now() - started} ms`);
          jpeg = await picture.body();
          // Made by the box's ffmpeg now, never read from the cache.
          return picture.status() === 200 ? picture.headers()["x-scrub-made"] : String(picture.status());
        },
        { timeout: 90_000, intervals: [5_000] },
      )
      .toBe("true");
    expect(jpeg.subarray(0, 2).toString("hex"), "a JPEG").toBe("ffd8");
  }
});

test("a presentation's picture and sound are made on the box and play off program (#362)", async ({
  page,
  request,
}) => {
  test.setTimeout(240_000);
  const consoleErrors: string[] = [];
  page.on("console", (msg) => {
    if (msg.type() === "error" || msg.type() === "warning") {
      // Chrome's notice about Trunk's preload `integrity` attribute, the
      // allowance every post-deploy spec makes — not a page fault.
      if (/integrity.*attribute.*ignored/i.test(msg.text())) return;
      consoleErrors.push(`[${msg.type()}] ${msg.text()}`);
    }
  });
  const name = `E2E prezentácia ${Date.now()}`;
  let id: number | undefined;
  try {
    await page.goto("/prezentacie");
    await page.getByTestId("presentation-new-name").fill(name);
    await page.getByTestId("presentation-create").click();
    await expect(page.getByTestId("presentation-status")).toHaveText("Prezentácia vytvorená.", {
      timeout: 15_000,
    });
    const list = (await (await request.get("/api/v1/presentations")).json()) as {
      id: number;
      name: string;
    }[];
    id = list.find((p) => p.name === name)?.id;
    expect(id, "the new presentation is listed").toBeDefined();

    await page.getByTestId("presentation-files").setInputFiles([
      { name: "e2e-obrazok.png", mimeType: "image/png", buffer: PNG_1X1 },
      { name: "e2e-ton.wav", mimeType: "audio/wav", buffer: wav() },
    ]);
    await expect
      .poll(
        async () => {
          let p: Pres;
          try {
            p = await read(request, id!);
          } catch {
            return ["unreadable"];
          }
          // A refused upload never reaches an import: the page names it.
          const sent = await page.getByTestId("presentation-sending").allTextContents();
          const refused = sent.filter((t) => t.includes("zlyhalo"));
          if (refused.length > 0) return refused;
          const failed = p.imports.filter((i) => i.state === "failed");
          if (failed.length > 0) return failed.map((f) => `failed ${f.name}: ${f.error}`);
          return p.items.filter((i) => i.ready).map((i) => i.kind).sort();
        },
        { timeout: 180_000, intervals: [2_000] },
      )
      .toEqual(["audio", "image"]);
    const items = (await read(request, id!)).items;
    const image = items.find((i) => i.kind === "image")!;
    const sound = items.find((i) => i.kind === "audio")!;
    // #378: a picture is ONE picture in a 1 s clip; the engine holds it.
    expect(image.duration_ms, "a picture is a 1 s clip").toBe(1_000);
    expect(sound.duration_ms ?? 0, "the sound's own length").toBeGreaterThan(19_500);
    expect(sound.duration_ms ?? 0).toBeLessThan(20_500);
    await expect(page.getByTestId("presentation-item")).toHaveCount(2, { timeout: 10_000 });

    // The page redesign: the box's ffmpeg makes the picture's thumbnail
    // (a JPEG) and the tile shows it; a sound has none.
    const thumb = await request.get(`/api/v1/presentations/${id}/items/${image.id}/thumb`);
    expect(thumb.status(), await thumb.text().catch(() => "")).toBe(200);
    expect(thumb.headers()["content-type"]).toBe("image/jpeg");
    expect((await thumb.body()).subarray(0, 2).toString("hex"), "a JPEG").toBe("ffd8");
    const noThumb = await request.get(`/api/v1/presentations/${id}/items/${sound.id}/thumb`);
    expect(noThumb.status()).toBe(404);
    await expect
      .poll(() =>
        page
          .locator('[data-testid="presentation-item"][data-kind="image"] img.pres-thumb-img')
          .evaluate((i: HTMLImageElement) => i.complete && i.naturalWidth),
      )
      .toBeGreaterThan(0);

    // #376: the sound plays from its start point to its end point.
    const tone = page.locator('[data-testid="presentation-item"][data-kind="audio"]');
    await tone.getByTestId("presentation-item-menu").click();
    await tone.getByTestId("presentation-item-trim").click();
    for (const [field, typed] of [
      ["presentation-trim-start", "0:05"],
      ["presentation-trim-end", "0:12"],
    ]) {
      await page.getByTestId(field).fill(typed);
      await page.getByTestId(field).press("Enter");
      await expect(page.getByTestId(field)).toHaveValue(typed);
    }
    await expect(tone.locator(".pres-len")).toHaveText("✂ 0:07", { timeout: 10_000 });
    // Every position the Player shows while it holds the sound.
    await page.evaluate(() => {
      const w = window as unknown as { seen: number[] };
      w.seen = [];
      setInterval(() => {
        const title = document.querySelector('[data-testid="player-title"]')?.textContent ?? "";
        const bar = document.querySelector<HTMLInputElement>('[data-testid="player-seek"]');
        if (title.includes("e2e-ton") && bar) w.seen.push(Number(bar.value));
      }, 50);
    });
    await tone.getByTestId("presentation-item-play").click();
    const toggle = page.getByTestId("player-playpause");
    await expect(toggle).toContainText("Pauza", { timeout: 30_000 });
    await expect(toggle, "it ends by itself at its end point").toContainText("Prehrať", { timeout: 20_000 });
    const seen = await page.evaluate(() => (window as unknown as { seen: number[] }).seen);
    console.log(`#376 trimmed sound: ${seen.length} reads, ${Math.min(...seen)} to ${Math.max(...seen)} ms`);
    // The bar's step is 1 s, so a value may read up to 0.5 s off.
    expect(Math.min(...seen), "nothing from before the start point").toBeGreaterThanOrEqual(4_500);
    expect(Math.max(...seen), "it played up to the end point").toBeGreaterThanOrEqual(10_500);
    expect(Math.max(...seen), "and not past it").toBeLessThanOrEqual(12_500);
    const row = (await healthRow(request, id!)) as { open_failures?: unknown } | undefined;
    expect(row?.open_failures ?? null, "its end is no failure").toBeNull();

    await page
      .locator('[data-testid="presentation-item"][data-kind="image"]')
      .getByTestId("presentation-item-play")
      .click();
    await expect
      .poll(
        async () => {
          try {
            return (await healthRow(request, id!))?.transport ?? "none";
          } catch {
            return "unreadable";
          }
        },
        { timeout: 60_000, message: "the presentation's pipeline must decode the picture" },
      )
      .toBe("Playing");
  } finally {
    if (id !== undefined) {
      const paused = await request.post(`/api/v1/playback/${id}/pause`);
      console.log(`presentation ${id} paused: ${paused.status()}`);
      const gone = await request.delete(`/api/v1/playlists/${id}`);
      console.log(`presentation ${id} deleted: ${gone.status()}`);
    }
  }
  expect(consoleErrors).toEqual([]);
});

/** A 1×1 PNG made distinct by bytes after its end (ffmpeg reads none of them,
 * the import's sha256 does: one video row each). */
const photo = (n: number) => Buffer.concat([PNG_1X1, Buffer.from(`e2e-foto-${n}`)]);

test("photos stand, and a slideshow at 3 s a photo advances and loops, off program (#378)", async ({
  page,
  request,
}) => {
  test.setTimeout(240_000);
  const consoleErrors: string[] = [];
  page.on("console", (msg) => {
    if (msg.type() === "error" || msg.type() === "warning") {
      if (/integrity.*attribute.*ignored/i.test(msg.text())) return;
      consoleErrors.push(`[${msg.type()}] ${msg.text()}`);
    }
  });
  const name = `E2E slideshow ${Date.now()}`;
  let id: number | undefined;
  try {
    await page.goto("/prezentacie");
    await page.getByTestId("presentation-new-name").fill(name);
    await page.getByTestId("presentation-create").click();
    await expect(page.getByTestId("presentation-status")).toHaveText("Prezentácia vytvorená.", {
      timeout: 15_000,
    });
    const list = (await (await request.get("/api/v1/presentations")).json()) as { id: number; name: string }[];
    id = list.find((p) => p.name === name)?.id;
    expect(id, "the new presentation is listed").toBeDefined();
    const started = Date.now();
    await page.getByTestId("presentation-files").setInputFiles(
      [1, 2, 3].map((n) => ({ name: `e2e-foto-${n}.png`, mimeType: "image/png", buffer: photo(n) })),
    );
    await expect
      .poll(
        async () => {
          const p = await read(request, id!);
          const failed = p.imports.filter((i) => i.state === "failed");
          if (failed.length > 0) return failed.map((f) => `failed ${f.name}: ${f.error}`);
          return p.items.filter((i) => i.ready && i.kind === "image").length;
        },
        { timeout: 120_000, intervals: [1_000] },
      )
      .toBe(3);
    console.log(`#378 three photos imported in ${Date.now() - started} ms`);
    const items = (await read(request, id!)).items;
    const videos = items.map((i) => i.video_id);
    expect(new Set(videos).size, "three photos, three video rows").toBe(3);

    // The server's own NowPlaying messages for this presentation.
    await page.evaluate((pid) => {
      const w = window as unknown as { np: { t: number; v: number }[] };
      w.np = [];
      const ws = new WebSocket(`${location.protocol === "https:" ? "wss" : "ws"}://${location.host}/api/v1/ws`);
      ws.onmessage = (ev) => {
        const m = JSON.parse(String(ev.data));
        if (m.type !== "NowPlaying" || m.data.playlist_id !== pid) return;
        const last = w.np[w.np.length - 1];
        if (!last || last.v !== m.data.video_id) w.np.push({ t: Date.now(), v: m.data.video_id });
      };
    }, id!);
    const np = () => page.evaluate(() => (window as unknown as { np: { t: number; v: number }[] }).np);
    const tile = (n: number) => page.getByTestId("presentation-item").nth(n).getByTestId("presentation-item-play");

    // Slideshow off: a tapped photo stands.
    await tile(0).click();
    await expect
      .poll(async () => (await healthRow(request, id!))?.transport ?? "none", { timeout: 60_000 })
      .toBe("Playing");
    await expect.poll(async () => (await np()).map((e) => e.v), { timeout: 15_000 }).toEqual([videos[0]]);
    await page.waitForTimeout(10_000);
    expect((await healthRow(request, id!))?.transport, "the photo still stands after 10 s").toBe("Playing");
    expect((await np()).map((e) => e.v), "nothing moved on").toEqual([videos[0]]);

    // #391: a hand switch (the slideshow off) never shows black between two
    // photos. Off program the pipeline runs the same pre-roll the wall would
    // see; its counter must add no black boundary and hold the photo before.
    type Preroll = { pacing?: { preroll_boundaries?: { black?: number; held?: number } } };
    const preroll = async () =>
      (((await healthRow(request, id!)) ?? {}) as unknown as Preroll).pacing?.preroll_boundaries ?? {};
    const p0 = await preroll();
    const beforeSwitch = (await np()).length;
    await tile(1).click();
    await expect
      .poll(async () => (await np()).slice(beforeSwitch).map((e) => e.v), { timeout: 15_000 })
      .toEqual([videos[1]]);
    // The health row is a 5 s sample: poll until it counts the switch.
    await expect
      .poll(async () => ((await preroll()).held ?? 0) - (p0.held ?? 0), {
        timeout: 15_000,
        message: "the switch's pre-roll held the photo before",
      })
      .toBeGreaterThan(0);
    const p1 = await preroll();
    console.log(
      `#391 hand switch pre-roll: black +${(p1.black ?? 0) - (p0.black ?? 0)}, held +${(p1.held ?? 0) - (p0.held ?? 0)}`,
    );
    expect((p1.black ?? 0) - (p0.black ?? 0), "#391: no black boundary between two photos").toBe(0);

    // On, 3 s a photo, 1 s crossfade, loop: through the page's row.
    await page.getByTestId("presentation-slideshow-on").check();
    for (const [field, typed] of [
      ["presentation-slideshow-slide", "3"],
      ["presentation-slideshow-fade", "1"],
    ]) {
      await page.getByTestId(field).fill(typed);
      await page.getByTestId(field).press("Enter");
    }
    await page.getByTestId("presentation-slideshow-loop").check();
    await expect
      .poll(async () => ((await (await request.get(`/api/v1/presentations/${id}`)).json()) as { slideshow: unknown }).slideshow)
      .toEqual({ on: true, slide_ms: 3000, fade_ms: 1000, loop: true });

    // The pipeline's own counters (its health row, sampled every 5 s): the
    // crossfades it blended and the audio it ran short of.
    type Counters = { pacing?: { crossfade_boundaries?: number }; audio?: { underruns?: number } };
    const counters = async () => ((await healthRow(request, id!)) ?? {}) as unknown as Counters;
    const blended = async () => (await counters()).pacing?.crossfade_boundaries ?? 0;
    const c0 = await counters();

    // A tap on photo 1 starts the show from there.
    const before = (await np()).length;
    await tile(0).click();
    await expect
      .poll(
        async () => {
          const seq = (await np()).slice(before).map((e) => e.v);
          // The tap may land on the playing photo 1 (no change seen).
          const from = seq[0] === videos[0] ? seq : [videos[0], ...seq];
          return from.slice(0, 4);
        },
        { timeout: 40_000, intervals: [500], message: "photo 1, 2, 3, then photo 1 again" },
      )
      .toEqual([videos[0], videos[1], videos[2], videos[0]]);
    const seen = (await np()).slice(before);
    const at = (v: number, from: number) => seen.findIndex((e, i) => i >= from && e.v === v);
    const two = at(videos[1], 0);
    const three = at(videos[2], two);
    const again = at(videos[0], three);
    const gaps = [seen[three].t - seen[two].t, seen[again].t - seen[three].t];
    console.log(`#378 slideshow gaps ${gaps.join(" / ")} ms (3 s a photo)`);
    for (const gap of gaps) {
      expect(gap, "a photo stands about its 3 s").toBeGreaterThanOrEqual(2_500);
      expect(gap).toBeLessThanOrEqual(4_500);
    }
    const row = (await healthRow(request, id!)) as { open_failures?: unknown } | undefined;
    expect(row?.open_failures ?? null, "no photo failed to open").toBeNull();
    // Each of the 3 changes crossfaded ~30 boundaries (1 s at 30 fps); the
    // count is sampled every 5 s, so it is polled.
    const from = c0.pacing?.crossfade_boundaries ?? 0;
    await expect
      .poll(async () => (await blended()) - from, { timeout: 15_000, message: "the changes crossfaded" })
      .toBeGreaterThanOrEqual(60);
    const c1 = await counters();
    console.log(
      `#378 crossfade boundaries +${(c1.pacing?.crossfade_boundaries ?? 0) - from}, ` +
        `underruns ${c0.audio?.underruns ?? 0} -> ${c1.audio?.underruns ?? 0}`,
    );
    expect(c1.audio?.underruns ?? 0, "no audio ran short across the photos").toBe(c0.audio?.underruns ?? 0);
  } finally {
    if (id !== undefined) {
      const paused = await request.post(`/api/v1/playback/${id}/pause`);
      console.log(`presentation ${id} paused: ${paused.status()}`);
      const gone = await request.delete(`/api/v1/playlists/${id}`);
      console.log(`presentation ${id} deleted: ${gone.status()}`);
    }
  }
  expect(consoleErrors).toEqual([]);
});
