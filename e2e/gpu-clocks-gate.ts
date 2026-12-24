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
  /** `off` | `idle` | `held` | `held_partly` | `throttled` | `moved` |
   *  `refused` | `no_nvidia`. */
  state: string;
  graphics_mhz: number | null;
  memory_mhz: number | null;
  /** The clocks the card last said it runs at (read every 10 s). */
  running_graphics_mhz?: number | null;
  running_memory_mhz?: number | null;
  since_ms: number | null;
  error: string | null;
}

/** The fields of `GET /api/v1/status` `video_decode` the gate reads. */
export interface VideoDecode {
  hw_decode: boolean;
  hw_requested: number;
  open_fallbacks: number;
  mid_stream_fallbacks: number;
  mf_software: number;
  /** #279: `gpu` = the pictures stay on the card. */
  video_decode?: string;
  gpu_resident_opens?: number;
  gpu_resident_blocked?: string | null;
  vram_refusals?: number;
}

/** The counters that rise when a song ended up decoded in software: its
 *  end is no end of a hardware decode, so the round proves nothing. */
export const FALLBACKS: Array<[keyof VideoDecode, string]> = [
  ["open_fallbacks", "fell back to software at its open"],
  ["mid_stream_fallbacks", "fell back to software while it played"],
  ["mf_software", "was decoded in software by Media Foundation"],
];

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

/** A stall in this many rounds is still only logged: one round can meet a
 *  hiccup of its own; the defect stalled every round (16 of 16). */
export const MAX_STALLED_ROUNDS = 1;

/** Why the clocks are not held; empty when they are. */
export function heldFailures(clocks: GpuClocks | undefined): string[] {
  if (!clocks) return ["GET /api/v1/status has no gpu_clocks block"];
  if (!clocks.enabled) {
    return [
      'gpu_clocks_hold is not "true" on this PC: the clocks are not held and the wall ' +
        "stops at every 4K song's end",
    ];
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
  /** When the pause was sent (this PC's clock, ms). */
  pausedAtMs: number;
}

/** #279: what kept the round's pictures from staying on the card, while the
 *  setting says they shall. */
export function residentFailures(before: VideoDecode, playing: VideoDecode): string[] {
  if (playing.video_decode !== "gpu") return [];
  if (playing.gpu_resident_blocked) {
    return [`video_decode = gpu does not take effect: ${playing.gpu_resident_blocked}`];
  }
  if ((playing.vram_refusals ?? 0) > (before.vram_refusals ?? 0)) {
    return ["the card had no memory for the song (vram_refusals rose)"];
  }
  if ((playing.gpu_resident_opens ?? 0) > (before.gpu_resident_opens ?? 0)) return [];
  return ["video_decode = gpu, but the song's pictures did not stay on the card"];
}

/** Why a round is no round (it proves nothing); empty when the clocks were
 *  held, a 4K song ended on the GPU path and MAX ran. The stalls are
 *  `roundStalls`'s. */
export function roundFailures(round: Round): string[] {
  const failures = heldFailures(round.clocks);
  const { decodeBefore, decodePlaying, maxBefore, maxAfter } = round;
  if (!decodePlaying.hw_decode) {
    failures.push("video_hw_decode is off: no 4K hardware decode ended, nothing is proven");
  }
  if (decodePlaying.hw_requested <= decodeBefore.hw_requested) {
    failures.push("no song was opened on the GPU path: no 4K decode ended, nothing is proven");
  }
  for (const [counter, what] of FALLBACKS) {
    if (decodePlaying[counter] > decodeBefore[counter]) {
      failures.push(`the song ${what}: the round proves nothing (${counter} rose)`);
    }
  }
  failures.push(...residentFailures(decodeBefore, decodePlaying));
  for (const [when, max] of [["before", maxBefore], ["after", maxAfter]] as const) {
    if (max.state !== "running") {
      failures.push(`SP-program-MAX is ${max.state} ${when} the pause, not running`);
    }
  }
  const watched = maxAfter.submitted - maxBefore.submitted;
  if (watched < MIN_WATCHED) {
    failures.push(`only ${watched} MAX boundaries after the pause (at least ${MIN_WATCHED})`);
  }
  return failures;
}

/** The MAX steps at least `STALL_US` late after the round's pause. */
export function roundStalls(round: Round): LateEvent[] {
  const late = newLateEvents(round.maxBefore.late_events, round.maxAfter.late_events);
  return late.filter((e) => e.late_us >= STALL_US);
}

/** One stalled round as the log and the failure say it: each step, how
 *  late, and when (the boundary's stamp, and its time after the pause). */
export function describeStall(n: number, round: Round, stalls: LateEvent[]): string {
  const steps = stalls.map((e) => {
    const after = ((e.utc_ms - round.pausedAtMs) / 1000).toFixed(1);
    const at = new Date(e.utc_ms).toISOString();
    return `${e.kind} ${(e.late_us / 1000).toFixed(1)} ms late at ${at} (+${after} s after the pause)`;
  });
  return `round ${n}: the GPU stood still after the 4K song's end: ${steps.join(", ")}`;
}

/** The gate over its rounds: every round must be one, and a stall in more
 *  than `MAX_STALLED_ROUNDS` of them fails it; a single one is a note for
 *  the log. */
export function gateVerdict(rounds: Round[]): { failures: string[]; notes: string[] } {
  const failures: string[] = [];
  const stalled: string[] = [];
  rounds.forEach((round, i) => {
    failures.push(...roundFailures(round).map((f) => `round ${i + 1}: ${f}`));
    const stalls = roundStalls(round);
    if (stalls.length > 0) stalled.push(describeStall(i + 1, round, stalls));
  });
  if (stalled.length > MAX_STALLED_ROUNDS) {
    return { failures: [...failures, ...stalled], notes: [] };
  }
  return { failures, notes: stalled };
}

/** Whether the cleanup pauses the gate's playlist: unless a read says it is
 *  on air (an operator took it); a read that failed (`null`) pauses. */
export function shouldPause(onAir: number[] | null, playlistId: number): boolean {
  return onAir === null || !onAir.includes(playlistId);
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

/** A 4K song of `candidates` (each playlist with its videos), picked at
 *  random (`random()` in [0, 1)) so the gate does not wear one file, or why
 *  there is none. */
export function pickUhdSong(
  candidates: Array<{ playlist: ModePlaylist; videos: VideoRow[] }>,
  random: () => number = Math.random,
): Pick | string {
  const all = candidates.flatMap(({ playlist, videos }) =>
    videos.filter(isUhdSong).map((video) => ({ playlist, video })),
  );
  if (all.length > 0) {
    return all[Math.min(all.length - 1, Math.floor(random() * all.length))];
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
