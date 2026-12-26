import { test, expect } from "@playwright/test";
import { castArgs, castFailures, doorFailures, withoutAddress, type RtspFigures } from "./rtsp-gate";

// #364: the verdict on a test cast (pure), and the mock's share.rtsp shape.

const before: RtspFigures = {
  enabled: true,
  address: "rtsp://tv:0719@10.77.9.21:8554/tv",
  reason: null,
  units: 100,
  broken_units: 1,
  audio_packets: 200,
  bad_packets: 2,
  filled_frames: 3,
  stale_frames: 4,
  relays: 5,
  sound_moves: 6,
};
const whole = { ...before, units: 339, audio_packets: 600 };

test("a whole cast passes, whatever was counted before it", () => {
  expect(castFailures(before, whole)).toEqual([]);
});

test("a lost picture, lost sound and every other loss is named", () => {
  expect(castFailures(before, { ...whole, units: 338 })).toEqual(["238 pictures of 239"]);
  expect(castFailures(before, { ...whole, audio_packets: 599 })).toEqual(["399 sound packets of 400"]);
  const lossy = { ...whole, broken_units: 2, bad_packets: 4, filled_frames: 963, stale_frames: 5, relays: 6, sound_moves: 7 };
  expect(castFailures(before, lossy)).toEqual([
    "broken_units +1",
    "bad_packets +2",
    "filled_frames +960",
    "stale_frames +1",
    "relays +1",
    "sound_moves +1",
  ]);
});

test("switched on without an address fails with why, switched off passes", () => {
  expect(doorFailures(before)).toEqual([]);
  expect(doorFailures({ ...before, enabled: false, address: null })).toEqual([]);
  expect(doorFailures({ ...before, address: null, reason: "port 8554" })).toEqual([
    "Android phones are switched on but not let in: port 8554",
  ]);
  expect(doorFailures(undefined)).toEqual(["GET /api/v1/program has no share.rtsp (a server before #364)"]);
});

test("the stand-in casts over TCP to the address it is given", () => {
  const args = castArgs("rtsp://x/tv");
  expect(args.at(-1)).toBe("rtsp://x/tv");
  expect(args[args.indexOf("-rtsp_transport") + 1]).toBe("tcp");
});

test("the PIN never stands in what ffmpeg said", () => {
  const said = "Command failed: ffmpeg rtsp://tv:0719@h/tv\n[rtsp://tv:0719@h/tv @ 0x1] 401";
  expect(withoutAddress(said, "rtsp://tv:0719@h/tv")).toBe("Command failed: ffmpeg <address>\n[<address> @ 0x1] 401");
  expect(withoutAddress("rtsp://tv:0719@h:8554/tv?x", "rtsp://other")).toBe("<address>");
});

test("the mock serves share.rtsp in the server's shape", async ({ request }) => {
  await request.post("/__mock/settings-reset");
  try {
    await request.patch("/api/v1/settings", { data: { airplay_enabled: "true" } });
    const r = (await (await request.get("/api/v1/program")).json()).share.rtsp;
    expect(Object.keys(r).sort()).toEqual(
      [...Object.keys(before), "connections", "wrong_pins", "video_packets"].sort(),
    );
    expect(r.address).toBe("rtsp://tv:4826@10.77.9.21:8554/tv");
  } finally {
    await request.post("/__mock/settings-reset");
  }
});
