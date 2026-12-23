/**
 * #272: the wall gate's verdict on Arena's output, from wall-bridge's own
 * engine windows (`GET <wall-bridge>/api/windows?since_ms=…`, wall-bridge#36,
 * contract on songplayer#272 comment 7845405690).
 *
 * The A/B/A/B/A of 18.12.2026 showed SongPlayer's own SpoutGL reader of
 * Arena's output making it about 3× more uneven. So the gate no longer reads
 * Arena's sender: wall-bridge already counts, for every 10 s window, how many
 * refreshes each Arena picture stayed on the wall.
 *
 * Pure: the post-deploy spec reads the box and calls this.
 */

/** The slips Arena's own output may hold per 40 s take (the owner, #272,
 *  5.11.2026: Arena is closed software, #285). Set on 21 push runs of
 *  SongPlayer's own reader, which counted 2 to 19 with no trend; that reader
 *  itself made Arena about 3× more uneven, so the engine's count runs lower
 *  (A/B/A/B/A of 18.12.2026: 0.4–0.6 % of pictures without it). */
export const ARENA_MAX_SLIPS = 20;

/** One engine window as wall-bridge serves it (the fields the gate reads). */
export interface EngineWindow {
  start_ms: number;
  end_ms: number;
  /** Pictures shown at all in the window. */
  new: number;
  /** `runs[k]`: pictures held k + 1 refreshes. */
  runs: number[];
  /** Pictures Arena made that never reached the wall. */
  drops: number;
  /** Refreshes the display skipped (wall-bridge's own present stalls). */
  missed_vblanks: number;
}

/** Fewer whole windows than this in a take = no verdict. */
export const MIN_WINDOWS = 3;

/** How long a take of the engine's windows lasts (s): three windows and the
 *  rest of the one it began in, each a little over 10 s (10.002-10.024 s
 *  measured), so 40 s could hold only two whole ones. */
export const ENGINE_TAKE_S = 40.5;

/** What a take's windows add up to. */
export interface TakeCounts {
  windows: number;
  pictures: number;
  /** Pictures held 1 or 3 refreshes (`runs[0]` + `runs[2]`). */
  uneven: number;
  /** Pictures held 4 or more refreshes. */
  stalls: number;
  drops: number;
  missed_vblanks: number;
}

/** The windows wholly inside `[from, to]`, summed. */
export function takeCounts(windows: EngineWindow[], from: number, to: number): TakeCounts {
  const inside = windows.filter((w) => w.start_ms >= from && w.end_ms <= to);
  const sum = (f: (w: EngineWindow) => number) => inside.reduce((n, w) => n + f(w), 0);
  return {
    windows: inside.length,
    pictures: sum((w) => w.new),
    uneven: sum((w) => (w.runs[0] ?? 0) + (w.runs[2] ?? 0)),
    stalls: sum((w) => w.runs.slice(3).reduce((n, r) => n + r, 0)),
    drops: sum((w) => w.drops),
    missed_vblanks: sum((w) => w.missed_vblanks),
  };
}

/** A slip is one picture a refresh short and its neighbour a refresh long:
 *  two uneven pictures, a lone one counted as one. */
export function slips(uneven: number): number {
  return Math.ceil(uneven / 2);
}

/** The gate's failures for Arena's output over one take. */
export function engineFailures(clip: string, counts: TakeCounts): string[] {
  const where = `${clip} (Arena's output, wall-bridge's engine):`;
  if (counts.windows < MIN_WINDOWS) {
    return [
      `${where} the measurement is INCOMPLETE: ${counts.windows} whole window(s) in the take, ${MIN_WINDOWS} needed`,
    ];
  }
  const out: string[] = [];
  const slipCount = slips(counts.uneven);
  if (slipCount > ARENA_MAX_SLIPS) {
    out.push(
      `${where} JUDDER: ${counts.uneven} of ${counts.pictures} pictures held 1 or 3 refreshes (${slipCount} slips, at most ${ARENA_MAX_SLIPS})`,
    );
  }
  if (counts.stalls > 0) {
    out.push(`${where} ${counts.stalls} picture(s) held 4 or more refreshes: a stall`);
  }
  if (counts.drops > 0) {
    out.push(`${where} ${counts.drops} picture(s) never reached the wall`);
  }
  if (counts.missed_vblanks > 0) {
    out.push(
      `${where} wall-bridge's present missed ${counts.missed_vblanks} refresh(es): the wall stalled (wall-bridge's engine)`,
    );
  }
  return out;
}

/** Whether the engine has published the window that holds `to`, so every
 *  window ending at or before it is in the answer (windows are consecutive). */
export function coversTake(windows: EngineWindow[], to: number): boolean {
  return windows.some((w) => w.end_ms >= to);
}

/** The engine windows from wall-bridge's answer, or why it is no answer. */
export function parseWindows(body: unknown): EngineWindow[] | string {
  const windows = (body as { windows?: unknown } | null)?.windows;
  if (!Array.isArray(windows)) {
    return "wall-bridge's answer has no `windows` list";
  }
  const ok = windows.every(
    (w) =>
      typeof w?.start_ms === "number" &&
      typeof w?.end_ms === "number" &&
      typeof w?.new === "number" &&
      Array.isArray(w?.runs) &&
      w.runs.every((r: unknown) => typeof r === "number") &&
      typeof w?.drops === "number" &&
      typeof w?.missed_vblanks === "number",
  );
  return ok ? (windows as EngineWindow[]) : "a wall-bridge window lacks a field the gate reads";
}
