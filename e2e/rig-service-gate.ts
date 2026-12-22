/**
 * #405: dcontroller's rig-service contract (`docs/rig-service.md`) — the
 * post-deploy gate's pure verdict (unit-tested in the mock suite by
 * `rig-service-gate.spec.ts`, run on the box by
 * `post-deploy-rig-service.spec.ts`).
 */

import { isIPv4 } from "node:net";

/** A schema node, the parts the verdict reads. */
export interface SchemaNode {
  type?: string;
  title?: string;
  minimum?: number;
  maximum?: number;
  unit?: string;
  enum?: string[];
  readOnly?: boolean;
  properties?: Record<string, SchemaNode>;
  required?: string[];
  additionalProperties?: boolean;
}

const WORDS = ["ok", "warn", "bad"];
/** A VPN's shared range, 100.64.0.0/10 (Tailscale): never the rig's. */
function isShared(ip: string): boolean {
  const [a, b] = ip.split(".").map(Number);
  return a === 100 && b >= 64 && b < 128;
}

/** The status' keys (the doc's table). */
const STATUS_KEYS = [
  "app",
  "contract",
  "health",
  "links",
  "machine",
  "problems",
  "run_id",
  "state",
  "switchable",
  "version",
];
/** The config's fields that need no output, each a leaf's path. */
export const FIXED_FIELDS = [
  "audio_fx_profile",
  "gpu_clocks_hold",
  "presentation_gain_db",
  "program_ndi_gain_db",
  "program_transition.kind",
  "program_transition.ms",
];

function isObject(v: unknown): v is Record<string, unknown> {
  return typeof v === "object" && v !== null && !Array.isArray(v);
}

/**
 * What breaks the contract in `GET /api/status`. `expected.machine`: the
 * name the box must carry; `expected.version`: `GET /api/v1/status`'s;
 * `expected.lanIp`: its `lan_ip`, one of the machine's addresses;
 * `expected.outputs`: the ids of the ENABLED audio outputs of
 * `GET /api/v1/program`, each a link of its own beside NDI. `bad` health fails (the program is not going out), a `warn` does not: its own
 * gates judge what it names.
 */
export function statusFailures(
  status: unknown,
  expected: { machine: string; version: string; lanIp: string | null; outputs: string[] },
): string[] {
  if (!isObject(status)) return ["the status is no JSON object"];
  const failures: string[] = [];
  const keys = Object.keys(status).sort();
  if (keys.join() !== STATUS_KEYS.join()) failures.push(`the status' keys are [${keys.join(", ")}]`);
  const is = (key: string, want: unknown) => {
    if (status[key] !== want) failures.push(`${key} is ${JSON.stringify(status[key])}, not ${JSON.stringify(want)}`);
  };
  is("app", "songplayer");
  is("contract", 2);
  is("version", expected.version);
  is("state", "on");
  is("switchable", false);
  if (typeof status.run_id !== "string" || status.run_id === "") failures.push("run_id names no run");

  const problems = status.problems;
  const listed = Array.isArray(problems) && problems.every((p) => typeof p === "string" && p !== "");
  if (!listed) failures.push("problems is no list of texts");
  if (!WORDS.includes(String(status.health))) failures.push(`health is ${JSON.stringify(status.health)}`);
  else if (status.health === "bad") failures.push(`health is bad: ${JSON.stringify(problems)}`);
  else if (listed && (status.health === "ok") !== (problems.length === 0)) {
    failures.push(`health is ${status.health} with ${problems.length} problems`);
  }

  const machine = status.machine;
  if (!isObject(machine)) failures.push("machine is missing");
  else {
    if (machine.name !== expected.machine) failures.push(`machine.name is ${JSON.stringify(machine.name)}, not "${expected.machine}"`);
    const addresses = Array.isArray(machine.addresses) ? machine.addresses.map(String) : [];
    if (addresses.length === 0) failures.push("machine.addresses is empty");
    for (const a of addresses) {
      if (!isIPv4(a) || a.startsWith("127.") || a.startsWith("169.254.") || isShared(a)) failures.push(`machine.addresses holds ${a}`);
    }
    if (expected.lanIp !== null && !addresses.includes(expected.lanIp)) {
      failures.push(`machine.addresses [${addresses.join(", ")}] lacks the LAN address ${expected.lanIp}`);
    }
  }

  const links = Array.isArray(status.links) ? status.links : [];
  const ids = links.map((l) => (isObject(l) ? String(l.id) : "?")).sort();
  const wanted = ["ndi-sp-program", ...expected.outputs].sort();
  if (ids.join() !== wanted.join()) failures.push(`links are [${ids.join(", ")}], not [${wanted.join(", ")}]`);
  for (const l of links) {
    const good =
      isObject(l) &&
      [l.id, l.to, l.kind].every((t) => typeof t === "string" && t !== "") &&
      l.direction === "down" &&
      WORDS.includes(String(l.health)) &&
      (l.latency_ms === undefined || typeof l.latency_ms === "number");
    if (!good) failures.push(`a link breaks the contract: ${JSON.stringify(l)}`);
  }
  return failures;
}

