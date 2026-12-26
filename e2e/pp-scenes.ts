/**
 * #229: which playlist the PP post-deploy subset cuts SP-program to, and what
 * it puts back, pure so the mock suite tests them (`pp-scenes.spec.ts`); the
 * box reads are `post-deploy-pp.spec.ts`. #410: every program switch is a cut
 * through SongPlayer's own API (`POST /api/v1/program/cut`,
 * `program-cut.ts`), the path Companion's module takes; the obs-websocket
 * facade on :4456 is deleted.
 *
 * - The PLAYLIST comes from SongPlayer's own scene catalog
 *   (`program-cut.ts::catalogScenes`, `playback/scene_catalog.rs`): an ACTIVE
 *   playlist's `ndi_output_name`, ASCII-lowercased, is its scene; a blank
 *   one, one named "Blank", or one another active playlist shares names
 *   none.
 * - What goes BACK after the gate: SP-program's start source, only while the
 *   program is still the gate's own last cut (`programRestoreTarget`). An
 *   operator's switch meanwhile is kept.
 */

import { pickBaselineScene } from "./obs-baseline-scene";
import { catalogScenes } from "./program-cut";
import { isDabing, type PlaylistRow } from "./program-state";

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
 * The source SP-program goes back to after the gate (a cut): the start
 * source, only while the program is still what the gate's newest LANDED cut
 * left (`sameProgram`: no switch since — every cut to another source moves
 * the cut boundary) and it is not on the start source already. A refused cut
 * moved nothing, so after one the program is the gate's only while it is
 * still its cut before. `null` otherwise: nothing was on program at the
 * start, no cut of the gate landed, or someone switched since. Known limit: a
 * fleet date step between the cut and the read relabels the wire stamp, so
 * the program reads as switched and stays (the safe side).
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
