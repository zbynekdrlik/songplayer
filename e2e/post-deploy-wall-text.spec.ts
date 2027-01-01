/**
 * Post-deploy gate (#451): the words on the wall, `GET /api/v1/wall/text/ws`
 * (`docs/control-api.md`), read by wall-bridge in the place of Arena. The
 * first frame comes at once and names exactly the contract's fields. It
 * changes nothing on the PC: what the words are is the server's own tests'.
 */

import { test, expect } from "@playwright/test";
import { WebSocket } from "ws";

test("who connects gets the words on the wall at once (#451)", async ({}, info) => {
  const base = String(info.project.use.baseURL ?? "http://localhost:8920");
  const ws = new WebSocket(`${base.replace(/^http/, "ws").replace(/\/$/, "")}/api/v1/wall/text/ws`);
  try {
    const frame = await new Promise<Record<string, unknown>>((resolve, reject) => {
      const timer = setTimeout(() => reject(new Error("no frame in 5 s")), 5_000);
      ws.once("message", (data) => {
        clearTimeout(timer);
        resolve(JSON.parse(data.toString()));
      });
      ws.once("error", (e) => {
        clearTimeout(timer);
        reject(e);
      });
    });
    expect(Object.keys(frame).sort()).toEqual(
      ["type", "v", "title", "line", "next_line", "line_sk", "next_line_sk"].sort(),
    );
    expect([frame.type, frame.v]).toEqual(["wall_text", 1]);
    expect(frame.title === null || typeof frame.title === "string").toBe(true);
    for (const k of ["line", "next_line", "line_sk", "next_line_sk"]) expect(typeof frame[k], k).toBe("string");
  } finally {
    ws.close();
  }
});
