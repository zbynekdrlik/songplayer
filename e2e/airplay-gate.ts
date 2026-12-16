// #364: the AirPlay receiver's post-deploy verdict, pure (unit-tested in
// airplay-gate.spec.ts against the mock's shape).
//
// The receiver is off on every node by default: an off receiver passes and
// is only logged. Switched on, it must run (UxPlay started by SongPlayer,
// `state` running with a pid) and that pid must listen on UxPlay's fixed
// AirPlay port (TCP 7000, `-p`), or no phone can cast.

export type AirplayFigures = {
  enabled: boolean;
  state: string;
  reason?: string | null;
  name: string;
  pin?: string | null;
  pid?: number | null;
  starts: number;
  exits: number;
};

/** UxPlay's legacy AirPlay port (`-p`: TCP 7000 / 7001 / 7100). */
export const AIRPLAY_TCP_PORT = 7000;

/** The line the gate logs. */
export function airplaySummary(a: AirplayFigures | null | undefined): string {
  if (!a) return "[#364 airplay] no share.airplay on GET /api/v1/program";
  if (!a.enabled) return "[#364 airplay] off";
  return (
    `[#364 airplay] ${a.state} name="${a.name}" pid=${a.pid ?? "-"} ` +
    `starts=${a.starts} exits=${a.exits}` +
    (a.reason ? ` reason=${a.reason}` : "")
  );
}

/**
 * Why the gate fails (empty = passes). `listeners` = the pids listening on
 * TCP {@link AIRPLAY_TCP_PORT} (null = not read: only an enabled receiver
 * needs them).
 */
export function airplayFailures(a: AirplayFigures | null | undefined, listeners: number[] | null): string[] {
  if (!a) return ["GET /api/v1/program has no share.airplay (a server before #364)"];
  if (!a.enabled) return [];
  const out: string[] = [];
  if (a.state !== "running" || a.pid == null) {
    out.push(`AirPlay is switched on but UxPlay does not run: state ${a.state}${a.reason ? ` (${a.reason})` : ""}`);
    return out;
  }
  if (listeners === null) {
    out.push(`the listeners on TCP ${AIRPLAY_TCP_PORT} could not be read`);
  } else if (!listeners.includes(a.pid)) {
    out.push(
      `UxPlay (pid ${a.pid}) does not listen on TCP ${AIRPLAY_TCP_PORT}` +
        (listeners.length ? ` (listening: ${listeners.join(", ")})` : " (nobody listens)"),
    );
  }
  return out;
}
