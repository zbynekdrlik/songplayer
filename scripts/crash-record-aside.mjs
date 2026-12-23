// #414: run by a deploy while the app is stopped. A crash-restarts.json that
// the app and its keeper cannot read (crates/sp-keeper/src/record.rs) would
// fail the no-crash gate of every later deploy: it is renamed, and its new
// name printed for this deploy's gate. Prints nothing when all is well.
//
//   node crash-record-aside.mjs <the app's data folder>
import { readFileSync, renameSync } from "node:fs";
import { join } from "node:path";

const whole = (value) => Number.isInteger(value) && value >= 0;
const wholeOrNone = (value) => value === null || value === undefined || whole(value);

/** Whether the app can read `end` (sp-core `CrashEnd`). */
function isEnd(end) {
  return (
    [end?.at_ms, end?.ran_s, end?.streak].every(whole) &&
    [end.exit_code, end.restart_in_s].every(wholeOrNone)
  );
}

/** Why the record cannot be read; null when it can, or there is none. */
function fault(path) {
  try {
    const decoder = new TextDecoder("utf-8", { fatal: true, ignoreBOM: true });
    const ends = JSON.parse(decoder.decode(readFileSync(path)));
    return Array.isArray(ends) && ends.every(isEnd) ? null : "it is no list of crashes";
  } catch (e) {
    return e.code === "ENOENT" ? null : e.message;
  }
}

const folder = process.argv[2];
if (!folder) throw new Error("which data folder?");
const record = join(folder, "crash-restarts.json");
const why = fault(record);
if (why !== null) {
  const stamp = new Date().toISOString().replace(/[-:]|\.\d+/g, "");
  const name = `crash-restarts.unreadable-${stamp}.json`;
  renameSync(record, join(folder, name));
  console.error(`${record} cannot be read: ${why}`);
  console.log(name);
}
