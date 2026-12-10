/**
 * #360: the post-deploy gate's verdict on a screen share (`share` on
 * `GET /api/v1/program`): `start` read once the share played, `end` after
 * the gate's window. Pure, unit-tested in the mock suite
 * (`share-gate.spec.ts`); the box spec is `post-deploy-screen-share.spec.ts`.
 *
 * The share must still play with its sound (`connected`, `playing`,
 * `has_audio`), and over the window: no underrun (the owner: no pop, no
 * dropout), no break of the sound by the page, no skip, no overflow, no resync, no refused unit; the capture's
 * OWN sound the whole time (Chrome's fake one never goes quiet, so filled
 * silence is lost sound); and the pictures flowing — decoded and placed on
 * the input's boundaries at no less than `MIN_FPS` (the gate's fake capture is
 * set to 30 fps, a real share's rate; Chromium's default is 20). What a picture shows is not judged here: the decoder's exact
 * output is `sp-decoder/tests/h264_mft.rs`, on the Windows job.
 */

export interface ShareFigures {
  state: string;
  connected: boolean;
  has_audio: boolean;
  audio_rate: number;
  underruns: number;
  skips: number;
  sound_breaks: number;
  overflow_frames: number;
  sound_frames: number;
  filled_frames: number;
  resyncs: number;
  decode_errors: number;
  pictures: number;
  shown: number;
  boundaries: number;
  video_size: string | null;
}

/** Pictures a second the window must carry at least, of 30. */
export const MIN_FPS = 27;

/** The share of the window the received sound must cover at least (the two
 * reads of the status are requests of their own). */
export const MIN_SOUND = 0.98;

/** Every failure of the window, named (empty = pass). */
export function shareFailures(start: ShareFigures, end: ShareFigures, windowS: number): string[] {
  const out: string[] = [];
  if (!end.connected) out.push("the sharer is no longer connected");
  if (end.state !== "playing") out.push(`state ${end.state}, not playing`);
  if (!end.has_audio) out.push("the share carries no sound");
  type Count = Exclude<
    { [K in keyof ShareFigures]: ShareFigures[K] extends number ? K : never }[keyof ShareFigures],
    "audio_rate" | "boundaries"
  >;
  const delta = (k: Count) => end[k] - start[k];
  if (delta("underruns") !== 0) out.push(`${delta("underruns")} underruns (each an audible gap)`);
  if (delta("skips") !== 0) out.push(`${delta("skips")} skips of a backlog`);
  if (delta("sound_breaks") !== 0)
    out.push(`${delta("sound_breaks")} breaks of the sound by the page (its link too slow)`);
  if (delta("overflow_frames") !== 0)
    out.push(`${delta("overflow_frames")} frames dropped by a full buffer`);
  if (delta("filled_frames") !== 0)
    out.push(`${delta("filled_frames")} frames of filled silence inside a running sound`);
  const sound = Math.floor(end.audio_rate * windowS * MIN_SOUND);
  if (delta("sound_frames") < sound)
    out.push(`${delta("sound_frames")} frames of sound received, under ${sound}`);
  if (delta("resyncs") !== 0) out.push(`${delta("resyncs")} resyncs of the input's grid`);
  if (delta("decode_errors") !== 0) out.push(`${delta("decode_errors")} units the decoder refused`);
  const need = Math.floor(MIN_FPS * windowS);
  if (delta("pictures") < need) out.push(`${delta("pictures")} pictures decoded, under ${need}`);
  if (delta("shown") < need) out.push(`${delta("shown")} pictures shown, under ${need}`);
  if (end.video_size === null) out.push("no decoded picture size");
  return out;
}

/** The program source the gate's share must never reach. */
export const SHARE_SOURCE = -3;

/** Refuse to start while the program is on the share: a sharer who left
 * leaves it there, and the next one is on program at once. */
export function assertOffProgram(source: unknown): void {
  if (typeof source !== "number" || source === SHARE_SOURCE)
    throw new Error(`program source ${source}: the gate's share would play in the hall`);
}

/** Close the share on a failure: a close that fails too is logged, never
 * thrown, so the failure that caused it stays the reason. */
async function closeKeeping(close: () => Promise<unknown>): Promise<void> {
  try {
    await close();
  } catch (e) {
    console.log(`[share] closing the page failed too: ${e}`);
  }
}

/** A read of the source that takes longer is no answer. */
export const READ_MS = 1000;

/**
 * Run `measure` (it starts the gate's share, and ends it when all is well)
 * while the program's source is read every `periodMs`. `close` ends the share
 * whatever state it is in, and is called while the watch still stands:
 * - the moment the source is the share, or cannot be read within `readMs`;
 * - when `measure` fails.
 * The watch's reason is thrown first: its close fails the measurement too.
 * What this cannot prevent: someone cutting to the share is shown it for one
 * period, one read and the close.
 */
export async function offProgram<T>(
  source: () => Promise<unknown>,
  close: () => Promise<unknown>,
  measure: () => Promise<T>,
  periodMs = 100,
  readMs = READ_MS,
): Promise<T> {
  const check = async () => {
    let timer: ReturnType<typeof setTimeout> | undefined;
    const late = new Promise((_, bad) => {
      timer = setTimeout(() => bad(new Error(`the program's source was not read in ${readMs} ms`)), readMs);
    });
    try {
      // A read that loses to `late` and fails later is handled: the race
      // subscribed to it (pinned in share-gate.spec.ts).
      assertOffProgram(await Promise.race([source(), late]));
    } finally {
      clearTimeout(timer);
    }
  };
  await check();
  let over = false;
  const measured = (async () => {
    try {
      return await measure();
    } catch (e) {
      await closeKeeping(close);
      throw e;
    } finally {
      over = true;
    }
  })();
  const watched = (async () => {
    while (!over) {
      try {
        await check();
      } catch (e) {
        await closeKeeping(close);
        throw e;
      }
      await new Promise((go) => setTimeout(go, periodMs));
    }
  })();
  const [m, w] = await Promise.allSettled([measured, watched]);
  if (w.status === "rejected") throw w.reason;
  if (m.status === "rejected") throw m.reason;
  return m.value;
}

/** In the gate's page, before its own code: every sample the capture gives is
 * read as 0, so the share is silent even if it reached the program. The
 * chunks keep their number, length and stamps, which is all the gate judges. */
export function silenceCapture(): void {
  const proto = (globalThis as any).AudioData.prototype;
  const copyTo = proto.copyTo;
  proto.copyTo = function (out: ArrayBufferView, options: unknown) {
    copyTo.call(this, out, options);
    new Uint8Array(out.buffer, out.byteOffset, out.byteLength).fill(0);
  };
}
