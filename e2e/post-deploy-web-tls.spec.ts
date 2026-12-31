/**
 * Post-deploy gate (#404): the node's own HTTPS on :443, as the box is set.
 *
 * Read-only. `web_tls_name` empty (the default) → SongPlayer's HTTPS must be
 * off (:443 may be another program's, wall-songs' on songs-snv). A name set → the box's :443 itself is asked, with
 * the name as SNI and Host (so neither the LAN's DNS nor the Cloudflare tunnel
 * can answer for it): the certificate it presents, and `/api/v1/status` over
 * https. Polls ≤ 90 s after the restart. The verdict is `web-tls-gate.ts`;
 * that the name leads to the box on the LAN is `scripts/check_lan_dns.py`'s
 * (its own step of ci.yml's E2E job).
 */

import * as https from "node:https";
import * as net from "node:net";
import * as tls from "node:tls";
import { test, expect, type APIRequestContext } from "@playwright/test";
import {
  WEB_TLS_WAIT_MS,
  pollWebTls,
  webTlsFailures,
  webTlsSummary,
  type WebTlsRead,
} from "./web-tls-gate";

const PORT = 443;
const TIMEOUT_MS = 10_000;
/** The box: HTTPS listens on IPv4, and `localhost` may be `::1` first. */
const HOST = (() => {
  const host = new URL(process.env.SONGPLAYER_URL || "http://localhost:8920").hostname;
  return host === "localhost" ? "127.0.0.1" : host;
})();

async function getJson<T>(request: APIRequestContext, path: string): Promise<T | null> {
  try {
    const resp = await request.get(path, { timeout: TIMEOUT_MS });
    if (resp.status() !== 200) return null;
    return (await resp.json()) as T;
  } catch {
    return null;
  }
}

/** Whether anything accepts a TCP connection on the box's :443. */
function accepts(): Promise<boolean> {
  return new Promise((resolve) => {
    const socket = net.connect({ host: HOST, port: PORT });
    const end = (open: boolean) => {
      socket.destroy();
      resolve(open);
    };
    socket.setTimeout(TIMEOUT_MS, () => end(false));
    socket.once("connect", () => end(true));
    socket.once("error", () => end(false));
  });
}

/** The certificate :443 presents for `name`, whatever it is. */
function presented(name: string): Promise<WebTlsRead["cert"]> {
  return new Promise((resolve) => {
    const socket = tls.connect({
      host: HOST,
      port: PORT,
      servername: name,
      // Looked at below, not refused here: the verdict names what is wrong.
      rejectUnauthorized: false,
    });
    const end = (cert: WebTlsRead["cert"]) => {
      socket.destroy();
      resolve(cert);
    };
    socket.setTimeout(TIMEOUT_MS, () => end({ error: `no handshake in ${TIMEOUT_MS} ms` }));
    socket.once("error", (e) => end({ error: e.message }));
    socket.once("secureConnect", () => {
      const cert = socket.getPeerCertificate();
      end({
        names: (cert.subjectaltname ?? "")
          .split(", ")
          .filter((n) => n.startsWith("DNS:"))
          .map((n) => n.slice("DNS:".length)),
        validFromMs: Date.parse(cert.valid_from),
        validToMs: Date.parse(cert.valid_to),
        untrusted: socket.authorized ? null : String(socket.authorizationError),
      });
    });
  });
}

/** `version` of the status over https, the certificate checked as a browser does. */
function versionOverHttps(name: string): Promise<WebTlsRead["https"]> {
  return new Promise((resolve) => {
    const request = https.get(
      {
        host: HOST,
        port: PORT,
        servername: name,
        path: "/api/v1/status",
        headers: { Host: name },
        timeout: TIMEOUT_MS,
        agent: false,
      },
      (answer) => {
        let body = "";
        answer.setEncoding("utf8");
        answer.on("data", (chunk: string) => (body += chunk));
        answer.on("end", () => {
          if (answer.statusCode !== 200) return resolve({ error: `HTTP ${answer.statusCode}` });
          try {
            resolve({ version: String(JSON.parse(body).version) });
          } catch {
            resolve({ error: "the answer is not JSON" });
          }
        });
      },
    );
    request.once("timeout", () => request.destroy(new Error(`no answer in ${TIMEOUT_MS} ms`)));
    request.once("error", (e) => resolve({ error: e.message }));
  });
}

async function readWebTls(request: APIRequestContext): Promise<WebTlsRead> {
  const settings = await getJson<Record<string, string>>(request, "/api/v1/settings");
  const status = await getJson<NonNullable<WebTlsRead["status"]>>(request, "/api/v1/status");
  const configured = settings === null ? null : (settings.web_tls_name ?? "").trim();
  const open = await accepts();
  const ask = configured && open;
  return {
    configured,
    status,
    accepts: open,
    cert: ask ? await presented(configured) : null,
    https: ask ? await versionOverHttps(configured) : null,
  };
}

test.describe("the node's own HTTPS post-deploy verification (#404)", () => {
  test("HTTPS on :443 is what the box's web_tls_name asks for", async ({ page, request }) => {
    test.setTimeout(WEB_TLS_WAIT_MS + 60_000);
    const last = await pollWebTls(
      () => readWebTls(request),
      WEB_TLS_WAIT_MS,
      (ms) => page.waitForTimeout(ms),
    );
    console.log(`[#404 https] ${webTlsSummary(last, Date.now())}`);
    expect(webTlsFailures(last, Date.now()), "the node's own HTTPS").toEqual([]);
  });
});
