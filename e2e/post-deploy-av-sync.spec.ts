/**
 * Post-deploy A/V sync + audio-dropout gate (#147).
 *
 * The owner reported a MAJOR lipsync regression while every gate was green.
 * This gate measures the REAL output. It records NDI `SP-program`, the output
 * every NDI consumer takes, while an sp-* playlist is on program, then
 * compares the recording with the ORIGINAL cached sidecars
 * (`scripts/av_sync_check.py`: audio cross-correlation, video frame alignment,
 * sliding 10 ms dropout windows). It FAILS when |A/V| > 40 ms, when any
 * dropout exists, or when the measurement is not trustworthy (low
 * correlation, match or contrast). A "cannot measure" result is a failure,
 * never a skip.
 *
 * #415: the recorder is our own, `sp_program_recorder` (`crates/sp-recorder`,
 * built by CI's Build (Windows) job, `SP_PROGRAM_RECORDER`); no OBS takes
 * part. It places sound and picture by SongPlayer's own NDI stamps alone, so
 * no receiver buffer can move one against the other, and it counts every
 * stamp that is missing, short, doubled, out of order or off the grid. One
 * that the output made fails the gate, as a dropout does. A recorder that cannot
 * connect, or gets no picture or no sound, is a failure that names it. It
 * connects to the address SongPlayer's own status lists, and it fails when
 * NDI appears on the Dante network (`av-sync-recorder.ts`).
 *
 * Takes: a take is repeated (up to MAX_TAKES in total, and only while the
 * time budget allows a full take) in these cases only:
 * - the song changed during it;
 * - it was unmeasurable because of the PICTURE alone (a still or overlaid
 *   video). The playlist is skipped to the next song first; the skip moves
 *   the playlist position and is not undone;
 * - every stamp fault in it has a cause outside the output: the recorder lost
 *   those frames itself, or the fleet's clock stepped (`takeVerdict`). The
 *   song stays.
 * The last take must pass whatever the cause was. A take that FAILS is never repeated, and neither is an unmeasurable AUDIO
 * side or any other stamp fault. Dropouts are reported as a FAIL even when the
 * picture is unmeasurable.
 *
 * Program discipline (CLAUDE.md): the program goes to a baseline scene whose
 * playlist has flat audio (sp-slow preferred, never sp-warmup/sp-fast/sp-90s),
 * through SongPlayer's own API (`POST /api/v1/program/cut`, `program-cut.ts`).
 * The scene that was on is captured first and restored after. The SONG mixer
 * faders are set to unity for the measurement and restored after.
 *
 * Processes: the recorder and the analysis open no console window, run at
 * BELOW_NORMAL priority, and always end: the recorder ends itself after
 * RECORDER_MAX_S, both are killed at their own timeout and in afterAll.
 *
 * Evidence: a take is recorded into the Playwright output dir. One that did
 * NOT pass stays there with its report and analysis (`av-sync-evidence.ts`),
 * and the CI upload step keeps that dir when the job fails; any other is
 * deleted.
 *
 * afterAll is the safety net for a test body that timed out. It kills a
 * running child, restores the faders, then the program scene. Every step is
 * attempted even if an earlier one fails.
 *
 * Box paths (override via env): `SP_AVSYNC_PYTHON` = the gate's OWN venv with
 * pinned numpy (#221: created by the CI post-deploy step; never the lyrics
 * venv, whose packages SongPlayer may reinstall at startup), `SP_FFMPEG` = the
 * app's bundled ffmpeg. There is no ffprobe on the box, and the script does
 * not need one.
 */

import {
  test,
  expect,
  request as apiRequest,
  type APIRequestContext,
} from "@playwright/test";
import { spawn, spawnSync, type ChildProcess } from "child_process";
import * as fs from "fs";
import * as os from "os";
import * as path from "path";
import { ProgramDriver } from "./program-cut";
import { PlaylistAudio, pickFlatAudioScene, playlistAudioIsFlat } from "./obs-baseline-scene";
import { Evidence } from "./av-sync-evidence";
import {
  classifyRecorderRun,
  recorderArgs,
  recorderTarget,
  takeVerdict,
  type ProgramView,
} from "./av-sync-recorder";
import {
  classifyAvSyncRun,
  isPlayingWithFrames,
  keepsEvidence,
  nowPlayingVideoId,
  programCarriesBaseline,
  resolveSidecars,
  type AvSyncRun,
  type HealthRow,
  type MixNowPlaying,
} from "./av-sync-gate";

