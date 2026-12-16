import { test, expect } from "@playwright/test";
import { airplayFailures, airplaySummary, type AirplayFigures } from "./airplay-gate";

// #364: the AirPlay gate's verdict (pure), and the mock's share.airplay
// shape that the gate reads on the box.

const on: AirplayFigures = {
  enabled: true,
  state: "running",
  reason: null,
  name: "Sála",
  pin: "0719",
  pid: 4242,
  starts: 1,
  exits: 0,
};

test("an off receiver passes and is only logged", () => {
  const off = { ...on, enabled: false, state: "off", pid: null };
  expect(airplayFailures(off, null)).toEqual([]);
  expect(airplaySummary(off)).toBe("[#364 airplay] off");
});

test("a running receiver whose pid listens on TCP 7000 passes", () => {
  expect(airplayFailures(on, [4, 4242])).toEqual([]);
  expect(airplaySummary(on)).toBe('[#364 airplay] running name="Sála" pid=4242 starts=1 exits=0');
});

test("switched on but not running, or not listening, fails with why", () => {
  const waiting = { ...on, state: "waiting", pid: null, reason: "UxPlay exited: code 1" };
  expect(airplayFailures(waiting, [])).toEqual([
    "AirPlay is switched on but UxPlay does not run: state waiting (UxPlay exited: code 1)",
  ]);
  expect(airplayFailures(on, [])).toEqual(["UxPlay (pid 4242) does not listen on TCP 7000 (nobody listens)"]);
  expect(airplayFailures(on, [77])).toEqual(["UxPlay (pid 4242) does not listen on TCP 7000 (listening: 77)"]);
  expect(airplayFailures(on, null)).toEqual(["the listeners on TCP 7000 could not be read"]);
  expect(airplayFailures(undefined, null)).toEqual(["GET /api/v1/program has no share.airplay (a server before #364)"]);
});

test("the mock serves share.airplay in the server's shape", async ({ request }) => {
  await request.post("/__mock/settings-reset");
  try {
    const off = (await (await request.get("/api/v1/program")).json()).share.airplay;
    expect(airplayFailures(off, null)).toEqual([]);
    await request.patch("/api/v1/settings", { data: { airplay_enabled: "true" } });
    const a = (await (await request.get("/api/v1/program")).json()).share.airplay;
    expect([a.enabled, a.state, a.name, a.pin, a.pid]).toEqual([true, "running", "SongPlayer", "4826", 4242]);
    expect(airplayFailures(a, [4242])).toEqual([]);
  } finally {
    await request.post("/__mock/settings-reset");
  }
});
