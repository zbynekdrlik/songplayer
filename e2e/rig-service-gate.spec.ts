import { test, expect } from "@playwright/test";
import {
  configFailures,
  leaves,
  refusalFailures,
  statusFailures,
  unchangedPutFailures,
  type SchemaNode,
} from "./rig-service-gate";

// #405: the rig-service gate's verdict, without a box.

const EXPECTED = { machine: "resolume-snv", version: "0.119.0", lanIp: "10.77.9.201", outputs: ["out-4"] };

const LINK = {
  id: "ndi-sp-program",
  to: "SP-program",
  kind: "ndi",
  direction: "down",
  health: "ok",
  problems: [],
  detail: "",
};

function status(over: Record<string, unknown> = {}): Record<string, unknown> {
  return {
    app: "songplayer",
    version: "0.119.0",
    run_id: "ab",
    contract: 2,
    health: "ok",
    problems: [],
    machine: { name: "resolume-snv", addresses: ["10.77.7.107", "10.77.9.201"] },
    state: "on",
    switchable: false,
    links: [LINK, { ...LINK, id: "out-4", kind: "dante", latency_ms: 84.4 }],
    ...over,
  };
}

test("a status on the contract passes, a warn with its problem too (#405)", () => {
  expect(statusFailures(status(), EXPECTED)).toEqual([]);
  expect(statusFailures(status({ health: "warn", problems: ["x"] }), EXPECTED)).toEqual([]);
  expect(statusFailures(status(), { ...EXPECTED, lanIp: null })).toEqual([]);
});

test("each break of the status is named (#405)", () => {
  const cases: [Record<string, unknown>, string][] = [
    [{ app: "x" }, 'app is "x", not "songplayer"'],
    [{ contract: 1 }, "contract is 1, not 2"],
    [{ version: "0.1.0" }, 'version is "0.1.0", not "0.119.0"'],
    [{ state: "off" }, 'state is "off", not "on"'],
    [{ switchable: true }, "switchable is true, not false"],
    [{ run_id: "" }, "run_id names no run"],
    [{ problems: [1] }, "problems is no list of texts"],
    [{ health: "fine" }, 'health is "fine"'],
    [{ health: "bad", problems: ["dead"] }, 'health is bad: ["dead"]'],
    [{ health: "warn" }, "health is warn with 0 problems"],
    [{ problems: ["x"] }, "health is ok with 1 problems"],
    [{ machine: null }, "machine is missing"],
    [{ machine: { name: "snv", addresses: ["10.77.9.201"] } }, 'machine.name is "snv", not "resolume-snv"'],
    [
      { machine: { name: "resolume-snv", addresses: ["10.77.7.107"] } },
      "machine.addresses [10.77.7.107] lacks the LAN address 10.77.9.201",
    ],
    [
      { machine: { name: "resolume-snv", addresses: ["10.77.9.201", "127.0.0.1"] } },
      "machine.addresses holds 127.0.0.1",
    ],
    [
      { machine: { name: "resolume-snv", addresses: ["10.77.9.201", "100.100.1.1"] } },
      "machine.addresses holds 100.100.1.1",
    ],
    [{ links: [LINK] }, "links are [ndi-sp-program], not [ndi-sp-program, out-4]"],
    [{ links: [{ ...LINK, id: "out-4" }] }, "links are [out-4], not [ndi-sp-program, out-4]"],
    [
      { links: [LINK, { ...LINK, id: "out-4" }, { ...LINK, id: "out-2" }] },
      "links are [ndi-sp-program, out-2, out-4], not [ndi-sp-program, out-4]",
    ],
  ];
  for (const [over, why] of cases) expect(statusFailures(status(over), EXPECTED)).toEqual([why]);
  const up = statusFailures(status({ links: [{ ...LINK, direction: "up" }, { ...LINK, id: "out-4" }] }), EXPECTED);
  expect(up).toHaveLength(1);
  expect(up[0]).toContain("a link breaks the contract");
  expect(statusFailures(status({ extra: 1 }), EXPECTED)[0]).toContain("the status' keys are [app, contract, extra");
  // Just outside the shared range is an address like any other.
  for (const ip of ["100.63.1.1", "100.128.1.1"]) {
    const machine = { name: "resolume-snv", addresses: ["10.77.9.201", ip] };
    expect(statusFailures(status({ machine }), EXPECTED)).toEqual([]);
  }
  expect(statusFailures("<html>", EXPECTED)).toEqual(["the status is no JSON object"]);
});

