// #414: fails when the app ended unplanned since the deploy, or when nothing
// watches it. The keeper starts a crashed app again within seconds, so a
// post-deploy suite can pass over a build that crashes.
//
//   node no-crash.mjs <since, UTC ms>
//
// The last step of each box's E2E job, after a failed suite too. Node, not
// Python: both boxes have it for the suite.
import { pathToFileURL } from "node:url";

const URL_BASE = process.env.SONGPLAYER_URL ?? "http://localhost:8920";
const ANSWER_WITHIN_MS = Number(process.env.SP_ANSWER_WITHIN_MS ?? 60_000);

/** What is wrong with `answer` (`GET /api/v1/crash-restarts`), a line each. */
export function faults(answer, sinceMs) {
  const crashes = answer.ends
    .filter((end) => end.at_ms >= sinceMs)
    .map((end) => {
      const code = end.exit_code === null ? "unknown" : `0x${end.exit_code.toString(16)}`;
      return `the app crashed at ${new Date(end.at_ms).toISOString()} after ${end.ran_s} s (exit code ${code})`;
    });
  // An unread or unwritten record tells no crash: never a pass.
  if (answer.error !== null) crashes.push(`the record of crashes is not complete: ${answer.error}`);
  if (answer.kept !== true) crashes.push(`no keeper watches the app (kept: ${answer.kept})`);
  return crashes;
}

/** The answer; an app that is being started again gets a minute. */
async function read() {
  const until = Date.now() + ANSWER_WITHIN_MS;
  for (;;) {
    try {
      const signal = AbortSignal.timeout(5_000);
      const response = await fetch(`${URL_BASE}/api/v1/crash-restarts`, { signal });
      if (response.ok) return await response.json();
      throw new Error(`HTTP ${response.status}`);
    } catch (e) {
      if (Date.now() >= until) throw new Error(`the app does not answer: ${e.message}`);
      await new Promise((done) => setTimeout(done, 1_000));
    }
  }
}

async function main() {
  // An empty argument is 0 to Number(): never "since 1970" by mistake.
  const sinceMs = /^\d{13}$/.test(process.argv[2] ?? "") ? Number(process.argv[2]) : NaN;
  if (Number.isNaN(sinceMs)) throw new Error(`when was the deploy? got "${process.argv[2] ?? ""}"`);
  const found = faults(await read(), sinceMs);
  // The deploy moved it away (scripts/crash-record-aside.mjs): only this gate
  // can tell that crashes before it may be lost.
  const aside = process.env.CRASH_RECORD;
  if (aside) found.push(`the deploy could not read the record of crashes: ${aside}`);
  for (const fault of found) console.log(`::error::${fault}`);
  if (found.length > 0) process.exitCode = 1;
  else console.log(`no crash since ${new Date(sinceMs).toISOString()}, and a keeper watches the app`);
}

if (import.meta.url === pathToFileURL(process.argv[1]).href) {
  main().catch((e) => {
    console.log(`::error::${e.message}`);
    process.exitCode = 1;
  });
}
