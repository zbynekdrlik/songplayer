/**
 * Evidence of the post-deploy A/V gate (#147). Every take is recorded into
 * the Playwright output dir, `<outputDir>/av-sync-evidence/take<N>.mkv`, and
 * its report and analysis are written beside it. A take that passed, or that
 * was discarded because the song changed, is removed; any other stays, and
 * the CI step "Upload post-deploy Playwright report on failure" uploads it.
 * Playwright empties the output dir at the start of the next run.
 *
 * Unit-tested in the ubuntu mock suite (`av-sync-evidence.spec.ts`).
 */

import * as fs from "fs";
import * as path from "path";

export class Evidence {
  constructor(
    private readonly dir: string,
    private readonly take: number,
  ) {}

  /** Where this take's `name` goes; makes the dir. */
  file(name: string): string {
    fs.mkdirSync(this.dir, { recursive: true });
    return path.join(this.dir, `take${this.take}${name}`);
  }

  /** Write one text. A failure is logged, never thrown: it must not hide the
   *  take's own error. */
  text(name: string, text: string): void {
    try {
      fs.writeFileSync(this.file(name), text);
    } catch (e) {
      console.error(`A/V gate: could not write evidence ${name}: ${e}`);
    }
  }

  /** Remove everything of this take; the files still there. */
  discard(): string[] {
    const own = () =>
      fs.existsSync(this.dir)
        ? fs.readdirSync(this.dir).filter((f) => f.startsWith(`take${this.take}.`))
        : [];
    for (const f of own()) {
      // `rmSync` itself retries a file Windows still holds.
      fs.rmSync(path.join(this.dir, f), { force: true, maxRetries: 10, retryDelay: 500 });
    }
    return own();
  }
}
