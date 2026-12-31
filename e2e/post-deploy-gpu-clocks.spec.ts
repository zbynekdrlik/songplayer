/**
 * #317 post-deploy gate (SNV): the end of a 4K song stops nothing on the GPU.
 *
 * Without the fix the NVIDIA driver set the GPU's clocks anew 2.2–3.0 s
 * after the end of every 3840×2160 hardware decode (a pause, a change of
 * song, a cut away), and Arena, `SP-program-MAX` and the wall stood still for
 * 40–190 ms (16 of 16, measured on this PC). SongPlayer now holds the clocks
 * while it plays video (`status.gpu_clocks`).
 *
 * Three rounds, all OFF program (nothing is heard or seen, the program is
 * never cut): a cached 3840×2160 song, picked at random, plays ~9 s on a
 * playlist that is off program and does not play, then is paused, and for
 * 5 s MAX's late steps are read (`max.late_events`). A step 20 ms late in
 * two of the three rounds fails the gate; a single one is logged with its
 * time. Where the setting `gpu_clocks_hold` is on, the clocks must read `held`
 * while it plays; where it is off the stalls alone are judged (#448), and a
 * song that fell back to software makes its round fail. A PC with no such
 * song fails by name, never skips. The decisions are `gpu-clocks-gate.ts`'s,
 * unit-tested in the mock suite.
 *
 * The 9 s and the 5 s are the measurement, not waits for something: the
 * decode must be the driver's steady load before it ends, and the stall
 * comes 2–3 s after the end.
 *
 * Left as found: the playlist is paused again (it did not play: paused
 * whatever happened, unless a read says an operator put it on air), no program
 * source, mode or setting is touched. Its current song is the gate's until
 * its next play (as every spec that plays one leaves it), which is why a
 * looping playlist, whose song that would change, is never used.
 */

import { test, expect, APIRequestContext } from "@playwright/test";
import { healthRow, healthRows } from "./box-api";
import {
  GpuClocks,
  MaxRead,
  ModePlaylist,
  Pick,
  VideoDecode,
  VideoRow,
  Round,
  gateVerdict,
  heldFailures,
  mayPlayOn,
  newLateEvents,
  pickUhdSong,
  shouldPause,
} from "./gpu-clocks-gate";

const ROUNDS = 3;
/** How long the song plays before its pause. */
const PLAY_MS = 9_000;
/** How long MAX is watched after the pause (the stall came after 2.2–3.0 s). */
const WATCH_MS = 5_000;

interface StatusRead {
  gpu_clocks?: GpuClocks;
  video_decode: VideoDecode;
  active_playlist_ids: number[];
}

async function read<T>(request: APIRequestContext, path: string): Promise<T> {
  const resp = await request.get(path, { timeout: 10_000 });
  expect(resp.status(), `GET ${path}`).toBe(200);
  return (await resp.json()) as T;
}

const status = (request: APIRequestContext) => read<StatusRead>(request, "/api/v1/status");

async function max(request: APIRequestContext): Promise<MaxRead> {
  return (await read<{ max: MaxRead }>(request, "/api/v1/program")).max;
}

/** The gate's playlist must stay off program: an operator's cut to it ends
 *  the gate (its ▶ and ⏸ would reach the hall). */
async function expectOffProgram(request: APIRequestContext, pick: Pick): Promise<void> {
  const onAir = (await status(request)).active_playlist_ids;
  expect(
    onAir.includes(pick.playlist.id),
    `${pick.playlist.name} went on program during the gate: it is left alone`,
  ).toBe(false);
}

async function chooseSong(request: APIRequestContext): Promise<Pick> {
  const onAir = (await status(request)).active_playlist_ids;
  const decoding = new Set(
    (await healthRows(request)).filter((r) => r.transport === "Playing").map((r) => r.playlist_id),
  );
  const playlists = await read<ModePlaylist[]>(request, "/api/v1/playlists");
  const candidates = [];
  for (const playlist of playlists.filter((p) => mayPlayOn(p, onAir, decoding))) {
    const videos = await read<VideoRow[]>(request, `/api/v1/playlists/${playlist.id}/videos`);
    candidates.push({ playlist, videos });
  }
  const pick = pickUhdSong(candidates);
  if (typeof pick === "string") throw new Error(pick);
  return pick;
}

