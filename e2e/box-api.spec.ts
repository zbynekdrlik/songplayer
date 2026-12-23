/**
 * Unit tests for the post-deploy specs' dub pick (`box-api.ts`). Runs in the
 * ubuntu mock suite (playwright.config.ts): no browser and no box; these
 * `test()` blocks never touch the `page` fixture.
 */

import { test, expect } from "@playwright/test";
import { decodesSince, pickReadyDub, type DabingList, type HealthRow } from "./box-api";

const DABING = 648;
const list = (...videos: DabingList["videos"]): DabingList => ({ playlist_id: DABING, videos });

test.describe("pickReadyDub", () => {
  test("a ready dub of another playlist is never the Dabing sample (#184)", () => {
    // The live list on 6.11.2026: a song of playlist 516 with a dub came first.
    // ▶ on its row plays it on 516, so the Dabing pipeline never decodes.
    const body = list(
      { video_id: 351, playlist_id: 516, dub_status: "ready" },
      { video_id: 344, playlist_id: DABING, dub_status: "ready" },
    );
    expect(pickReadyDub(body)).toBe(344);
    expect(pickReadyDub(body, 351)).toBe(344);
  });

  test("the preferred dub wins among the Dabing playlist's ready ones", () => {
    const body = list(
      { video_id: 1, playlist_id: DABING, dub_status: "ready" },
      { video_id: 2, playlist_id: DABING, dub_status: "ready" },
      { video_id: 3, playlist_id: DABING, dub_status: "synth" },
    );
    expect(pickReadyDub(body, 2)).toBe(2);
    expect(pickReadyDub(body, 3)).toBe(1);
    expect(pickReadyDub(body)).toBe(1);
  });

  test("no ready dub on the Dabing playlist picks nothing", () => {
    expect(pickReadyDub(list({ video_id: 351, playlist_id: 516, dub_status: "ready" }))).toBeUndefined();
    expect(pickReadyDub(list())).toBeUndefined();
  });
});

test.describe("decodesSince: a playback proven after the click (#387)", () => {
  const row = (transport: string, last_heartbeat_ts?: string | null): HealthRow => ({
    playlist_id: 648,
    ndi_name: "SP-dabing",
    frames_submitted_last_5s: 150,
    state: "Paused",
    transport,
    last_heartbeat_ts,
  });
  const before = "2026-12-22T21:25:38.100Z";
  const after = "2026-12-22T21:25:43.100Z";

  test("only a Playing row of a later heartbeat counts", () => {
    expect(decodesSince(row("Playing", before), before)).toBe(false);
    expect(decodesSince(row("Paused", after), before)).toBe(false);
    expect(decodesSince(row("Playing", after), before)).toBe(true);
  });

  test("a pipeline with no row at the click counts from its first heartbeat", () => {
    expect(decodesSince(undefined, undefined)).toBe(false);
    expect(decodesSince(row("Playing", null), undefined)).toBe(false);
    expect(decodesSince(row("Playing", after), undefined)).toBe(true);
  });
});
