/**
 * Unit tests for the A/V gate's evidence files (#147), on a temp dir. Runs in
 * the ubuntu mock suite (playwright.config.ts). No browser, no box.
 */

import { test, expect } from "@playwright/test";
import * as fs from "fs";
import * as os from "os";
import * as path from "path";
import { Evidence } from "./av-sync-evidence";

function tmpDir(): string {
  return fs.mkdtempSync(path.join(os.tmpdir(), "av-evidence-"));
}

test.describe("A/V gate evidence files (#147)", () => {
  test("a take's files lie side by side, and only its own are discarded", () => {
    const dir = path.join(tmpDir(), "av-sync-evidence");
    const [first, second] = [new Evidence(dir, 1), new Evidence(dir, 12)];
    expect(first.file(".mkv")).toBe(path.join(dir, "take1.mkv"));
    fs.writeFileSync(first.file(".mkv"), "a");
    first.text(".av_sync.json", '{"status":"pass"}');
    fs.writeFileSync(second.file(".mkv"), "b");
    expect(fs.readdirSync(dir).sort()).toEqual(["take1.av_sync.json", "take1.mkv", "take12.mkv"]);
    expect(first.discard()).toEqual([]);
    expect(fs.readdirSync(dir)).toEqual(["take12.mkv"]);
  });

  test("discarding a take that wrote nothing is fine", () => {
    expect(new Evidence(path.join(tmpDir(), "none"), 1).discard()).toEqual([]);
  });

  test("text never throws: a FILE where the dir should be is only logged", () => {
    const blocker = path.join(tmpDir(), "not-a-dir");
    fs.writeFileSync(blocker, "x");
    expect(() => new Evidence(blocker, 1).text(".json", "{}")).not.toThrow();
  });
});
