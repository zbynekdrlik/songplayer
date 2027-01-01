/**
 * #410: the verdict of the post-deploy controller-socket gate
 * (`post-deploy-control-ws.spec.ts`). Pure: the spec reads the box and the
 * socket, this decides. The contract is `docs/control-api.md`, "The pushed
 * state": every frame is the WHOLE state, `{type, v, source,
 * sound_source, sound_held, fading, cut_refused, on_air}`, and nothing else (#410: a `previous` the doc
 * promised was null within ms of every cut on the box, so it left the
 * contract; a field the server does not keep must never come back unseen).
 */

/** One frame as the contract names it. */
export interface ControlFrame {
  type: "program";
  v: number;
  source: number | null;
  /** #450: the source of the sound, and whether it was chosen apart. */
  sound_source: number | null;
  sound_held: boolean;
  fading: boolean;
  cut_refused: { source: number; reason: string }[] | null;
  on_air: { playlist_id: number; video_id: number; title: string | null } | null;
}

/** A frame with the time it arrived (ms, the spec's clock). */
export interface Arrived {
  at_ms: number;
  text: string;
}

/** A cut reaches the client "at once" (the doc): the bus's own publication
 *  wakes the socket. 1 s is the gate's bound, far above the 100 ms tick. */
export const CUT_FRAME_BUDGET_MS = 1_000;

const isInt = (x: unknown): x is number => typeof x === "number" && Number.isInteger(x);
/** The contract's fields, every one of them in every frame. */
export const FIELDS = ["type", "v", "source", "sound_source", "sound_held", "fading", "cut_refused", "on_air"];
const intOrNull = (x: unknown) => x === null || isInt(x);

/** What is wrong with one frame's shape; empty when it is the contract's. */
export function shapeFailures(text: string): string[] {
  let f: unknown;
  try {
    f = JSON.parse(text);
  } catch {
    return [`not JSON: ${text.slice(0, 120)}`];
  }
  if (typeof f !== "object" || f === null || Array.isArray(f)) return ["not an object"];
  const o = f as Record<string, unknown>;
  const out: string[] = [];
  for (const k of Object.keys(o)) {
    if (!FIELDS.includes(k)) out.push(`a field the contract does not name: ${k}`);
  }
  if (o.type !== "program") out.push(`type ${JSON.stringify(o.type)}, not "program"`);
  if (o.v !== 1) out.push(`v ${JSON.stringify(o.v)}, not 1`);
  if (!intOrNull(o.source)) out.push(`source ${JSON.stringify(o.source)}`);
  if (!intOrNull(o.sound_source)) out.push(`sound_source ${JSON.stringify(o.sound_source)}`);
  if (typeof o.sound_held !== "boolean") out.push(`sound_held ${JSON.stringify(o.sound_held)}`);
  if (typeof o.fading !== "boolean") out.push(`fading ${JSON.stringify(o.fading)}`);
  const refused = o.cut_refused;
  if (
    refused !== null &&
    !(
      Array.isArray(refused) &&
      refused.every(
        (r) =>
          typeof r === "object" &&
          r !== null &&
          isInt((r as Record<string, unknown>).source) &&
          typeof (r as Record<string, unknown>).reason === "string",
      )
    )
  ) {
    out.push(`cut_refused ${JSON.stringify(refused)}`);
  }
  const air = o.on_air;
  if (air !== null) {
    const a = air as Record<string, unknown> | undefined;
    if (
      typeof a !== "object" ||
      a === null ||
      !isInt(a.playlist_id) ||
      !isInt(a.video_id) ||
      !(a.title === null || typeof a.title === "string")
    ) {
      out.push(`on_air ${JSON.stringify(air)}`);
    }
  }
  return out;
}

/**
 * The verdict of one cut seen through the socket: the first frame that
 * arrived after `sent_ms` naming `to` as the source.
 * Fails on a malformed frame anywhere in `frames`, on no such frame, or on
 * one later than `CUT_FRAME_BUDGET_MS` after the cut was sent.
 */
export function cutFailures(
  frames: Arrived[],
  cut: { from: number; to: number; sent_ms: number },
): string[] {
  const out: string[] = [];
  for (const fr of frames) {
    for (const why of shapeFailures(fr.text)) out.push(`a frame off the contract: ${why}`);
  }
  if (out.length > 0) return out;
  const seen = frames
    .filter((fr) => fr.at_ms >= cut.sent_ms)
    .map((fr) => ({ at_ms: fr.at_ms, f: JSON.parse(fr.text) as ControlFrame }))
    .find((x) => x.f.source === cut.to);
  if (!seen) {
    return [`no frame named source ${cut.to} after the cut ${cut.from} → ${cut.to}`];
  }
  const late = seen.at_ms - cut.sent_ms;
  if (late > CUT_FRAME_BUDGET_MS) {
    out.push(`the cut ${cut.from} → ${cut.to} reached the socket ${late} ms after it was sent (budget ${CUT_FRAME_BUDGET_MS} ms)`);
  }
  return out;
}