const object = (properties: Record<string, SchemaNode>): SchemaNode => ({
  title: "t",
  type: "object",
  properties,
  required: Object.keys(properties),
  additionalProperties: false,
});
const gain: SchemaNode = { title: "g", type: "number", minimum: -60, maximum: 12, unit: "dB" };
const word = (...words: string[]): SchemaNode => ({ title: "w", type: "string", enum: words });
const bool: SchemaNode = { title: "b", type: "boolean" };

const SCHEMA = object({
  audio_outputs: object({
    "out-4": object({ name: { title: "n", type: "string", readOnly: true }, enabled: bool, gain_db: gain }),
  }),
  program_ndi_gain_db: gain,
  presentation_gain_db: gain,
  audio_fx_profile: word("snv", "pp"),
  program_transition: object({
    kind: word("fade", "cut"),
    ms: { title: "m", type: "integer", minimum: 1, maximum: 10000, unit: "ms" },
  }),
  gpu_clocks_hold: bool,
});

const CONFIG = {
  audio_outputs: { "out-4": { name: "Dante", enabled: true, gain_db: 0 } },
  program_ndi_gain_db: 0,
  presentation_gain_db: -6,
  audio_fx_profile: "snv",
  program_transition: { kind: "fade", ms: 300 },
  gpu_clocks_hold: true,
};

test("a config on its schema passes, with and without an output (#405)", () => {
  expect(configFailures(CONFIG, SCHEMA, ["out-4"])).toEqual([]);
  const none = object({ ...SCHEMA.properties, audio_outputs: { ...object({}), readOnly: true } });
  expect(configFailures({ ...CONFIG, audio_outputs: {} }, none, [])).toEqual([]);
  expect(leaves({ a: { b: 1 }, c: 2 })).toEqual(["a.b", "c"]);
});

test("each disagreement of the config and its schema is named (#405)", () => {
  const cases: [Record<string, unknown>, string][] = [
    [{ program_ndi_gain_db: 13 }, "program_ndi_gain_db is 13, its schema takes -60 to 12"],
    [{ program_ndi_gain_db: "0" }, 'program_ndi_gain_db is "0", its schema takes -60 to 12'],
    [{ program_transition: { kind: "fade", ms: 2.5 } }, "program_transition.ms is 2.5, no whole number"],
    [{ program_transition: { kind: "obs", ms: 300 } }, 'program_transition.kind is "obs", its schema takes [fade, cut]'],
    [{ gpu_clocks_hold: "true" }, 'gpu_clocks_hold is "true", no boolean'],
  ];
  for (const [over, why] of cases) expect(configFailures({ ...CONFIG, ...over }, SCHEMA, ["out-4"])).toEqual([why]);

  const extra = configFailures({ ...CONFIG, gemini_api_key: "x" }, SCHEMA, ["out-4"]);
  expect(extra[0]).toContain("the config holds [audio_fx_profile, audio_outputs, gemini_api_key");
  expect(extra[1]).toContain("the config's fields are");
  expect(configFailures(CONFIG, SCHEMA, ["out-4", "out-5"])).toHaveLength(1);
  const open = { ...SCHEMA, additionalProperties: true, required: [] };
  expect(configFailures(CONFIG, open, ["out-4"])).toEqual([
    "the config: the schema does not require every field",
    "the config: the schema takes unknown fields",
  ]);
  const bare = object({ ...SCHEMA.properties, program_ndi_gain_db: { type: "number", title: "g" } });
  expect(configFailures(CONFIG, bare, ["out-4"])).toEqual(["program_ndi_gain_db has no range or unit"]);
});

const TAG = `"${"a".repeat(32)}"`;

test("an unchanged PUT keeps the ETag and the config (#405)", () => {
  const read = { status: 200, etag: TAG, body: "{}" };
  expect(unchangedPutFailures(read, read, read)).toEqual([]);
  const other = { status: 200, etag: `"${"b".repeat(32)}"`, body: "{ }" };
  expect(unchangedPutFailures(read, other, read)).toHaveLength(2);
  expect(unchangedPutFailures(read, read, other)).toHaveLength(2);
  expect(unchangedPutFailures(read, { ...read, status: 400 }, read)).toEqual(["the unchanged PUT answers 400: {}"]);
  const untagged = { ...read, etag: undefined };
  expect(unchangedPutFailures(untagged, untagged, untagged)).toEqual(["GET /api/config has the ETag undefined"]);
});

test("a refusal has its status and names its error (#405)", () => {
  expect(refusalFailures("x", 412, { status: 412, body: '{"error":"stale"}' })).toEqual([]);
  expect(refusalFailures("x", 412, { status: 200, body: '{"error":"stale"}' })).toEqual(["x answers 200, not 412"]);
  for (const body of ["<html>", "{}", '{"error":""}']) {
    expect(refusalFailures("x", 412, { status: 412, body })).toEqual([`x names no error: ${body}`]);
  }
});
