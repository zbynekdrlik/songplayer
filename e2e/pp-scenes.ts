/**
 * #229: which sources the PP post-deploy subset cuts SP-program to, which
 * manual scene it sets on cg OBS, and what it puts back, pure so the mock
 * suite tests them (`pp-scenes.spec.ts`); the box reads are
 * `post-deploy-pp.spec.ts`. #410: every program switch is a cut through
 * SongPlayer's own API (`POST /api/v1/program/cut`, `program-cut.ts`), the
 * path Companion's module takes; the obs-websocket facade on :4456 is
 * deleted.
 *
 * - The PLAYLIST comes from SongPlayer's own scene catalog
 *   (`program-cut.ts::catalogScenes`, `playback/scene_catalog.rs`): an ACTIVE
 *   playlist's `ndi_output_name`, ASCII-lowercased, is its scene; a blank
 *   one, one named "Blank", or one another active playlist shares names
 *   none. PP's cg OBS has no `sp-*` scene of its own.
 * - The MANUAL scene (`pickManualScene`, #229 ROZHODNUTÉ 11.11.2026, under
 *   the owner's "pick any scene, I don't care at this phase", 12.10.2026, and
 *   "a design that fails when an optional thing is absent is a failure",
 *   11.11.2026): the repo variable `PP_MANUAL_SCENE` when cg OBS has it;
 *   else the scene cg OBS already has on program when that is a manual scene
 *   (the gate then leaves what cg OBS shows as it is); else the first manual
 *   scene in cg OBS's list. The gate sets it on cg OBS (its own websocket),
 *   then cuts SP-program to "OBS manuál" (-1), as Companion's manual keys do
 *   (their OBS action, then `cut -1`). The choice and
 *   why are logged, so an operator renaming or deleting a scene never fails
 *   the deploy. A configured scene that exists but is not a manual one still
 *   fails, and so does a cg OBS with no manual scene at all. The gate puts cg
 *   OBS back afterwards (`cgRestoreTarget`). A manual
 *   scene that itself shows `SP-program` would loop the program into itself
 *   once it is on "OBS manuál"; nothing here can see that (a precondition,
 *   `peer-exchange.md` "PP deploy").
 * - What goes BACK after the gate: SP-program's start source only while the
 *   program is still the gate's own last cut (`programRestoreTarget`), cg
 *   OBS's scene only while the gate's move is still there
 *   (`cgRestoreTarget`). An operator's switch meanwhile is kept.
 */

import { AV_PROBE_SCENE } from "./av-sync-probe";
import { pickBaselineScene } from "./obs-baseline-scene";
import { OBS_MANUAL, asciiLower, catalogScenes, isBlankScene } from "./program-cut";
import { isDabing, type PlaylistRow } from "./program-state";

/** Every name an active playlist carries (lowercased): a press of one of
 *  them is never the manual-scene test. */
export function playlistNames(rows: PlaylistRow[]): Set<string> {
  return new Set(
    rows
      .filter((r) => r.is_active && r.ndi_output_name.trim() !== "")
      .map((r) => asciiLower(r.ndi_output_name)),
  );
}

/**
 * The playlist scene the gate puts on program: a catalog scene whose
 * playlist is not refused (`GET /api/v1/program` → `cut_refused`), not the
 * Dabing one, and has a playable video (`playable`: playlist id → its
 * normalized videos; missing = none). Among those, the SNV suites' baseline
 * discipline (`pickBaselineScene`): `sp-slow`, else any `sp-*` but `sp-fast`,
 * `sp-warmup` and `sp-90s` (#230: a cut to it holds the node's background
 * jobs for 4 h), else a catalog scene that is not `sp-*`, else the first that
 * is not `sp-90s` (so `sp-fast` or `sp-warmup` when they are all that is
 * left: a playlist is still tested; `sp-90s` only when it is the one there
 * is). `null` when there is none.
 */
export function pickPlaylistScene(
  rows: PlaylistRow[],
  refused: number[],
  playable: Map<number, number>,
): { scene: string; playlistId: number } | null {
  const byId = new Map(rows.map((r) => [r.id, r]));
  const candidates = [...catalogScenes(rows).entries()].filter(([, id]) => {
    const row = byId.get(id);
    return row !== undefined && !refused.includes(id) && !isDabing(row) && (playable.get(id) ?? 0) > 0;
  });
  if (candidates.length === 0) return null;
  const names = candidates.map(([scene]) => scene);
  const scene = pickBaselineScene(names);
  return { scene, playlistId: candidates[names.indexOf(scene)][1] };
}

/** What the manual-scene pick reads. */
export interface ManualSceneInput {
  /** `PP_MANUAL_SCENE` (may be blank). */
  configured: string;
  /** cg OBS's own program scene, read on cg OBS just before the press. */
  cgProgram: string;
  /** cg OBS's scenes (its own `GetSceneList`). */
  scenes: string[];
  /** `playlistNames(rows)`. */
  playlistNames: Set<string>;
}

/** A manual scene: not blank, none of the active playlists' names
 *  (`playlistNames`), not the A/V gate's probe scene, not "OBS manuál", not
 *  "Blank" (any ASCII case: SongPlayer's own black's name, #245, and cg
 *  OBS's black scene: no content to check). */
