import { test, expect } from "@playwright/test";
import {
  cgRestoreTarget,
  isManualScene,
  pickManualScene,
  pickPlaylistScene,
  playlistNames,
  lostCutLanded,
  programRestoreTarget,
  sameProgram,
  type GateCut,
} from "./pp-scenes";
import { OBS_MANUAL } from "./program-cut";
import { AV_PROBE_SCENE } from "./obs-baseline-scene";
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

test.describe("PP's manual scene (#229)", () => {
  const scenes = ["Blank", "Svedectvo", "trailer", "sp-slow", AV_PROBE_SCENE, OBS_MANUAL];
  const notManual = `(a playlist's, the A/V probe's, "${OBS_MANUAL}" or SongPlayer's "Blank")`;
  const names = playlistNames(ROWS);

  test("the active playlists' names, lowercased", () => {
    expect([...names].sort()).toEqual(["sp-dabing", "sp-fast", "sp-slow", "sp-warmup", "sp-worship"]);
    expect(playlistNames([row(1, "SP-Fast", { is_active: false }), row(2, "  ")]).size).toBe(0);
  });

  test("by default the scene cg OBS already has on program", () => {
    const pick = pickManualScene({ configured: "", cgProgram: "Svedectvo", scenes, playlistNames: names });
    expect(pick).toEqual({ scene: "Svedectvo", why: "cg OBS's program scene" });
  });

  // #229 (owner 12.10.2026 "pick any"; 11.11.2026 a design that fails when an
  // optional thing is absent is a failure): with cg OBS on no manual scene the
  // gate takes the first manual scene in cg OBS's list, never a playlist's,
  // the probe's, OBS manual or Blank.
  test("cg OBS on a playlist's, the probe's, Blank or an unlisted scene: the first manual scene in the list", () => {
    for (const cgProgram of ["SP-Slow", AV_PROBE_SCENE, OBS_MANUAL, "Blank", "gone"]) {
      const pick = pickManualScene({ configured: "", cgProgram, scenes, playlistNames: names });
      expect(pick, cgProgram).toEqual({
        scene: "Svedectvo",
        why: `cg OBS's program scene "${cgProgram}" is not a manual scene; the first manual scene in cg OBS's list`,
      });
    }
    const pick = pickManualScene({
      configured: "",
      cgProgram: "Blank",
      scenes: ["sp-slow", "Blank", AV_PROBE_SCENE, OBS_MANUAL, "trailer", "Svedectvo"],
      playlistNames: names,
    });
    expect(pick, "the list's order decides").toEqual({
      scene: "trailer",
      why: `cg OBS's program scene "Blank" is not a manual scene; the first manual scene in cg OBS's list`,
    });
  });

  test("cg OBS with no manual scene at all fails, naming its scenes", () => {
    const only = ["Blank", "sp-slow", AV_PROBE_SCENE, OBS_MANUAL];
    const pick = pickManualScene({ configured: "", cgProgram: "Blank", scenes: only, playlistNames: names });
    expect(pick).toEqual({
      error:
        `cg OBS has no manual scene (each is a playlist's, the A/V probe's, "${OBS_MANUAL}" or ` +
        `SongPlayer's "Blank"): ${JSON.stringify(only)}`,
    });
  });

  test("PP_MANUAL_SCENE wins when it is a manual cg OBS scene", () => {
    const pick = pickManualScene({
      configured: " trailer ",
      cgProgram: "Svedectvo",
      scenes,
      playlistNames: names,
    });
    expect(pick).toEqual({ scene: "trailer", why: "PP_MANUAL_SCENE" });
  });

  test("Blank in any case is SongPlayer's own scene, never a manual one (#245)", () => {
    // "Blank" is SongPlayer's own black's name (source -2), and cg OBS's
    // scene of that name is black: no manual content to check (PP,
    // 12.10.2026: a gate that took it never landed as "OBS manuál").
    for (const scene of ["Blank", "blank", "BLANK"]) {
      expect(isManualScene(scene, names), scene).toBe(false);
    }
    for (const scene of ["Blank ", "Blanks", "sp-blank", "Svedectvo"]) {
      expect(isManualScene(scene, names), scene).toBe(true);
    }
  });

  // #229 (PP deploy 43001397048): PP_MANUAL_SCENE "test" was gone from PP's
  // cg OBS; an operator renaming or deleting a scene must not fail the deploy.
  test("a PP_MANUAL_SCENE cg OBS does not have falls back to cg OBS's program scene", () => {
    const pick = pickManualScene({ configured: "test", cgProgram: "trailer", scenes, playlistNames: names });
    expect(pick).toEqual({
      scene: "trailer",
      why: `PP_MANUAL_SCENE "test" is not one of cg OBS's scenes; cg OBS's program scene`,
    });
  });

  test("a PP_MANUAL_SCENE cg OBS does not have, cg OBS on Blank: the first manual scene in the list", () => {
    const pick = pickManualScene({ configured: "Nope", cgProgram: "Blank", scenes, playlistNames: names });
    expect(pick).toEqual({
      scene: "Svedectvo",
      why:
        `PP_MANUAL_SCENE "Nope" is not one of cg OBS's scenes; cg OBS's program scene "Blank" is not a ` +
        "manual scene; the first manual scene in cg OBS's list",
    });
  });

  test("a PP_MANUAL_SCENE that is a playlist's, the probe's, OBS manual or Blank fails", () => {
    for (const configured of ["sp-slow", AV_PROBE_SCENE, OBS_MANUAL, "Blank"]) {
      const pick = pickManualScene({ configured, cgProgram: "Svedectvo", scenes, playlistNames: names });
      expect(pick, configured).toEqual({
        error: `PP_MANUAL_SCENE "${configured}" is not a manual scene ${notManual}`,
      });
    }
  });

  test("a blank PP_MANUAL_SCENE is unset", () => {
    const pick = pickManualScene({ configured: "  ", cgProgram: "Svedectvo", scenes, playlistNames: names });
    expect(pick).toEqual({ scene: "Svedectvo", why: "cg OBS's program scene" });
  });
});