const SONGPLAYER_URL = process.env.SONGPLAYER_URL || "http://localhost:8920";
const RECORDER =
  process.env.SP_PROGRAM_RECORDER ||
  path.resolve(__dirname, "..", "sp-recorder", "sp_program_recorder.exe");
const PYTHON =
  process.env.SP_AVSYNC_PYTHON ||
  "C:\\ProgramData\\SongPlayer\\e2e\\avsync_venv\\Scripts\\python.exe";
const FFMPEG = process.env.SP_FFMPEG || "C:\\ProgramData\\SongPlayer\\cache\\tools\\ffmpeg.exe";
const SCRIPT = path.resolve(__dirname, "..", "scripts", "av_sync_check.py");

const MAX_AV_MS = 40;
const RECORD_S = 20;
// The recorder's own bound: 15 s for the first picture and sound, the take,
// 6 s for its end, and the file.
const RECORDER_MAX_S = 50;
const RECORDER_TIMEOUT_MS = (RECORDER_MAX_S + 5) * 1000;
const ANALYSIS_TIMEOUT_MS = 60_000; // ~5-10 s on the box
const MAX_TAKES = 3;
const TEST_TIMEOUT_MS = 300_000;
// The worst case of one take: skip 15 + play 30 + the recorder + the
// analysis + deleting the file 5.
const WORST_TAKE_MS = 15_000 + 30_000 + RECORDER_TIMEOUT_MS + ANALYSIS_TIMEOUT_MS + 5_000;
// A retake starts only while a full worst-case take still fits, with 10 s
// for the calls not counted above.
const RETAKE_BEFORE_MS = TEST_TIMEOUT_MS - WORST_TAKE_MS - 10_000;

const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));

async function getJson<T>(request: APIRequestContext, url: string): Promise<T> {
  const resp = await request.get(url);
  expect(resp.status(), `GET ${url}`).toBe(200);
  return (await resp.json()) as T;
}

async function pollUntil<T>(
  what: string,
  timeoutMs: number,
  read: () => Promise<T>,
  ok: (v: T) => boolean,
): Promise<T> {
  const deadline = Date.now() + timeoutMs;
  let last = await read();
  while (!ok(last)) {
    if (Date.now() >= deadline) {
      throw new Error(`${what} not reached within ${timeoutMs} ms; last=${JSON.stringify(last)}`);
    }
    await sleep(500);
    last = await read();
  }
  return last;
}

/** Kill a child AND its children (python -> ffmpeg). */
function killTree(child: ChildProcess): void {
  if (child.exitCode !== null || child.pid === undefined) return;
  if (process.platform === "win32") {
    spawnSync("taskkill", ["/PID", String(child.pid), "/T", "/F"], { windowsHide: true });
  } else {
    child.kill("SIGKILL");
  }
}

interface Finished {
  code: number | null;
  stdout: string;
  stderr: string;
}

