/**
 * #317: the decisions of the post-deploy GPU clocks gate
 * (`post-deploy-gpu-clocks.spec.ts`), pure and unit-tested in the mock suite
 * (`gpu-clocks-gate.spec.ts`).
 *
 * The defect (measured on resolume-snv, 19.12.2026): 2.2–3.0 s after the end
 * of a 3840×2160 hardware decode the NVIDIA driver set the GPU's clocks anew
 * and the whole GPU stood still for 40–190 ms, 16 of 16 times; with both
 * clocks fixed, which SongPlayer does while it plays video, 0 of 16.
 */

import { PlaylistRow } from "./program-state";

/** `GET /api/v1/status` `gpu_clocks` (`sp_core::gpu_clocks`). */
export interface GpuClocks {
  enabled: boolean;
  /** `off` | `idle` | `held` | `held_partly` | `refused` | `no_nvidia`. */
  state: string;
  graphics_mhz: number | null;
  memory_mhz: number | null;
  since_ms: number | null;
  error: string | null;
}

/** The fields of `GET /api/v1/status` `video_decode` the gate reads. */
export interface VideoDecode {
  hw_decode: boolean;
  hw_requested: number;
  open_fallbacks: number;
}

/** One late step of a MAX boundary (`max.late_events`, the last 32). */
export interface LateEvent {
  utc_ms: number;
  kind: string;
  late_us: number;
}

/** The fields of `GET /api/v1/program` `max` the gate reads. */
export interface MaxRead {
  state: string;
  submitted: number;
  late_events: LateEvent[];
}

/** A row of `GET /api/v1/playlists/{id}/videos` the gate reads. */
export interface VideoRow {
  id: number;
  title: string;
  song?: string | null;
  normalized: boolean;
  duration_ms?: number | null;
  video_width?: number | null;
  video_height?: number | null;
}

/** A playlist row with its mode. */
export type ModePlaylist = PlaylistRow & { playback_mode: string };

/** The gate's song: 4K, as downloaded. */
export const SONG_WIDTH = 3840;
export const SONG_HEIGHT = 2160;
/** Long enough to play one round without ending by itself. */
export const MIN_SONG_MS = 30_000;

/** A MAX step this late is a stall: the defect's were 38–186 ms late, and
 *  with the clocks fixed none came near. */
export const STALL_US = 20_000;

/** MAX boundaries that must go out in the 5 s after the pause (30 a second;
 *  a stall coalesces a few): the silence of a thread that does not run is
 *  no proof. */
export const MIN_WATCHED = 100;

/** Why the clocks are not held; empty when they are. */
export function heldFailures(clocks: GpuClocks | undefined): string[] {
  if (!clocks) return ["GET /api/v1/status has no gpu_clocks block"];
  if (!clocks.enabled) {
    return ["gpu_clocks_hold is off on this PC: the wall stops at every 4K song's end"];
  }
  if (clocks.state === "held") return [];
  return [`the GPU's clocks are ${clocks.state}, not held: ${clocks.error ?? "no reason given"}`];
}

/** The late MAX steps of `after` that `before` does not have: told apart by
 *  their own stamps, never by this machine's clock. */
export function newLateEvents(before: LateEvent[], after: LateEvent[]): LateEvent[] {
  const key = (e: LateEvent) => `${e.utc_ms}/${e.kind}`;
  const seen = new Set(before.map(key));
  return after.filter((e) => !seen.has(key(e)));
}

/** One round: the 4K song played off program, then paused. */
export interface Round {
  /** `video_decode` before the play and just before the pause. */
  decodeBefore: VideoDecode;
  decodePlaying: VideoDecode;
  /** `gpu_clocks` just before the pause. */
  clocks: GpuClocks | undefined;
  /** `max` just before the pause and 5 s after it. */
  maxBefore: MaxRead;
  maxAfter: MaxRead;
}

/** Why a round fails; empty when the end of the 4K decode stopped nothing
 *  and the round really was one. */
export function roundFailures(round: Round): string[] {
  const failures = heldFailures(round.clocks);
  const { decodeBefore, decodePlaying, maxBefore, maxAfter } = round;
  if (!decodePlaying.hw_decode) {
    failures.push("video_hw_decode is off: no 4K hardware decode ended, nothing is proven");
  }
  if (decodePlaying.hw_requested <= decodeBefore.hw_requested) {
    failures.push("no song was opened on the GPU path: no 4K decode ended, nothing is proven");
  }
  if (decodePlaying.open_fallbacks > decodeBefore.open_fallbacks) {
    failures.push("a song fell back to software at its open: the round may prove nothing");
  }
  for (const [when, max] of [["before", maxBefore], ["after", maxAfter]] as const) {
    if (max.state !== "running") {
      failures.push(`SP-program-MAX is ${max.state} ${when} the pause, not running`);
    }
  }
  const watched = maxAfter.submitted - maxBefore.submitted;
  if (watched < MIN_WATCHED) {
    failures.push(`only ${watched} MAX boundaries after the pause (at least ${MIN_WATCHED})`);
  }
  const stalls = newLateEvents(maxBefore.late_events, maxAfter.late_events).filter(
    (e) => e.late_us >= STALL_US,
  );
  if (stalls.length > 0) {
    const steps = stalls.map((e) => `${e.kind} ${(e.late_us / 1000).toFixed(1)} ms`).join(", ");
    failures.push(`the GPU stood still after the 4K song's end: ${steps}`);
  }
  return failures;
}

/** The round's song and the playlist it is played on. */
export interface Pick {
  playlist: ModePlaylist;
  video: VideoRow;
}

/** Whether the gate may play on `p`: an active YouTube playlist off program
 *  that does not play. A looping one is left alone (its remembered song would
 *  become the gate's), and so is a set list (its position would move). */
export function mayPlayOn(p: ModePlaylist, onAir: number[], decoding: Set<number>): boolean {
  return (
    p.is_active &&
    p.kind === "youtube" &&
    p.playback_mode !== "loop" &&
    !onAir.includes(p.id) &&
    !decoding.has(p.id)
  );
}

/** Whether `v` is a cached song with a 3840×2160 picture. */
export function isUhdSong(v: VideoRow): boolean {
  return (
    v.normalized &&
    v.video_width === SONG_WIDTH &&
    v.video_height === SONG_HEIGHT &&
    (v.duration_ms ?? MIN_SONG_MS) >= MIN_SONG_MS
  );
}

/** The first 4K song of `candidates` (each playlist with its videos), or
 *  why there is none. */
export function pickUhdSong(
  candidates: Array<{ playlist: ModePlaylist; videos: VideoRow[] }>,
): Pick | string {
  for (const { playlist, videos } of candidates) {
    const video = videos.find(isUhdSong);
    if (video) return { playlist, video };
  }
  const looked = candidates
    .map((c) => `${c.playlist.name} (${c.videos.filter((v) => v.normalized).length} songs)`)
    .join(", ");
  return (
    `no cached ${SONG_WIDTH}x${SONG_HEIGHT} song on a playlist the gate may play on ` +
    `(active, off program, not playing, not looping): looked at ${looked || "none"}. ` +
    "The stall at a 4K song's end cannot be checked on this PC."
  );
}
