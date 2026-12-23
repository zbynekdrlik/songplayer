import { test, expect } from "@playwright/test";
import { advertFailures, airplayAdverts, airplayQuestion } from "./airplay-advert";

// #364: the AirPlay entry's reading (pure). The answer is the one UxPlay's
// Bonjour gave on the hall LAN on 23.12.2026, without its text record.

const text = (s: string) => Buffer.from(s).toString("hex");
const label = (s: string) => Buffer.from([s.length]).toString("hex") + text(s);
const SERVICE = label("_airplay") + label("_tcp") + label("local") + "00";
const HOST = label("resolume-snv") + label("local") + "00";
const record = (owner: string, kind: string, data: string) =>
  owner + kind + "0001" + "00000078" + (data.length / 2).toString(16).padStart(4, "0") + data;
const answer = (...records: string[]) =>
  Buffer.from("00008400" + "0000" + records.length.toString(16).padStart(4, "0") + "00000000" + records.join(""), "hex");

const ptr = record(SERVICE, "000c", label("SongPlayer") + SERVICE);
const srv = record(label("SongPlayer") + SERVICE, "0021", "00000000" + "1b58" + HOST);
const a = record(HOST, "0001", "0a4d0915");
const LAN = { name: "SongPlayer", port: 7000, addresses: ["10.77.9.21"] };

test("the question asks for _airplay._tcp once", () => {
  expect(airplayQuestion().toString("hex")).toBe("000100000001000000000000" + SERVICE + "000c0001");
});

test("an answer gives the receiver's name, port and address", () => {
  expect(airplayAdverts(answer(ptr, srv, a))).toEqual([LAN]);
  // The question may be repeated in it, and a name may point back: the
  // service's name begins at byte 12, right after the head.
  const pointing = record("c00c", "000c", label("SongPlayer") + "c00c");
  const place = record(label("SongPlayer") + "c00c", "0021", "00000000" + "1b58" + HOST);
  const records = pointing + place + a;
  const repeated = "000084000001000300000000" + SERVICE + "000c0001" + records;
  expect(airplayAdverts(Buffer.from(repeated, "hex"))).toEqual([LAN]);
  expect(airplayAdverts(answer(ptr))).toEqual([{ name: "SongPlayer", port: null, addresses: [] }]);
  expect(airplayAdverts(answer(srv, a))).toEqual([]);
});

test("a name that points at itself is refused", () => {
  expect(() => airplayAdverts(answer(record("c00c", "000c", "00")))).toThrow("circle");
});

test("the receiver must be seen, and at the LAN address alone", () => {
  const judge = (...adverts: (typeof LAN)[]) => advertFailures(adverts, "SongPlayer", "10.77.9.21", 7000);
  expect(judge(LAN, { ...LAN, name: "TV", addresses: [] })).toEqual([]);
  expect(judge()).toEqual(['"SongPlayer" is not advertised as _airplay._tcp on the LAN (seen: nobody)']);
  expect(judge({ ...LAN, name: "TV" })[0]).toContain("(seen: TV)");
  const dante = { ...LAN, addresses: ["10.77.9.21", "10.77.7.21"] };
  expect(judge(dante)).toEqual(['"SongPlayer" is advertised at 10.77.9.21, 10.77.7.21 port 7000, not 10.77.9.21 port 7000']);
  expect(judge({ ...LAN, port: 7001 })).toHaveLength(1);
  expect(judge({ ...LAN, addresses: [] })[0]).toContain("at no address port 7000");
});