export function isManualScene(scene: string, playlistNames: Set<string>): boolean {
  return (
    scene.trim() !== "" &&
    !playlistNames.has(asciiLower(scene)) &&
    scene !== AV_PROBE_SCENE &&
    scene !== OBS_MANUAL &&
    !isBlankScene(scene)
  );
}

/**
 * The manual scene the gate presses, and why (#229, ROZHODNUTÉ 11.11.2026):
 *
 * 1. `PP_MANUAL_SCENE` (trimmed; blank = unset) when it is one of cg OBS's
 *    scenes — it must then be a manual one (`isManualScene`), else an error;
 * 2. else cg OBS's own program scene when it is listed and a manual scene;
 * 3. else the first manual scene in cg OBS's list (its order);
 * 4. else an error naming cg OBS's scenes.
 *
 * A `PP_MANUAL_SCENE` cg OBS does not have (an operator renamed or deleted
 * it) is named in `why` and falls through to 2.
 */
export function pickManualScene(o: ManualSceneInput): { scene: string; why: string } | { error: string } {
  const manual = (s: string) => isManualScene(s, o.playlistNames);
  const configured = o.configured.trim();
  let missing = "";
  if (configured !== "") {
    if (o.scenes.includes(configured)) {
      if (!manual(configured)) {
        return {
          error: `PP_MANUAL_SCENE "${configured}" is not a manual scene (a playlist's, the A/V probe's, "${OBS_MANUAL}" or SongPlayer's "Blank")`,
        };
      }
      return { scene: configured, why: "PP_MANUAL_SCENE" };
    }
    missing = `PP_MANUAL_SCENE "${configured}" is not one of cg OBS's scenes; `;
  }
  if (o.scenes.includes(o.cgProgram) && manual(o.cgProgram)) {
    return { scene: o.cgProgram, why: `${missing}cg OBS's program scene` };
  }
  const first = o.scenes.find(manual);
  if (first !== undefined) {
    return {
      scene: first,
      why: `${missing}cg OBS's program scene "${o.cgProgram}" is not a manual scene; the first manual scene in cg OBS's list`,
    };
  }
  return {
    error:
      `${missing}cg OBS has no manual scene (each is a playlist's, the A/V probe's, "${OBS_MANUAL}" or ` +
      `SongPlayer's "Blank"): ${JSON.stringify(o.scenes)}`,
  };
}

/** The cg OBS scene the gate puts back after its manual press: the scene cg
 *  OBS was on (`moved.from`) when the gate moved it to `moved.to` and cg OBS
 *  is still there (`now`); `null` otherwise — a gate that never moved cg OBS
 *  restores nothing, and an operator's later change is kept. */
export function cgRestoreTarget(
  moved: { from: string; to: string } | null,
  now: string,
): string | null {
  return moved !== null && now === moved.to ? moved.from : null;
}

/** A program the API reported: its source and the first boundary that source
 *  owns (`cut_boundary_100ns`, a wire stamp; only a cut to ANOTHER source
 *  moves it, `null` for a source restored at startup). */
export interface ProgramMark {
  source: number | null;
  cut_boundary_100ns: number | null;
}

/** A cut the gate sent (`POST /api/v1/program/cut`), recorded before it was
 *  sent: `landed` = its 200 answer's program, `null` while it is unknown or
 *  when the cut was refused (409 / 404: it moved nothing). */
export interface GateCut {
  source: number;
  landed: ProgramMark | null;
}

/**
 * What a cut whose POST threw (a timeout, a reset) landed as, read back
 * from the program: the program read AFTER the throw (`after`) when it
 * carries the cut's source and its cut boundary moved since the read made
 * right BEFORE the POST (`before`): only a cut to another source moves it,
 * so the server applied this cut. `null` otherwise: not applied, an
 * unreadable read either side (it cannot be told), or the program already
 * on that source before (a cut to it moves nothing, and nothing needs
 * putting back for it).
 */
export function lostCutLanded(
  source: number,
  before: ProgramMark | null,
  after: ProgramMark | null,
): ProgramMark | null {
  if (before === null || after === null || after.source !== source) return null;
  return after.cut_boundary_100ns !== before.cut_boundary_100ns ? after : null;
}

/** The same program: the same source owning since the same boundary. */
export function sameProgram(a: ProgramMark, b: ProgramMark): boolean {
  return a.source === b.source && a.cut_boundary_100ns === b.cut_boundary_100ns;
}

/**
 * The source SP-program goes back to after the gate (a cut, which never
 * touches cg OBS): the start source, only while the program is still what
 * the gate's newest LANDED cut left (`sameProgram`: no switch since — every
 * cut to another source moves the cut boundary) and it is not on the start
 * source already. A refused cut moved nothing, so after one the program is
 * the gate's only while it is still its cut before. `null` otherwise:
 * nothing was on program at the start, no cut of the gate landed, or
 * someone switched since. Known limit: a fleet date step between the cut
 * and the read relabels the wire stamp, so the program reads as switched
 * and stays (the safe side).
 */
export function programRestoreTarget(
  start: number | null,
  cuts: GateCut[],
  now: ProgramMark,
): number | null {
  const last = [...cuts].reverse().find((c) => c.landed !== null)?.landed ?? null;
  if (start === null || last === null || !sameProgram(last, now)) return null;
  return now.source === start ? null : start;
}
