import { test, expect } from "@playwright/test";
import {
  fxPushFailures,
  type FxPushView,
  peerSetupFailures,
  probeFailures,
  transferFailures,
  type ExchangeStatusView,
  type ProbeResult,
  type TransferProbe,
} from "./peer-probe-gate";

const HOST = "spsnv.newlevel.media";

const ok: ProbeResult = {
  name: "snv",
  base_url: "https://spsnv.newlevel.media",
  ok: true,
  artifacts: 4211,
  jobs: 0,
  latency_ms: 180,
  error: null,
};

const setUp: ExchangeStatusView = {
  node_name: "pp",
  config_error: null,
  peers: [{ name: "snv", base_url: "https://spsnv.newlevel.media", has_key: true, cf_access: true }],
};

test.describe("peer probe gate (#229)", () => {
  test("a live read through the public host passes", () => {
    expect(probeFailures([ok], "snv", HOST)).toEqual([]);
  });

  test("a missing peer fails", () => {
    expect(probeFailures([], "snv", HOST)).toEqual(["no peer named snv is configured"]);
  });

  test("a read over the LAN is not the Cloudflare path", () => {
    const lan = { ...ok, base_url: "http://10.77.9.201:8920" };
    expect(probeFailures([lan], "snv", HOST)).toEqual([
      "peer snv is not read through https://spsnv.newlevel.media (base_url http://10.77.9.201:8920)",
    ]);
  });

  test("a host that only starts with the public name is not it", () => {
    const other = { ...ok, base_url: "https://spsnv.newlevel.media.example.com" };
    expect(probeFailures([other], "snv", HOST)).toHaveLength(1);
    const plain = { ...ok, base_url: "http://spsnv.newlevel.media" };
    expect(probeFailures([plain], "snv", HOST)).toHaveLength(1);
    const port = { ...ok, base_url: "https://spsnv.newlevel.media:8443" };
    expect(probeFailures([port], "snv", HOST)).toHaveLength(1);
    const path = { ...ok, base_url: "https://spsnv.newlevel.media/songplayer" };
    expect(probeFailures([path], "snv", HOST)).toEqual([]);
    const junk = { ...ok, base_url: "not a url" };
    expect(probeFailures([junk], "snv", HOST)).toHaveLength(1);
  });

  test("a refused read fails with its error", () => {
    const refused = {
      ...ok,
      ok: false,
      artifacts: 0,
      error: "refused by Cloudflare Access (HTTP 302) - check the service token",
    };
    expect(probeFailures([refused], "snv", HOST)).toEqual([
      "reading snv's catalog failed: refused by Cloudflare Access (HTTP 302) - check the service token",
    ]);
  });

  test("a refused read with no error text still fails", () => {
    const refused = { ...ok, ok: false, artifacts: 0, error: null };
    expect(probeFailures([refused], "snv", HOST)).toEqual([
      "reading snv's catalog failed: no error text",
    ]);
  });

  test("an empty catalog fails, one artifact passes", () => {
    expect(probeFailures([{ ...ok, artifacts: 0 }], "snv", HOST)).toEqual([
      "snv's catalog lists no artifact",
    ]);
    expect(probeFailures([{ ...ok, artifacts: 1 }], "snv", HOST)).toEqual([]);
  });

  test("another peer's read is not this one's", () => {
    expect(probeFailures([{ ...ok, name: "other" }], "snv", HOST)).toEqual([
      "no peer named snv is configured",
    ]);
  });
});

const SHA = "ab".repeat(32);

const moved: TransferProbe = {
  name: "snv",
  base_url: "https://spsnv.newlevel.media",
  ok: true,
  artifact: { youtube_id: "aaaaaaaaaaa", kind: "lyrics", size: 4321, sha256: SHA },
  bytes: 4321,
  sha256: SHA,
  latency_ms: 900,
  error: null,
};

