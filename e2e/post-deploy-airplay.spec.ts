/**
 * Post-deploy gate: the AirPlay receiver (#364) on the deployed box.
 *
 * Off by default on every node: an off receiver passes, logged. Switched on
 * (`airplay_enabled`), SongPlayer must have started UxPlay (`share.airplay`
 * on `GET /api/v1/program`: `running` with a pid) and that process must
 * listen on UxPlay's AirPlay port, TCP 7000, read from Windows' own table
 * (`Get-NetTCPConnection`) on the box the runner is on. And a phone in the
 * hall must find it: its `_airplay._tcp` entry is asked for over multicast DNS
 * from the PC's LAN address, and names that address alone. It reads only; it
 * casts nothing and switches nothing (a phone's cast is checked by hand).
 */

import { test, expect } from "@playwright/test";
import { execFileSync } from "child_process";
import { advertFailures, askAirplay } from "./airplay-advert";
import { AIRPLAY_TCP_PORT, airplayFailures, airplaySummary, type AirplayFigures } from "./airplay-gate";

function listeners(): number[] | null {
  if (process.platform !== "win32") return null;
  try {
    const out = execFileSync(
      "powershell.exe",
      [
        "-NoProfile",
        "-Command",
        `Get-NetTCPConnection -State Listen -LocalPort ${AIRPLAY_TCP_PORT} -ErrorAction SilentlyContinue | ` +
          "ForEach-Object { $_.OwningProcess }",
      ],
      { encoding: "utf8", timeout: 20_000 },
    );
    return out
      .split(/\r?\n/)
      .map((l) => Number(l.trim()))
      .filter((n) => Number.isInteger(n) && n > 0);
  } catch {
    return null;
  }
}

test("AirPlay: off, or UxPlay runs and listens for phones", async ({ request }) => {
  test.setTimeout(150_000); // the 120 s settle below + its reads
  // The receiver's task reads the settings once a second and starts UxPlay
  // after the bundle is installed (a download at its first start): wait for
  // it to settle, bounded.
  const lan: string | null = (await (await request.get("/api/v1/status")).json()).lan_ip;
  let a: AirplayFigures | undefined;
  let failures: string[] = [];
  const deadline = Date.now() + 120_000;
  for (;;) {
    const body = await (await request.get("/api/v1/program")).json();
    a = body?.share?.airplay;
    failures = airplayFailures(a, a?.enabled && a.state === "running" ? listeners() : null);
    if (failures.length === 0 && a?.enabled) {
      failures = lan ? advertFailures(await askAirplay(lan), a.name, lan, AIRPLAY_TCP_PORT) : ["the PC has no LAN address"];
    }
    if (failures.length === 0 || Date.now() > deadline) break;
    await new Promise((r) => setTimeout(r, 3000));
  }
  console.log(airplaySummary(a));
  expect(failures).toEqual([]);
});
