// #364: what a phone in the hall sees of the AirPlay receiver: its entry
// `_airplay._tcp` over multicast DNS. The question and the answer's reading
// are pure (airplay-advert.spec.ts); `askAirplay` sends it out of ONE
// address, the PC's LAN one, never the Dante leg's.

import { createSocket } from "node:dgram";

const SERVICE = "_airplay._tcp.local";
const PTR = 12;
const A = 1;
const SRV = 33;

/** One answer: the receivers it names, with the port and addresses of each. */
export type Advert = { name: string; port: number | null; addresses: string[] };

export function airplayQuestion(): Buffer {
  const labels = SERVICE.split(".").map((l) => Buffer.concat([Buffer.from([l.length]), Buffer.from(l)]));
  const head = Buffer.from([0, 1, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0]);
  return Buffer.concat([head, ...labels, Buffer.from([0, 0, PTR, 0, 1])]);
}

/** The labels of the name at `at`, and where the message goes on after it. */
function nameAt(message: Buffer, at: number): { labels: string[]; next: number } {
  const labels: string[] = [];
  let next = -1;
  // A name may point back; a message that points in a circle is refused.
  for (let jumps = 0; jumps < 20; ) {
    const n = message.readUInt8(at);
    if (n === 0) return { labels, next: next < 0 ? at + 1 : next };
    if (n >= 0xc0) {
      if (next < 0) next = at + 2;
      at = message.readUInt16BE(at) & 0x3fff;
      jumps += 1;
    } else {
      labels.push(message.toString("utf8", at + 1, at + 1 + n));
      at += 1 + n;
    }
  }
  throw new Error("a DNS name that points in a circle");
}

/** The AirPlay receivers in a DNS answer. */
export function airplayAdverts(message: Buffer): Advert[] {
  let at = 12;
  for (let q = message.readUInt16BE(4); q > 0; q--) at = nameAt(message, at).next + 4;
  const names: string[] = [];
  const places = new Map<string, { port: number; host: string }>();
  const hosts = new Map<string, string[]>();
  const records = message.readUInt16BE(6) + message.readUInt16BE(8) + message.readUInt16BE(10);
  for (let r = 0; r < records; r++) {
    const owner = nameAt(message, at);
    const [kind, length] = [message.readUInt16BE(owner.next), message.readUInt16BE(owner.next + 8)];
    const data = owner.next + 10;
    const key = owner.labels.join(".");
    if (kind === PTR && key === SERVICE) {
      names.push(nameAt(message, data).labels[0]);
    } else if (kind === SRV) {
      places.set(key, { port: message.readUInt16BE(data + 4), host: nameAt(message, data + 6).labels.join(".") });
    } else if (kind === A) {
      hosts.set(key, [...(hosts.get(key) ?? []), [...message.subarray(data, data + 4)].join(".")]);
    }
    at = data + length;
  }
  return names.map((name) => {
    const place = places.get(`${name}.${SERVICE}`);
    return { name, port: place?.port ?? null, addresses: hosts.get(place?.host ?? "") ?? [] };
  });
}

/** Why a phone would not find the receiver `name` at `lan`:`port` (empty = it does). */
export function advertFailures(adverts: Advert[], name: string, lan: string, port: number): string[] {
  const mine = adverts.filter((a) => a.name === name);
  if (mine.length === 0) {
    const seen = adverts.map((a) => a.name).join(", ") || "nobody";
    return [`"${name}" is not advertised as _airplay._tcp on the LAN (seen: ${seen})`];
  }
  return mine
    .filter((a) => a.port !== port || a.addresses.join() !== lan)
    .map((a) => `"${name}" is advertised at ${a.addresses.join(", ") || "no address"} port ${a.port}, not ${lan} port ${port}`);
}

/** Ask the LAN of the address `from`; everything that answers in `waitMs`. */
export async function askAirplay(from: string, waitMs = 2_000): Promise<Advert[]> {
  const socket = createSocket("udp4");
  const heard: Advert[] = [];
  let broken: unknown;
  socket.on("error", (e) => (broken = e));
  socket.on("message", (message) => {
    try {
      heard.push(...airplayAdverts(message));
    } catch (e) {
      broken = e;
    }
  });
  await new Promise<void>((ready) => socket.bind(0, from, ready));
  socket.setMulticastInterface(from);
  socket.send(airplayQuestion(), 5353, "224.0.0.251");
  await new Promise((r) => setTimeout(r, waitMs));
  socket.close();
  if (broken) throw broken;
  return heard;
}