test.describe("post-deploy A/V sync + dropout gate (#147)", () => {
  let scenes: ProgramDriver | null = null;
  let initialScene: string | null = null;
  // Cleanup state shared with afterAll. A timed-out test body never reaches
  // its own finally, so afterAll finishes whatever is still marked here.
  let liveChild: ChildProcess | null = null;
  let fadersToRestore: { vokaly: number; podklad: number } | null = null;
  // Set first thing in afterAll. Playwright does not cancel a timed-out body,
  // so the body checks this before starting a process or skipping a song.
  let tornDown = false;
  const assertNotTornDown = (what: string) => {
    if (tornDown) throw new Error(`A/V gate torn down (test timed out) — not starting ${what}`);
  };

  async function restoreFaders(request: APIRequestContext): Promise<void> {
    if (!fadersToRestore) return;
    const r = await request.patch("/api/v1/mix", { data: { kind: "song", ...fadersToRestore } });
    expect(r.status(), "restore the SONG faders").toBe(200);
    fadersToRestore = null;
  }

  /** Run one child to its end without blocking the event loop: no console
   *  window, BELOW_NORMAL (its own children inherit it), killed at `timeoutMs`. */
  function run(what: string, exe: string, args: string[], timeoutMs: number): Promise<Finished> {
    return new Promise((resolve, reject) => {
      assertNotTornDown(what);
      const child = spawn(exe, args, { windowsHide: true });
      liveChild = child;
      if (child.pid !== undefined) {
        try {
          os.setPriority(child.pid, os.constants.priority.PRIORITY_BELOW_NORMAL);
        } catch (e) {
          console.warn(`A/V gate: ${what} keeps its priority: ${e}`); // it has ended already
        }
      }
      let stdout = "";
      let stderr = "";
      child.stdout!.on("data", (d: Buffer) => (stdout += d.toString()));
      child.stderr!.on("data", (d: Buffer) => (stderr += d.toString()));
      const timer = setTimeout(() => {
        killTree(child);
        reject(new Error(`${what} did not finish within ${timeoutMs} ms\n${stderr}`));
      }, timeoutMs);
      child.on("error", (e: Error) => {
        clearTimeout(timer);
        liveChild = null;
        reject(e);
      });
      child.on("close", (code: number | null) => {
        clearTimeout(timer);
        liveChild = null;
        resolve({ code, stdout, stderr });
      });
    });
  }

  test.beforeAll(async () => {
    scenes = await ProgramDriver.connect(SONGPLAYER_URL);
    // `null` while nothing is on SP-program: then there is no scene to
    // restore (afterAll skips the restore).
    initialScene = await scenes.currentProgramScene().catch(() => null);
  });

  test.afterAll(async () => {
    tornDown = true;
    test.setTimeout(60_000);
    const driver = scenes;
    if (!driver) return;
    const errors: string[] = [];
    const step = async (what: string, fn: () => Promise<void>) => {
      try {
        await fn();
      } catch (e) {
        errors.push(`${what}: ${e}`);
      }
    };
    try {
      await step("kill a running child", async () => {
        if (liveChild) killTree(liveChild);
      });
      await step("restore the SONG faders", async () => {
        if (!fadersToRestore) return;
        const ctx = await apiRequest.newContext({ baseURL: SONGPLAYER_URL });
        try {
          await restoreFaders(ctx);
        } finally {
          await ctx.dispose();
        }
      });
      await step("restore the program scene", async () => {
        if (!initialScene) return;
        await driver.switchScene(initialScene);
        expect(
          await driver.currentProgramScene(),
          `the A/V gate must restore the program scene "${initialScene}"`,
        ).toBe(initialScene);
      });
    } finally {
      await driver.disconnect();
    }
    expect(errors, "A/V gate cleanup").toEqual([]);
  });

  test("SP-program is in lipsync with the original and has no audio dropouts", async ({
    request,
  }, testInfo) => {
    test.setTimeout(TEST_TIMEOUT_MS);
    const testStart = Date.now();
    expect(scenes, "SongPlayer's program driver must be ready").not.toBeNull();
    const driver = scenes!;
    for (const [label, p] of [
      ["the recorder (SP_PROGRAM_RECORDER)", RECORDER],
      ["analysis script", SCRIPT],
      ["python (SP_AVSYNC_PYTHON)", PYTHON],
      ["ffmpeg (SP_FFMPEG)", FFMPEG],
    ]) {
      expect(fs.existsSync(p), `${label} must exist at ${p}`).toBe(true);
    }

    // 1. Put the baseline sp-* output on program.
    const playlists = await getJson<Array<{ id: number; ndi_output_name: string }>>(
      request,
      "/api/v1/playlists",
    );
    const flatScenes: string[] = [];
    for (const playlist of playlists) {
      const audio = await getJson<PlaylistAudio>(request, `/api/v1/playlists/${playlist.id}/audio`);
      if (playlistAudioIsFlat(audio)) {
        flatScenes.push(playlist.ndi_output_name.toLowerCase());
      }
    }
    const baseline = pickFlatAudioScene(await driver.listScenes(), flatScenes);
    if (baseline === null) {
      throw new Error(`no sp-* scene has a playlist with flat audio (flat: ${flatScenes.join(", ")})`);
    }
    console.log(`A/V gate: baseline ${baseline}, flat scenes ${flatScenes.join(", ")}`);
    await driver.switchScene(baseline);
    // #221 L4b: the playback authority puts the baseline's playlist on air
    // a moment after the cut; wait until it alone is on air.
    const status = await pollUntil(
      `engine active_scene=${baseline} with its playlist alone on air`,
      10_000,
      () =>
        getJson<{ active_scene: string | null; active_playlist_ids: number[] }>(
          request,
          "/api/v1/status",
        ),
      (s) => s.active_scene === baseline && s.active_playlist_ids.length === 1,
    );
    // The take is compared with this playlist's song, so SP-program must
    // carry it, and the recorder needs its address (the server's own check
    // reads `starting` for up to 30 s after a restart).
    const baselinePid = status.active_playlist_ids[0];
    const program = await pollUntil(
      "SP-program listed on the network",
      40_000,
      () => getJson<ProgramView>(request, "/api/v1/program"),
      (p) => p.ndi?.discoverable?.state !== "starting",
    );
    expect(
      programCarriesBaseline(program.source, baselinePid),
      `SP-program must carry the baseline playlist ${baselinePid} (got source ${program.source})`,
    ).toBe(true);
    const target = recorderTarget(program);
    const active = status.active_playlist_ids;
    const first = await getJson<HealthRow[]>(request, "/api/v1/ndi/health");
    if (!active.some((id) => isPlayingWithFrames(first, id))) {
      // The scene switch normally starts playback; nudge once if it is paused.
      await request.post(`/api/v1/playback/${active[0]}/play`);
    }
    const waitPlaying = () =>
      pollUntil(
        `an on-program playlist of ${JSON.stringify(active)} Playing with frames_submitted_last_5s > 0`,
        30_000,
        () => getJson<HealthRow[]>(request, "/api/v1/ndi/health"),
        (h) => active.some((id) => isPlayingWithFrames(h, id)),
      );
    const health = await waitPlaying();
    const playlistId = active.find((id) => isPlayingWithFrames(health, id))!;
    const out = health.find((h) => h.playlist_id === playlistId)!;
    console.log(
      `A/V gate: scene=${baseline} playlist=${playlistId} pipeline=${out.ndi_name} ` +
        `recorded=${target.source} at ${target.url} frames_5s=${out.frames_submitted_last_5s}`,
    );

    const cacheDir = (await getJson<{ cache_dir: string }>(request, "/api/v1/settings"))
      .cache_dir;
    const currentVideo = async () =>
      nowPlayingVideoId(await getJson<MixNowPlaying>(request, "/api/v1/mix"), playlistId);

    // 2. Unity SONG faders for the measurement (restored in finally/afterAll).
    const mixBefore = await getJson<{ song?: { vokaly?: number; podklad?: number } }>(
      request,
      "/api/v1/mix",
    );
    const vokaly = mixBefore.song?.vokaly ?? 1.0;
    const podklad = mixBefore.song?.podklad ?? 1.0;
    if (vokaly !== 1.0 || podklad !== 1.0) {
      fadersToRestore = { vokaly, podklad };
      const r = await request.patch("/api/v1/mix", {
        data: { kind: "song", vokaly: 1.0, podklad: 1.0 },
      });
      expect(r.status(), "PATCH /api/v1/mix to unity").toBe(200);
    }

    try {
      let verdict: AvSyncRun | null = null;
      let lastTakeNote = "";
      for (let take = 1; take <= MAX_TAKES; take++) {
        // 3. Which video plays, and its ORIGINAL sidecars.
        const videoId = await currentVideo();
        expect(videoId, `/api/v1/mix now_playing must name playlist ${playlistId}'s video`).not.toBeNull();
        const videos = await getJson<Array<{ id: number; youtube_id: string; title: string }>>(
          request,
          `/api/v1/playlists/${playlistId}/videos`,
        );
        const video = videos.find((v) => v.id === videoId);
        expect(video, `video ${videoId} must be listed in playlist ${playlistId}`).toBeTruthy();
        const pair = resolveSidecars(fs.readdirSync(cacheDir), video!.youtube_id);

        // `undefined` until the take has a verdict; an error on the way keeps
        // its files.
        let taken: AvSyncRun | null | undefined;
        let stampsClean = false;
        const evidence = new Evidence(path.join(testInfo.outputDir, "av-sync-evidence"), take);
        try {
          // 4. Record SP-program.
          const recording = evidence.file(".mkv");
          const recorded = await run(
            "the recorder",
            RECORDER,
            recorderArgs(target, recording, RECORD_S, RECORDER_MAX_S),
            RECORDER_TIMEOUT_MS,
          );
          const after = await currentVideo();
          evidence.text(".recorder.json", recorded.stdout);
          console.log(
            `A/V gate take ${take}: video ${videoId} "${video!.title}" (${video!.youtube_id})\n` +
              `${recorded.stdout.trim()}\n${recorded.stderr.trim()}`,
          );
          const stamps = classifyRecorderRun(recorded.code, recorded.stdout);
          if (stamps.status === "failed") throw new Error(`A/V gate: ${stamps.detail}`);

          stampsClean = stamps.status === "clean";

          // 5. Analyse against the originals. Every number goes to the CI log.
          let analysis: AvSyncRun | null = null;
          if (after === videoId) {
            const proc = await run(
              "the analysis",
              PYTHON,
              [
                SCRIPT,
                "--recording", recording,
                "--orig-audio", path.join(cacheDir, pair.audio),
                "--orig-video", path.join(cacheDir, pair.video),
                "--max-av-ms", String(MAX_AV_MS),
                "--ffmpeg", FFMPEG,
              ], // prettier-ignore
              ANALYSIS_TIMEOUT_MS,
            );
            evidence.text(".av_sync.json", proc.stdout);
            evidence.text(".av_sync.stderr.txt", proc.stderr);
            console.log(proc.stdout);
            console.log(proc.stderr.trim().split(/\r?\n/).slice(-15).join("\n"));
            analysis = classifyAvSyncRun(proc.code, proc.stdout);
          }
          taken = takeVerdict(stamps, analysis);
          lastTakeNote =
            taken === null
              ? `take ${take} was discarded: the song changed (${videoId} -> ${after}) during it`
              : `take ${take}: ${taken.detail}`;
          console.log(`A/V gate ${lastTakeNote}`);
        } finally {
          if (keepsEvidence(taken)) {
            console.log(`A/V gate: take ${take} is kept as CI evidence`);
          } else {
            expect(evidence.discard(), "the A/V gate must delete its recording").toEqual([]);
          }
        }
        verdict = taken;

        const retake = verdict === null || verdict.retakeable;
        if (!retake || take === MAX_TAKES) break;
        if (Date.now() - testStart > RETAKE_BEFORE_MS) {
          console.log(`A/V gate: no time budget left for another take after take ${take}`);
          break;
        }
        if (verdict !== null && stampsClean) {
          // The picture was unmeasurable but the audio matched: try another song.
          assertNotTornDown("a song skip");
          const skip = await request.post(`/api/v1/playback/${playlistId}/skip`);
          expect(skip.ok(), `POST /skip for playlist ${playlistId}`).toBe(true);
          await pollUntil(
            `playlist ${playlistId} to move off video ${videoId}`,
            15_000,
            currentVideo,
            (v) => v !== null && v !== videoId,
          );
          await waitPlaying();
        }
      }

      expect(verdict, `no take produced a measurement — ${lastTakeNote}`).not.toBeNull();
      expect(verdict!.status, `av_sync_check: ${verdict!.detail}`).toBe("pass");
    } finally {
      await restoreFaders(request);
    }
  });
});
