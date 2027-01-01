// #404: the pure verdict of the node's own HTTPS (no browser, no box).
import { test, expect } from "@playwright/test";
import {
  MIN_DAYS_LEFT,
  pollWebTls,
  webTlsFailures,
  webTlsSummary,
  type PresentedCert,
  type WebTlsRead,
  type WebTlsStatus,
} from "./web-tls-gate";

const NAME = "spsnv.example.org";
const NOW = Date.UTC(2027, 0, 1);
const DAY = 86_400_000;
const VERSION = "0.119.0-dev.1";

const OFF: WebTlsStatus = {
  name: null,
  state: "off",
  listening: false,
  not_after: null,
  last_error: null,
};

const CERT: PresentedCert = {
  names: [NAME],
  validFromMs: NOW - 30 * DAY,
  validToMs: NOW + 60 * DAY,
  untrusted: null,
};

function off(over: Partial<WebTlsRead> = {}, shown: Partial<WebTlsStatus> = {}): WebTlsRead {
  return {
    configured: "",
    status: { version: VERSION, web_tls: { ...OFF, ...shown } },
    accepts: false,
    cert: null,
    https: null,
    ...over,
  };
}

function serving(over: Partial<WebTlsRead> = {}, shown: Partial<WebTlsStatus> = {}): WebTlsRead {
  return {
    configured: NAME,
    status: {
      version: VERSION,
      web_tls: {
        ...OFF,
        name: NAME,
        state: "serving",
        listening: true,
        not_after: CERT.validToMs / 1000,
        ...shown,
      },
    },
    accepts: true,
    cert: CERT,
    https: { version: VERSION },
    ...over,
  };
}

test("no name: off and nothing on :443 passes", () => {
  expect(webTlsFailures(off(), NOW)).toEqual([]);
  expect(webTlsSummary(off(), NOW)).toBe("name (none), state off, :443 closed");
});

test("no name: SongPlayer that listens or claims to serve fails, another program on :443 is not ours", () => {
  // songs-snv: wall-songs serves its own page on :443 (#448).
  expect(webTlsFailures(off({ accepts: true }), NOW)).toEqual([]);
  expect(webTlsFailures(off({}, { state: "waiting", listening: true }), NOW)).toEqual([
    "web_tls_name is empty, but web_tls.state is waiting",
    "web_tls_name is empty, but web_tls.listening is true",
  ]);
});

test("a name served with a good certificate passes", () => {
  expect(webTlsFailures(serving(), NOW)).toEqual([]);
  expect(webTlsSummary(serving(), NOW)).toBe(
    `name ${NAME}, state serving, :443 accepts, certificate [${NAME}] 60 days left`,
  );
});

test("a state other than serving fails with its reason", () => {
  const failed = { state: "serving_renewal_failed", last_error: "HTTP 500" };
  expect(webTlsFailures(serving({}, failed), NOW)).toEqual([
    "web_tls.state is serving_renewal_failed, not serving: HTTP 500",
  ]);
  const unstored = "the certificate could not be stored: disk full";
  expect(webTlsFailures(serving({}, { last_error: unstored }), NOW)).toEqual([
    `web_tls is serving, but reports: ${unstored}`,
  ]);
  const waiting = serving({ accepts: false, cert: null }, { state: "waiting", listening: false });
  expect(webTlsFailures(waiting, NOW)).toEqual([
    "web_tls.state is waiting, not serving",
    "nothing accepts on :443",
  ]);
  expect(webTlsFailures(serving({}, { name: "old.example.org" }), NOW)).toEqual([
    `web_tls.name is old.example.org, not ${NAME}`,
  ]);
});

test("the presented certificate is judged itself, whatever the status says", () => {
  const cert = (over: Partial<PresentedCert>) =>
    webTlsFailures(serving({ cert: { ...CERT, ...over } }), NOW);
  expect(cert({ names: ["other.example.org"] })).toEqual([
    `the certificate on :443 names [other.example.org], not ${NAME}`,
  ]);
  expect(cert({ names: ["SPSNV.example.org"] })).toEqual([]);
  expect(cert({ untrusted: "DEPTH_ZERO_SELF_SIGNED_CERT" })).toEqual([
    "the certificate on :443 is not trusted: DEPTH_ZERO_SELF_SIGNED_CERT",
  ]);
  expect(cert({ validFromMs: NOW + 1 })).toEqual(["the certificate on :443 is not valid yet"]);
  expect(cert({ validToMs: NOW - 2 * DAY })).toEqual([
    "the certificate on :443 expired 2 days ago",
  ]);
  expect(MIN_DAYS_LEFT).toBe(14);
  expect(cert({ validToMs: NOW + 14 * DAY + 1 })).toEqual([]);
  expect(cert({ validToMs: NOW + 14 * DAY })).toEqual([
    "the certificate on :443 has 14 days left, it must have more than 14",
  ]);
  expect(webTlsFailures(serving({ cert: { error: "ECONNRESET" } }), NOW)).toEqual([
    `no TLS handshake on :443 for ${NAME}: ECONNRESET`,
  ]);
  expect(webTlsFailures(serving({ cert: null }), NOW)).toEqual([
    `no certificate was read from :443 for ${NAME}`,
  ]);
});

test("https must answer with the version :8920 answers with", () => {
  expect(webTlsFailures(serving({ https: { version: "0.118.0" } }), NOW)).toEqual([
    `https answers with version 0.118.0, :8920 with ${VERSION}`,
  ]);
  expect(webTlsFailures(serving({ https: { error: "HTTP 502" } }), NOW)).toEqual([
    `GET https://${NAME}/api/v1/status: HTTP 502`,
  ]);
  expect(webTlsFailures(serving({ https: null }), NOW)).toEqual([
    "the status was not read over https",
  ]);
});

test("a box that does not answer fails, never passes as off", () => {
  expect(webTlsFailures(off({ configured: null }), NOW)).toEqual([
    "GET /api/v1/settings did not answer",
  ]);
  expect(webTlsFailures(off({ status: null }), NOW)).toEqual(["GET /api/v1/status did not answer"]);
  expect(webTlsFailures(off({ status: { version: VERSION } }), NOW)).toEqual([
    "GET /api/v1/status carries no web_tls",
  ]);
});

test("the poll ends on the first good read, or on the last one at its bound", async () => {
  let clock = NOW;
  const sleep = async (ms: number) => {
    clock += ms;
  };
  const reads = [serving({ accepts: false }), serving({ accepts: false }), serving()];
  let asked = 0;
  const good = await pollWebTls(async () => reads[asked++], 60_000, sleep, 3_000, () => clock);
  expect(webTlsFailures(good, NOW)).toEqual([]);
  expect(asked).toBe(3);

  asked = 0;
  const never = async () => {
    asked += 1;
    return serving({ accepts: false });
  };
  const bad = await pollWebTls(never, 9_000, sleep, 3_000, () => clock);
  expect(webTlsFailures(bad, NOW)).toEqual(["nothing accepts on :443"]);
  expect(asked).toBe(4);
});
