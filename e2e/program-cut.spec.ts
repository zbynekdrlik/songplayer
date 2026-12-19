/**
 * #410: the post-deploy suites' scene vocabulary over SongPlayer's own cut
 * API (`program-cut.ts`), pure: no browser, no box.
 */

import { test, expect } from "@playwright/test";
import {
  BLANK_SCENE,
  OBS_MANUAL,
  PROGRAM_BLANK_ID,
  PROGRAM_INPUT_ID,
  PROGRAM_SHARE_ID,
  SHARE_SCENE,
  catalogScenes,
  cutFailure,
  cutSettled,
  isBlankScene,
  listedScenes,
  sourceForScene,
} from "./program-cut";
import type { PlaylistRow } from "./program-state";

function row(id: number, ndi: string, over: Partial<PlaylistRow> = {}): PlaylistRow {
  return { id, name: `pl${id}`, ndi_output_name: ndi, is_active: true, kind: "youtube", ...over };
}

const ROWS: PlaylistRow[] = [
  row(1, "SP-fast"),
  row(2, "SP-slow"),
  row(3, "SP-worship", { is_active: false }),
  row(4, "SP-test", { kind: "test" }),
  row(5, "SP-x"),
  row(6, "sp-X"),
];

test.describe("the scene catalog (#410)", () => {
  test("active, named, lowercased, a shared name is nobody's", () => {
    const rows = [
      row(1, "SP-Fast"),
      row(2, " "),
      row(3, "SP-slow", { is_active: false }),
      row(4, "SP-x"),
      row(5, "sp-X"),
      row(6, "SP-worship"),
    ];
    expect([...catalogScenes(rows).entries()]).toEqual([
      ["sp-fast", 1],
      ["sp-worship", 6],
    ]);
  });

  test("a playlist named Blank, in any case, names no scene (#245: the name stays the black's)", () => {
    expect([...catalogScenes([row(1, "BLANK"), row(2, "SP-slow")]).entries()]).toEqual([
      ["sp-slow", 2],
    ]);
  });

  test("the scenes a suite may park on leave out the hidden test playlist", () => {
    expect(listedScenes(ROWS)).toEqual(["sp-fast", "sp-slow"]);
    expect([...catalogScenes(ROWS).keys()]).toContain("sp-test");
  });
});

test.describe("a scene's program source (#410)", () => {
  test("SongPlayer's own sources by their resolver names", () => {
    expect(sourceForScene(OBS_MANUAL, ROWS)).toBe(PROGRAM_INPUT_ID);
    expect(sourceForScene(SHARE_SCENE, ROWS)).toBe(PROGRAM_SHARE_ID);
    for (const blank of [BLANK_SCENE, "blank", "BLANK"]) {
      expect(sourceForScene(blank, ROWS), blank).toBe(PROGRAM_BLANK_ID);
    }
    expect(isBlankScene("Blanks")).toBe(false);
  });

  test("a playlist's scene, ASCII case ignored, the test playlist included", () => {
    expect(sourceForScene("sp-slow", ROWS)).toBe(2);
    expect(sourceForScene("SP-FAST", ROWS)).toBe(1);
    expect(sourceForScene("sp-test", ROWS)).toBe(4);
  });

  test("an inactive or shared name, or a cg OBS scene, names no source", () => {
    for (const scene of ["sp-worship", "sp-x", "INTRO", "obs manuál", ""]) {
      expect(sourceForScene(scene, ROWS), scene).toBeNull();
    }
  });
});

test.describe("a cut's landing (#410)", () => {
  const program = { source: 2, cut_boundary_100ns: 7, transition: { active: null } };

  test("the source on program and no window running", () => {
    expect(cutSettled(program, 2)).toBe(true);
  });

  test("another source, or a fade (or its cue wait) still running, is not settled", () => {
    expect(cutSettled(program, 1)).toBe(false);
    expect(cutSettled({ ...program, source: null }, 2)).toBe(false);
    const fading = { ...program, transition: { active: { from: 1, to: 2, progress: 0 } } };
    expect(cutSettled(fading, 2)).toBe(false);
  });

  test("a 200 is a cut; a refusal or an unknown source is named with its answer", () => {
    expect(cutFailure(2, 200, "{}")).toBeNull();
    expect(cutFailure(9, 409, '{"reason":"no_scene"}')).toBe(
      'POST /api/v1/program/cut {"source": 9} refused: HTTP 409 {"reason":"no_scene"}',
    );
    expect(cutFailure(-1, 404, "the NDI input is disabled or has no source")).toBe(
      'POST /api/v1/program/cut {"source": -1} unknown source: HTTP 404 the NDI input is disabled or has no source',
    );
    expect(cutFailure(3, 500, "db")).toBe('POST /api/v1/program/cut {"source": 3} failed: HTTP 500 db');
  });
});
