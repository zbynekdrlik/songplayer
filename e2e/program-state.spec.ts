/**
 * Unit tests for the pure program-state classifier (#184).
 *
 * Runs in the ubuntu mock suite (playwright.config.ts): no browser, no box,
 * never touches the `page` fixture. It pins the branch decision the post-deploy
 * Dabing + preview specs rely on. The operator may leave ANY sp-* scene on
 * program after an event (`sp-dabing` on 25.9.2026), and each spec must pick
 * the branch that matches.
 */

import { test, expect } from "@playwright/test";
import {
  classifyProgram,
  describeProgram,
  isDabing,
  isSongPlaylist,
  PlaylistRow,
  songTarget,
} from "./program-state";

const PLAYLISTS: PlaylistRow[] = [
  { id: 4, name: "ytslow", ndi_output_name: "SP-slow", is_active: true, kind: "youtube" },
  { id: 7, name: "ytfast", ndi_output_name: "SP-fast", is_active: true, kind: "youtube" },
  { id: 184, name: "ytlive", ndi_output_name: "SP-live", is_active: true, kind: "custom" },
  { id: 648, name: "Dabing", ndi_output_name: "SP-dabing", is_active: true, kind: "dabing" },
  { id: 1432, name: "fotky", ndi_output_name: "SP-pres1432", is_active: true, kind: "presentation" },
  { id: 9, name: "ytold", ndi_output_name: "SP-old", is_active: false, kind: "youtube" },
];

test.describe("program-state classifier (#184)", () => {
  test("isDabing keys on kind == dabing only", () => {
    expect(isDabing(PLAYLISTS[3])).toBe(true);
    expect(isDabing(PLAYLISTS[0])).toBe(false);
    expect(isDabing(PLAYLISTS[2])).toBe(false);
  });

  test("sp-dabing alone on program: Dabing ON, no regular playlist (the 25.9 state)", () => {
    const s = classifyProgram("sp-dabing", [648], PLAYLISTS);
    expect(s.dabingOnProgram).toBe(true);
    expect(s.regularOnProgram).toEqual([]);
    expect(s.onProgram.map((p) => p.id)).toEqual([648]);
    expect(describeProgram(s)).toContain("dabing=ON");
  });

  test("a regular scene on program: Dabing OFF, that playlist is the regular one", () => {
    const s = classifyProgram("sp-slow", [4], PLAYLISTS);
    expect(s.dabingOnProgram).toBe(false);
    expect(s.regularOnProgram.map((p) => p.ndi_output_name)).toEqual(["SP-slow"]);
  });

  test("Dabing + a regular playlist both on program: both flags, regular keeps order", () => {
    const s = classifyProgram("mixed", [7, 648, 184], PLAYLISTS);
    expect(s.dabingOnProgram).toBe(true);
    expect(s.regularOnProgram.map((p) => p.id)).toEqual([7, 184]);
    expect(s.onProgram.map((p) => p.id)).toEqual([7, 648, 184]);
  });

  test("nothing on program: empty sets, Dabing OFF", () => {
    const s = classifyProgram(null, [], PLAYLISTS);
    expect(s.dabingOnProgram).toBe(false);
    expect(s.regularOnProgram).toEqual([]);
    expect(s.onProgram).toEqual([]);
    expect(describeProgram(s)).toContain("scene=none");
  });

  test("an on-program id with no playlist row throws (fail loudly, never guess)", () => {
    expect(() => classifyProgram("sp-ghost", [999], PLAYLISTS)).toThrow(/playlist 999/);
  });

  // #378: the owner's photo presentation on program (12.12.2026) is no song
  // playlist — it has no mixer and no preview while it stands still.
  test("a presentation on program is no regular playlist", () => {
    const s = classifyProgram("pres", [1432], PLAYLISTS);
    expect(s.presentationOnProgram).toBe(true);
    expect(s.regularOnProgram).toEqual([]);
    expect(s.dabingOnProgram).toBe(false);
    expect(describeProgram(s)).toContain("presentation=ON");
  });

  test("isSongPlaylist: youtube and custom only", () => {
    expect(PLAYLISTS.filter(isSongPlaylist).map((p) => p.id)).toEqual([4, 7, 184, 9]);
  });

  test("songTarget: the decoding song playlist on program first", () => {
    const s = classifyProgram("sp-slow", [4], PLAYLISTS);
    expect(songTarget(s, new Set([4, 7]), PLAYLISTS)).toEqual({ row: PLAYLISTS[0], start: false });
  });

  test("songTarget: a still program is never started, an active song playlist off it is", () => {
    const pres = classifyProgram("pres", [1432], PLAYLISTS);
    expect(songTarget(pres, new Set(), PLAYLISTS)).toEqual({ row: PLAYLISTS[0], start: true });
    const paused = classifyProgram("sp-slow", [4], PLAYLISTS);
    expect(songTarget(paused, new Set(), PLAYLISTS)).toEqual({ row: PLAYLISTS[1], start: true });
  });

  test("songTarget: one already decoding off program is taken as it is", () => {
    const pres = classifyProgram("pres", [1432], PLAYLISTS);
    expect(songTarget(pres, new Set([184]), PLAYLISTS)).toEqual({ row: PLAYLISTS[2], start: false });
  });

  test("songTarget: no active song playlist off program throws", () => {
    const only = PLAYLISTS.filter((p) => p.id === 4 || p.id === 1432);
    const s = classifyProgram("sp-slow", [4], only);
    expect(() => songTarget(s, new Set(), only)).toThrow(/no active song playlist/);
  });
});
