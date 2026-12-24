import { test, expect } from "@playwright/test";
import {
  pickPlaylistScene,
  lostCutLanded,
  programRestoreTarget,
  sameProgram,
  type GateCut,
} from "./pp-scenes";
import type { PlaylistRow } from "./program-state";

function row(id: number, ndi: string, over: Partial<PlaylistRow> = {}): PlaylistRow {
  return { id, name: `pl${id}`, ndi_output_name: ndi, is_active: true, kind: "youtube", ...over };
}

const ROWS: PlaylistRow[] = [
  row(1, "SP-fast"),
  row(2, "SP-slow"),
  row(3, "SP-worship"),
  row(4, "SP-warmup"),
  row(5, "SP-dabing", { kind: "dabing" }),
];
const VIDEOS = new Map<number, number>([
  [1, 40],
  [2, 30],
  [3, 25],
  [4, 5],
  [5, 3],
]);

test.describe("PP's playlist scene (#229)", () => {
  test("sp-slow first, as the SNV suites do", () => {
    expect(pickPlaylistScene(ROWS, [], VIDEOS)).toEqual({ scene: "sp-slow", playlistId: 2 });
  });

  test("a refused playlist, one with no playable video, and the Dabing one are never picked", () => {
    expect(pickPlaylistScene(ROWS, [2], VIDEOS)).toEqual({ scene: "sp-worship", playlistId: 3 });
    const noSlowVideos = new Map(VIDEOS).set(2, 0);
    expect(pickPlaylistScene(ROWS, [], noSlowVideos)).toEqual({
      scene: "sp-worship",
      playlistId: 3,
    });
    const onlyDabing = [row(5, "SP-dabing", { kind: "dabing" })];
    expect(pickPlaylistScene(onlyDabing, [], VIDEOS)).toBeNull();
  });

  test("a playlist missing from the playable counts has none", () => {
    expect(pickPlaylistScene([row(9, "SP-slow")], [], new Map())).toBeNull();
  });

  test("one playable video is enough", () => {
    expect(pickPlaylistScene([row(9, "SP-slow")], [], new Map([[9, 1]]))).toEqual({
      scene: "sp-slow",
      playlistId: 9,
    });
  });

  test("only sp-fast and sp-warmup left: the first of them, not nothing (pickBaselineScene)", () => {
    const rows = [row(1, "SP-fast"), row(4, "SP-warmup")];
    expect(pickPlaylistScene(rows, [], VIDEOS)).toEqual({ scene: "sp-fast", playlistId: 1 });
  });

  test("nothing to play is null", () => {
    expect(pickPlaylistScene([], [], VIDEOS)).toBeNull();
  });
});

test.describe("SP-program's restore after the PP gate (#229, #410)", () => {
  // The gate's playlist cut landed: playlist 4 owns the program from 1 000.
  const playlist: GateCut = { source: 4, landed: { source: 4, cut_boundary_100ns: 1_000 } };
  const ours = { source: 4, cut_boundary_100ns: 1_000 };

  test("the gate's own cut still on program goes back to the start source", () => {
    expect(programRestoreTarget(7, [playlist], ours)).toBe(7);
  });

  test("a switch since the gate's cut is kept: another source, or a cut away and back", () => {
    expect(programRestoreTarget(7, [playlist], { source: 7, cut_boundary_100ns: 2_000 })).toBeNull();
    expect(programRestoreTarget(7, [playlist], { source: 4, cut_boundary_100ns: 3_000 })).toBeNull();
  });

  test("the gate's second cut still on program puts the start back", () => {
    const second: GateCut = { source: 5, landed: { source: 5, cut_boundary_100ns: 2_000 } };
    const now = { source: 5, cut_boundary_100ns: 2_000 };
    expect(programRestoreTarget(7, [playlist, second], now)).toBe(7);
  });

  test("a lone refused cut changed nothing: nothing to put back", () => {
    const refused: GateCut = { source: 4, landed: null };
    expect(programRestoreTarget(7, [refused], { source: 7, cut_boundary_100ns: null })).toBeNull();
  });

  test("a refused cut after the gate's landed one still puts the start back", () => {
    // Playlist 4 landed, the next cut was refused: 4 is still the gate's.
    const refused: GateCut = { source: 5, landed: null };
    expect(programRestoreTarget(7, [playlist, refused], ours)).toBe(7);
  });

  test("an operator's cut between the gate's two cuts is kept", () => {
    const refused: GateCut = { source: 5, landed: null };
    const operator = { source: 9, cut_boundary_100ns: 1_500 };
    expect(programRestoreTarget(7, [playlist, refused], operator)).toBeNull();
  });

  test("nothing to put back: no cut, no start, or already on the start source", () => {
    expect(programRestoreTarget(7, [], ours)).toBeNull();
    expect(programRestoreTarget(null, [playlist], ours)).toBeNull();
    expect(programRestoreTarget(4, [playlist], ours)).toBeNull();
  });

  test("a cut whose POST threw counts when the program carries it on a new boundary", () => {
    const before = { source: 4, cut_boundary_100ns: 1_000 };
    const applied = { source: 7, cut_boundary_100ns: 2_000 };
    expect(lostCutLanded(7, before, applied)).toEqual(applied);
    // The gate's only cut, its answer lost: the restore still puts the start back.
    const lost: GateCut = { source: 7, landed: lostCutLanded(7, before, applied) };
    expect(programRestoreTarget(4, [lost], applied)).toBe(4);
  });

  test("a cut whose POST threw counts for nothing when it cannot be told it landed", () => {
    const before = { source: 4, cut_boundary_100ns: 1_000 };
    // Not applied: another source, or the old boundary still.
    expect(lostCutLanded(7, before, { source: 4, cut_boundary_100ns: 1_000 })).toBeNull();
    expect(lostCutLanded(7, before, { source: 9, cut_boundary_100ns: 3_000 })).toBeNull();
    // Already on that source: the cut moved nothing.
    const already = { source: 7, cut_boundary_100ns: 2_000 };
    expect(lostCutLanded(7, already, { ...already })).toBeNull();
    // An unreadable read either side.
    expect(lostCutLanded(7, null, { source: 7, cut_boundary_100ns: 2_000 })).toBeNull();
    expect(lostCutLanded(7, before, null)).toBeNull();
    // A source restored at startup (null boundary) cut away from: a boundary appears.
    const restored = { source: 4, cut_boundary_100ns: null };
    expect(lostCutLanded(7, restored, { source: 7, cut_boundary_100ns: 5 })).toEqual({
      source: 7,
      cut_boundary_100ns: 5,
    });
  });

  test("the same program is the same source owning since the same boundary", () => {
    expect(sameProgram(ours, { ...ours })).toBe(true);
    expect(sameProgram(ours, { ...ours, source: 5 })).toBe(false);
    expect(sameProgram(ours, { ...ours, cut_boundary_100ns: 1_001 })).toBe(false);
    const restored = { source: 4, cut_boundary_100ns: null };
    expect(sameProgram(restored, { ...restored })).toBe(true);
    expect(sameProgram(restored, ours)).toBe(false);
  });
});