test("the end of a 4K song stops nothing on the GPU (#317)", async ({ request }) => {
  test.setTimeout(240_000);
  const pick = await chooseSong(request);
  const { playlist, video } = pick;
  const name = `${video.song ?? video.title} (video ${video.id}) on ${playlist.name}`;
  console.log(`[#317] ${name}: ${video.video_width}x${video.video_height}`);

  const rounds: Round[] = [];
  let started = false;
  try {
    for (let round = 1; round <= ROUNDS; round++) {
      await expectOffProgram(request, pick);
      const decodeBefore = (await status(request)).video_decode;
      // Set before the ask: a Play that answered an error may still start.
      started = true;
      const play = await request.post(`/api/v1/playlists/${playlist.id}/play-video`, {
        data: { video_id: video.id },
      });
      expect(play.ok(), `play ${name}: ${play.status()} ${await play.text()}`).toBe(true);
      const playedFrom = Date.now();
      // The health row follows the pipeline within its 5 s heartbeat.
      await expect
        .poll(async () => (await healthRow(request, playlist.id))?.transport, {
          message: `${name} must decode`,
          timeout: 20_000,
        })
        .toBe("Playing");
      await expect
        .poll(async () => heldFailures((await status(request)).gpu_clocks), {
          message: "the GPU's clocks must be held while a song plays",
          timeout: 20_000,
        })
        .toEqual([]);
      const left = playedFrom + PLAY_MS - Date.now();
      if (left > 0) await new Promise((r) => setTimeout(r, left));

      const playing = await status(request);
      await expectOffProgram(request, pick);
      const maxBefore = await max(request);
      const pausedAtMs = Date.now();
      const paused = await request.post(`/api/v1/playback/${playlist.id}/pause`);
      expect(paused.ok(), `pause ${playlist.name}: ${paused.status()}`).toBe(true);
      await new Promise((r) => setTimeout(r, WATCH_MS));
      const maxAfter = await max(request);

      const late = newLateEvents(maxBefore.late_events, maxAfter.late_events);
      console.log(
        `[#317] round ${round}: clocks ${JSON.stringify(playing.gpu_clocks)}; ` +
          `decode ${JSON.stringify(playing.video_decode)}; ` +
          `${maxAfter.submitted - maxBefore.submitted} MAX boundaries after the pause, ` +
          `late ${JSON.stringify(late)}`,
      );
      rounds.push({
        decodeBefore,
        decodePlaying: playing.video_decode,
        clocks: playing.gpu_clocks,
        maxBefore,
        maxAfter,
        pausedAtMs,
      });
    }
  } finally {
    // Paused again, as it was found: unless a read says an operator took it
    // on air; a read that fails pauses it too.
    let onAir: number[] | null = null;
    try {
      onAir = (await status(request)).active_playlist_ids;
    } catch (e) {
      console.log(`[#317] cleanup: the program could not be read (${e}): pausing`);
    }
    if (started && shouldPause(onAir, playlist.id)) {
      await request
        .post(`/api/v1/playback/${playlist.id}/pause`)
        .catch((e) => console.log(`[#317] cleanup: the pause failed: ${e}`));
    }
  }
  const verdict = gateVerdict(rounds);
  for (const note of verdict.notes) console.log(`[#317] a single stall, logged: ${note}`);
  expect(verdict.failures, `${ROUNDS} ends of ${name}`).toEqual([]);
  await expect
    .poll(async () => (await healthRow(request, playlist.id))?.transport, {
      message: `${playlist.name} is paused again, as it was found`,
      timeout: 20_000,
    })
    .not.toBe("Playing");
});