/** Where `value` is not what `node` takes. */
function valueFailures(node: SchemaNode, value: unknown, at: string): string[] {
  if (node.type === "object") {
    if (!isObject(value)) return [`${at || "the config"} is no object`];
    const inSchema = Object.keys(node.properties ?? {}).sort();
    const inConfig = Object.keys(value).sort();
    const failures: string[] = [];
    if (inSchema.join() !== inConfig.join()) {
      failures.push(`${at || "the config"} holds [${inConfig.join(", ")}], its schema [${inSchema.join(", ")}]`);
    }
    if ([...(node.required ?? [])].sort().join() !== inSchema.join()) {
      failures.push(`${at || "the config"}: the schema does not require every field`);
    }
    if (node.additionalProperties !== false) failures.push(`${at || "the config"}: the schema takes unknown fields`);
    for (const key of inSchema.filter((k) => k in value)) {
      failures.push(...valueFailures((node.properties ?? {})[key], value[key], at === "" ? key : `${at}.${key}`));
    }
    return failures;
  }
  const failures: string[] = [];
  if (!node.title) failures.push(`${at} has no title`);
  if (node.type === "number" || node.type === "integer") {
    const { minimum: min, maximum: max } = node;
    if (min === undefined || max === undefined || !node.unit) failures.push(`${at} has no range or unit`);
    else if (typeof value !== "number" || value < min || value > max) {
      failures.push(`${at} is ${JSON.stringify(value)}, its schema takes ${min} to ${max}`);
    } else if (node.type === "integer" && !Number.isInteger(value)) failures.push(`${at} is ${value}, no whole number`);
  } else if (node.type === "boolean") {
    if (typeof value !== "boolean") failures.push(`${at} is ${JSON.stringify(value)}, no boolean`);
  } else if (node.type === "string") {
    if (typeof value !== "string") failures.push(`${at} is ${JSON.stringify(value)}, no text`);
    else if (node.enum !== undefined && !node.enum.includes(value)) {
      failures.push(`${at} is "${value}", its schema takes [${node.enum.join(", ")}]`);
    }
  } else failures.push(`${at} has the type ${JSON.stringify(node.type)}`);
  return failures;
}

/** Every leaf's path of a config. */
export function leaves(value: unknown, at = ""): string[] {
  if (!isObject(value)) return [at];
  return Object.entries(value).flatMap(([k, v]) => leaves(v, at === "" ? k : `${at}.${k}`));
}

/**
 * Where the config and its schema disagree, field by field, or the config
 * lacks a field of the doc. `outputs`: the ids `GET /api/v1/program` lists.
 */
export function configFailures(config: unknown, schema: SchemaNode, outputs: string[]): string[] {
  const failures = valueFailures(schema, config, "");
  const wanted = [
    ...FIXED_FIELDS,
    ...outputs.flatMap((id) => ["enabled", "gain_db", "name"].map((f) => `audio_outputs.${id}.${f}`)),
  ].sort();
  const held = leaves(config)
    .filter((path) => path !== "audio_outputs")
    .sort();
  if (wanted.join() !== held.join()) failures.push(`the config's fields are [${held.join(", ")}], not [${wanted.join(", ")}]`);
  return failures;
}

/** One answer of `/api/config`. */
export interface ConfigAnswer {
  status: number;
  etag: string | undefined;
  body: string;
}

/** What is wrong with the answer to a `PUT` of the config as it was read. */
export function unchangedPutFailures(read: ConfigAnswer, put: ConfigAnswer, after: ConfigAnswer): string[] {
  const failures: string[] = [];
  if (!/^"[0-9a-f]{32}"$/.test(read.etag ?? "")) failures.push(`GET /api/config has the ETag ${read.etag}`);
  if (put.status !== 200) failures.push(`the unchanged PUT answers ${put.status}: ${put.body}`);
  for (const [what, a] of [
    ["the unchanged PUT", put],
    ["the GET after it", after],
  ] as const) {
    if (a.etag !== read.etag) failures.push(`${what} answers the ETag ${a.etag}, not ${read.etag}`);
    if (a.body !== read.body) failures.push(`${what} answers another config: ${a.body}`);
  }
  return failures;
}

/** What is wrong with a refusal that must be `want` with `{"error"}`. */
export function refusalFailures(what: string, want: number, got: { status: number; body: string }): string[] {
  const failures: string[] = [];
  if (got.status !== want) failures.push(`${what} answers ${got.status}, not ${want}`);
  let error: unknown;
  try {
    error = (JSON.parse(got.body) as { error?: unknown }).error;
  } catch {
    error = undefined;
  }
  if (typeof error !== "string" || error === "") failures.push(`${what} names no error: ${got.body}`);
  return failures;
}