test.describe("PP's real transfer from SNV (#229)", () => {
  test("a whole file with the catalog's sha256 passes", () => {
    expect(transferFailures([moved], "snv", HOST)).toEqual([]);
  });

  test("a missing peer fails", () => {
    expect(transferFailures([{ ...moved, name: "other" }], "snv", HOST)).toEqual([
      "no peer named snv is configured",
    ]);
  });

  test("a transfer off the public host is not the Cloudflare path", () => {
    const lan = { ...moved, base_url: "http://10.77.9.201:8920" };
    expect(transferFailures([lan], "snv", HOST)).toEqual([
      "peer snv is not read through https://spsnv.newlevel.media (base_url http://10.77.9.201:8920)",
    ]);
  });

  test("a refused transfer fails with its error, or without one", () => {
    const refused = {
      ...moved,
      ok: false,
      bytes: null,
      sha256: null,
      error: "sha256 mismatch: the catalog says x, the bytes are y",
    };
    expect(transferFailures([refused], "snv", HOST)).toEqual([
      "transferring an artifact from snv failed: sha256 mismatch: the catalog says x, the bytes are y",
    ]);
    expect(transferFailures([{ ...refused, error: null }], "snv", HOST)).toEqual([
      "transferring an artifact from snv failed: no error text",
    ]);
  });

  test("a probe that names no artifact fails", () => {
    expect(transferFailures([{ ...moved, artifact: null }], "snv", HOST)).toEqual([
      "snv: the probe names no artifact it transferred",
    ]);
  });

  test("a short transfer fails with both byte counts", () => {
    expect(transferFailures([{ ...moved, bytes: 4320 }], "snv", HOST)).toEqual([
      "snv's lyrics of aaaaaaaaaaa: 4320 bytes arrived, the catalog says 4321",
    ]);
    expect(transferFailures([{ ...moved, bytes: null }], "snv", HOST)).toEqual([
      "snv's lyrics of aaaaaaaaaaa: no bytes arrived, the catalog says 4321",
    ]);
  });

  test("another sha256 fails with both", () => {
    const other = "cd".repeat(32);
    expect(transferFailures([{ ...moved, sha256: other }], "snv", HOST)).toEqual([
      `snv's lyrics of aaaaaaaaaaa: sha256 ${other} arrived, the catalog says ${SHA}`,
    ]);
    expect(transferFailures([{ ...moved, sha256: null }], "snv", HOST)).toEqual([
      `snv's lyrics of aaaaaaaaaaa: sha256 none arrived, the catalog says ${SHA}`,
    ]);
  });

  test("a metadata entry or an empty file proves no file transfer", () => {
    const metadata = { ...moved, artifact: { ...moved.artifact!, kind: "metadata" } };
    expect(transferFailures([metadata], "snv", HOST)).toEqual([
      "snv's metadata of aaaaaaaaaaa is not a file artifact",
    ]);
    const empty = { ...moved, bytes: 0, artifact: { ...moved.artifact!, size: 0 } };
    expect(transferFailures([empty], "snv", HOST)).toEqual([
      "snv's lyrics of aaaaaaaaaaa is empty: no bytes were transferred",
    ]);
  });
});

test.describe("PP's identity and its peer (#229)", () => {
  test("node pp with peer snv through Cloudflare passes", () => {
    expect(peerSetupFailures(setUp, "pp", "snv", HOST)).toEqual([]);
  });

  test("settings that do not hold fail with their reason alone", () => {
    const bad = { node_name: null, config_error: "peers: position 0: bad base_url", peers: [] };
    expect(peerSetupFailures(bad, "pp", "snv", HOST)).toEqual([
      "the exchange settings do not hold: peers: position 0: bad base_url",
    ]);
  });

  test("another node name, or none, fails", () => {
    expect(peerSetupFailures({ ...setUp, node_name: "snv" }, "pp", "snv", HOST)).toEqual([
      'node_name is "snv", not "pp" (PP\'s own DB keeps it; no deploy writes it)',
    ]);
    expect(peerSetupFailures({ ...setUp, node_name: null }, "pp", "snv", HOST)).toEqual([
      'node_name is not set, not "pp" (PP\'s own DB keeps it; no deploy writes it)',
    ]);
  });

  test("no peer snv fails", () => {
    expect(peerSetupFailures({ ...setUp, peers: [] }, "pp", "snv", HOST)).toEqual([
      "no peer named snv is configured",
    ]);
  });

  test("a peer snv off the public host fails", () => {
    const lan = { ...setUp.peers[0], base_url: "http://10.77.9.201:8920" };
    expect(peerSetupFailures({ ...setUp, peers: [lan] }, "pp", "snv", HOST)).toEqual([
      "peer snv is not read through https://spsnv.newlevel.media (base_url http://10.77.9.201:8920)",
    ]);
  });

  test("a peer snv with no key fails", () => {
    const keyless = { ...setUp.peers[0], has_key: false };
    expect(peerSetupFailures({ ...setUp, peers: [keyless] }, "pp", "snv", HOST)).toEqual([
      "peer snv has no key (SNV's peer_api_key)",
    ]);
  });

  test("a peer snv with no Cloudflare token fails naming the token", () => {
    const bare = { ...setUp.peers[0], cf_access: false };
    const failures = peerSetupFailures({ ...setUp, peers: [bare] }, "pp", "snv", HOST);
    expect(failures).toHaveLength(1);
    expect(failures[0]).toContain("no Cloudflare Access service token");
    expect(failures[0]).toContain("cf_client_id + cf_client_secret");
  });
});

test.describe("playlist sound push gate (#355)", () => {
  const taken: FxPushView = {
    peer: "snv",
    at_ms: 1,
    ok: true,
    sent: 6,
    matched: 6,
    unmatched: [],
    error: null,
    paused: false,
  };

  test("a push SNV took passes", () => {
    expect(fxPushFailures(taken, "snv")).toEqual([]);
  });

  test("no push yet, another peer, a refusal, nothing sent or nothing matched each fail", () => {
    expect(fxPushFailures(null, "snv")).toEqual(["no playlist sound push to snv yet"]);
    expect(fxPushFailures({ ...taken, peer: "x" }, "snv")).toEqual([
      "the push went to x, not snv",
    ]);
    expect(
      fxPushFailures({ ...taken, ok: false, error: "paused there (HTTP 503)", paused: true }, "snv"),
    ).toEqual(["the push to snv was not taken: paused there (HTTP 503)"]);
    expect(fxPushFailures({ ...taken, ok: false, error: null }, "snv")).toEqual([
      "the push to snv was not taken: no error text",
    ]);
    expect(fxPushFailures({ ...taken, sent: 0, matched: 0 }, "snv")).toEqual([
      "the push to snv carried no playlist",
    ]);
    expect(fxPushFailures({ ...taken, matched: 0 }, "snv")).toEqual([
      "snv matched none of the 6 playlists pushed",
    ]);
  });
});