test.describe("SP-program's restore after the PP gate (#229, #410)", () => {
  // The gate's playlist cut landed: playlist 4 owns the program from 1 000.
  const playlist: GateCut = { source: 4, landed: { source: 4, cut_boundary_100ns: 1_000 } };
  const ours = { source: 4, cut_boundary_100ns: 1_000 };

  test("the gate's own cut still on program goes back to the start source", () => {
    expect(programRestoreTarget(-1, [playlist], ours)).toBe(-1);
  });

  test("a switch since the gate's cut is kept: another source, or a cut away and back", () => {
    expect(programRestoreTarget(-1, [playlist], { source: -1, cut_boundary_100ns: 2_000 })).toBeNull();
    expect(programRestoreTarget(-1, [playlist], { source: 4, cut_boundary_100ns: 3_000 })).toBeNull();
  });

  test("the gate's manual cut still on program puts the start back", () => {
    const manual: GateCut = { source: -1, landed: { source: -1, cut_boundary_100ns: 2_000 } };
    const now = { source: -1, cut_boundary_100ns: 2_000 };
    expect(programRestoreTarget(7, [playlist, manual], now)).toBe(7);
  });

  test("a lone refused cut changed nothing: nothing to put back", () => {
    const refused: GateCut = { source: 4, landed: null };
    expect(programRestoreTarget(-1, [refused], { source: -1, cut_boundary_100ns: null })).toBeNull();
  });

  test("a refused manual cut after the gate's playlist cut still puts the start back", () => {
    // Test 1 cut to playlist 4, test 2's cut to -1 was refused (the NDI
    // input is no source, 404): the playlist is still the gate's.
    const refused: GateCut = { source: -1, landed: null };
    expect(programRestoreTarget(-1, [playlist, refused], ours)).toBe(-1);
  });

  test("an operator's cut between the gate's two cuts is kept", () => {
    const refused: GateCut = { source: -1, landed: null };
    const operator = { source: 9, cut_boundary_100ns: 1_500 };
    expect(programRestoreTarget(-1, [playlist, refused], operator)).toBeNull();
  });

  test("nothing to put back: no cut, no start, or already on the start source", () => {
    expect(programRestoreTarget(-1, [], ours)).toBeNull();
    expect(programRestoreTarget(null, [playlist], ours)).toBeNull();
    expect(programRestoreTarget(4, [playlist], ours)).toBeNull();
  });

  test("a cut whose POST threw counts when the program carries it on a new boundary", () => {
    const before = { source: 4, cut_boundary_100ns: 1_000 };
    const applied = { source: -1, cut_boundary_100ns: 2_000 };
    expect(lostCutLanded(-1, before, applied)).toEqual(applied);
    // The gate's only cut, its answer lost: the restore still puts the start back.
    const lost: GateCut = { source: -1, landed: lostCutLanded(-1, before, applied) };
    expect(programRestoreTarget(4, [lost], applied)).toBe(4);
  });

  test("a cut whose POST threw counts for nothing when it cannot be told it landed", () => {
    const before = { source: 4, cut_boundary_100ns: 1_000 };
    // Not applied: another source, or the old boundary still.
    expect(lostCutLanded(-1, before, { source: 4, cut_boundary_100ns: 1_000 })).toBeNull();
    expect(lostCutLanded(-1, before, { source: 9, cut_boundary_100ns: 3_000 })).toBeNull();
    // Already on that source: the cut moved nothing.
    const already = { source: -1, cut_boundary_100ns: 2_000 };
    expect(lostCutLanded(-1, already, { ...already })).toBeNull();
    // An unreadable read either side.
    expect(lostCutLanded(-1, null, { source: -1, cut_boundary_100ns: 2_000 })).toBeNull();
    expect(lostCutLanded(-1, before, null)).toBeNull();
    // A source restored at startup (null boundary) cut away from: a boundary appears.
    const restored = { source: 4, cut_boundary_100ns: null };
    expect(lostCutLanded(-1, restored, { source: -1, cut_boundary_100ns: 5 })).toEqual({
      source: -1,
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

  test("a manual scene: not a playlist's name, the probe's, OBS manual or Blank", () => {
    const names = playlistNames(ROWS);
    expect(isManualScene("Svedectvo", names)).toBe(true);
    for (const s of ["SP-Slow", AV_PROBE_SCENE, OBS_MANUAL, "Blank", " "]) {
      expect(isManualScene(s, names), s).toBe(false);
    }
  });
});

test.describe("cg OBS's restore after the PP gate (#229)", () => {
  test("cg OBS is put back only when the gate moved it and it is still there", () => {
    expect(cgRestoreTarget({ from: "Svedectvo", to: "Blank" }, "Blank")).toBe("Svedectvo");
  });

  test("an operator's change after the press is kept", () => {
    expect(cgRestoreTarget({ from: "Svedectvo", to: "Blank" }, "Bannery")).toBeNull();
  });

  test("a gate that never moved cg OBS restores nothing", () => {
    expect(cgRestoreTarget(null, "Bannery")).toBeNull();
  });
});
