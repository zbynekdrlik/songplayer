/**
 * #410: the post-deploy suites switch SongPlayer's program through its own
 * HTTP API — `POST /api/v1/program/cut {"source"}`, the path Companion's
 * `songplayer-simple` module takes (companion-updater#99) — never through an
 * emulated OBS. The obs-websocket facade on :4456 the suites drove until #410
 * is deleted; cg OBS is driven (on its own websocket) only where a test
 * itself needs cg OBS (`obs-driver.ts`).
 *
 * - A SCENE is SongPlayer's name of a program source, the one resolver
 *   (`/api/v1/status.active_scene`): a playlist's catalog scene (the
 *   lowercased `ndi_output_name` of an ACTIVE playlist that no other active
 *   playlist shares and that is not "Blank", `playback/scene_catalog.rs`),
 *   "OBS manuál" (-1, the NDI input), "Blank" (-2, any ASCII case,
 *   SongPlayer's own black) or "Zdieľanie NB" (-3, the screen share).
 *   `sourceForScene` maps a scene back to its source.
 * - A press is a cut to that source (`ProgramDriver.switchScene`), then a
 *   wait until the program carries it and no transition window runs
 *   (`cutSettled`). A cut to the source already on program is the designed
 *   re-kick: the bus publishes a new on-air `seq`, and the playback
 *   authority plays a playlist paused out of band (`program-bus.md` "What is
 *   on air").
 * - A refused cut (409 `{reason, error}`: a playlist that is inactive or
 *   names no scene) or an unknown one (404: no such playlist, -1 while the
 *   NDI input is no source, -3 while nobody shares) throws, naming the
 *   answer (`cutFailure`).
 *
 * The decisions are pure and unit-tested in the ubuntu mock suite
 * (`program-cut.spec.ts`); `ProgramDriver` is the thin I/O.
 */

import { request as apiRequest, type APIRequestContext } from "@playwright/test";
import type { PlaylistRow } from "./program-state";

/** sp-core `PROGRAM_INPUT_ID` / `PROGRAM_INPUT_LABEL`: the NDI input. */
export const PROGRAM_INPUT_ID = -1;
export const OBS_MANUAL = "OBS manuál";

/** sp-core `PROGRAM_BLANK_ID` / `PROGRAM_BLANK_LABEL` (#245). */
export const PROGRAM_BLANK_ID = -2;
export const BLANK_SCENE = "Blank";

/** sp-core `PROGRAM_SHARE_ID` / `PROGRAM_SHARE_LABEL` (#360). */
export const PROGRAM_SHARE_ID = -3;
export const SHARE_SCENE = "Zdieľanie NB";

/** The kind of the hidden test playlist (#228): never a baseline scene. */
export const TEST_KIND = "test";

/** Rust's `to_ascii_lowercase` (the catalog's case rule: only ASCII folds). */
export function asciiLower(s: string): string {
  return s.replace(/[A-Z]/g, (c) => c.toLowerCase());
}

/** sp-core `is_blank_scene`: "Blank", ASCII case ignored. */
export function isBlankScene(scene: string): boolean {
  return asciiLower(scene) === asciiLower(BLANK_SCENE);
}

/**
 * The scene catalog (`SceneCatalog::new`): scene name → playlist id, sorted
 * by scene name. An active playlist's `ndi_output_name`, ASCII-lowercased, is
 * its scene; a blank one, one named "Blank" (SongPlayer's own black keeps the
 * name), or one another active playlist shares names none.
 */
export function catalogScenes(rows: PlaylistRow[]): Map<string, number> {
  const named = new Map<string, number[]>();
  for (const r of rows) {
    if (!r.is_active || r.ndi_output_name.trim() === "" || isBlankScene(r.ndi_output_name)) {
      continue;
    }
    const scene = asciiLower(r.ndi_output_name);
    named.set(scene, [...(named.get(scene) ?? []), r.id]);
  }
  const scenes = [...named.entries()]
    .filter(([, ids]) => ids.length === 1)
    .map(([scene, ids]): [string, number] => [scene, ids[0]])
    .sort(([a], [b]) => (a < b ? -1 : a > b ? 1 : 0));
  return new Map(scenes);
}

/**
 * The playlist scenes a suite may park the program on (`pickBaselineScene`'s
 * list): the catalog's, without the hidden test playlist's (#326 kept it out
 * of Companion's list too). Never "Blank", "OBS manuál" or the share: a
 * baseline must carry a playlist.
 */
export function listedScenes(rows: PlaylistRow[]): string[] {
  const kind = new Map(rows.map((r) => [r.id, r.kind]));
  return [...catalogScenes(rows).entries()]
    .filter(([, id]) => kind.get(id) !== TEST_KIND)
    .map(([scene]) => scene);
}

/** The program source `scene` names, or `null` when it names none (a cg OBS
 *  scene SongPlayer does not know, a playlist that names no scene). */
export function sourceForScene(scene: string, rows: PlaylistRow[]): number | null {
  if (scene === OBS_MANUAL) return PROGRAM_INPUT_ID;
  if (isBlankScene(scene)) return PROGRAM_BLANK_ID;
  if (scene === SHARE_SCENE) return PROGRAM_SHARE_ID;
  return catalogScenes(rows).get(asciiLower(scene)) ?? null;
}

/** `GET /api/v1/program` (and the cut's 200 answer), the fields read here. */
export interface ProgramView {
  source: number | null;
  /** The first boundary the selected source owns (a wire stamp); `null` for
   *  a source restored at startup. Only a cut to ANOTHER source moves it. */
  cut_boundary_100ns: number | null;
  transition: { active: unknown | null };
}

/** The cut to `source` has landed: the program carries it and no transition
 *  window runs (a fade, or its cue wait, is over). */
export function cutSettled(program: ProgramView, source: number): boolean {
  return program.source === source && program.transition.active === null;
}

/** Why a cut's answer is no cut (`null` for a 200): its status and body, the
 *  409's `{reason, error}` or the 404's text, named for the test log. */
export function cutFailure(source: number, status: number, body: string): string | null {
  if (status === 200) return null;
  const what = status === 409 ? "refused" : status === 404 ? "unknown source" : "failed";
  return `POST /api/v1/program/cut {"source": ${source}} ${what}: HTTP ${status} ${body}`;
}

/** Sleep `ms`. */
function sleep(ms: number): Promise<void> {
  return new Promise((r) => setTimeout(r, ms));
}

/**
 * SongPlayer's program, driven through its own HTTP API (the file doc). The
 * method names follow the scene vocabulary the suites already use.
 */
export class ProgramDriver {
  private constructor(private readonly ctx: APIRequestContext) {}

  /** A driver on its own request context against `baseURL` (SongPlayer's
   *  `:8920`): it outlives a test's `request` fixture, for `afterAll`. */
  static async connect(baseURL: string): Promise<ProgramDriver> {
    return new ProgramDriver(await apiRequest.newContext({ baseURL }));
  }

  /** SongPlayer's program scene (`/api/v1/status.active_scene`, the one
   *  resolver), `null` while nothing is on program. */
  async currentProgramScene(): Promise<string | null> {
    const resp = await this.ctx.get("/api/v1/status", { timeout: 10_000 });
    if (!resp.ok()) throw new Error(`GET /api/v1/status: HTTP ${resp.status()}`);
    const status = (await resp.json()) as { active_scene?: string | null };
    return status.active_scene ?? null;
  }

  /** Every playlist (`GET /api/v1/playlists`). */
  async playlists(): Promise<PlaylistRow[]> {
    const resp = await this.ctx.get("/api/v1/playlists", { timeout: 10_000 });
    if (!resp.ok()) throw new Error(`GET /api/v1/playlists: HTTP ${resp.status()}`);
    return (await resp.json()) as PlaylistRow[];
  }

  /** The playlist scenes a suite may park on (`listedScenes`). */
  async listScenes(): Promise<string[]> {
    return listedScenes(await this.playlists());
  }

  /** `GET /api/v1/program`. */
  async program(): Promise<ProgramView> {
    const resp = await this.ctx.get("/api/v1/program", { timeout: 10_000 });
    if (!resp.ok()) throw new Error(`GET /api/v1/program: HTTP ${resp.status()}`);
    return (await resp.json()) as ProgramView;
  }

  /** Cut the program to `source`; the cut's answer, or a throw naming why
   *  it is no cut (`cutFailure`). */
  async cut(source: number): Promise<ProgramView> {
    const resp = await this.ctx.post("/api/v1/program/cut", {
      data: { source },
      timeout: 10_000,
    });
    const body = await resp.text();
    const failure = cutFailure(source, resp.status(), body);
    if (failure !== null) throw new Error(failure);
    return JSON.parse(body) as ProgramView;
  }

  /**
   * Put `scene` on program and wait until the cut has landed (`cutSettled`),
   * then a short settle for the playback authority's wake. Default bound 8 s:
   * a program transition of up to ~7 s plus the cue wait; a longer fade (the
   * cap is 10 s, ~10.6 s with the cue wait) needs a larger `timeoutMs`.
   */
  async switchScene(scene: string, timeoutMs = 8000): Promise<void> {
    const source = sourceForScene(scene, await this.playlists());
    if (source === null) {
      throw new Error(
        `"${scene}" names no program source of SongPlayer's (not a playlist's catalog scene, ` +
          `"${OBS_MANUAL}", "${BLANK_SCENE}" or "${SHARE_SCENE}")`,
      );
    }
    await this.cut(source);
    const deadline = Date.now() + timeoutMs;
    for (;;) {
      const program = await this.program();
      if (cutSettled(program, source)) break;
      if (Date.now() >= deadline) {
        throw new Error(
          `the cut to "${scene}" (source ${source}) did not settle within ${timeoutMs} ms ` +
            `(program source ${program.source}, transition active ${JSON.stringify(program.transition.active)})`,
        );
      }
      await sleep(150);
    }
    await sleep(400);
  }

  async disconnect(): Promise<void> {
    try {
      await this.ctx.dispose();
    } catch {
      // Ignore errors during dispose.
    }
  }
}
