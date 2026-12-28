---
paths:
  - "crates/sp-server/src/mdns.rs"
  - "crates/sp-server/src/dante_guard*.rs"
---

# LAN `sp.local` mDNS advertisement (#51)

sp-server advertises `sp.local` (an mDNS A record → the box's routable LAN
IPv4) so the dashboard stays reachable at `http://sp.local:8920` when the
church LAN loses internet. `crates/sp-server/src/mdns.rs`, wired in
`lib.rs::start()`, surfaced on `/api/v1/status` as `lan_url` / `lan_ip`, shown
by the HealthBar's LAN segment. The node's https name
(`web_tls_name`, `spsnv.newlevel.media` at SNV) is a SEPARATE concern: outside it
goes over the tunnel behind Cloudflare Access (#155), on the LAN the router's
DNS, not mDNS, leads it to the box's own :443 (#404, `web-tls.md`). `sp.local` stays plain http, so
it is no secure context (no screen sharing from it).

## Crates + version-matching gotcha

- `mdns-sd` (pure-Rust mDNS-SD responder — no system Avahi/Bonjour) +
  `if-addrs` (interface enumeration). Pin `if-addrs` to the SAME minor
  `mdns-sd` itself requires (0.21.3 → `if-addrs ^0.15`, `socket2 ^0.6`) so
  cargo unifies them into ONE build instead of compiling two copies. Check
  `mdns-sd`'s Cargo.toml before bumping either.
- Deps live directly in `crates/sp-server/Cargo.toml` (single consumer), not
  workspace deps.

## `ServiceInfo::new` is how you publish a plain host A record

`ServiceInfo::new(ty_domain, instance, host_name, ip, port, props)` — register
a `_http._tcp.local.` service whose `host_name` is `"sp.local."` (trailing
dot) and the daemon answers BOTH `_http._tcp` browse queries AND a direct A
query for `sp.local`. Arg types that compile: `ip` = `std::net::IpAddr::V4(..)`
(bare `Ipv4Addr` does NOT impl `AsIpAddrs`); `props` = `&[("path","/")][..]`
(a slice, not `&[..;N]`). `get_fullname()` is `instance + ty_domain`
(IP-independent), so re-registering on an IP change reuses the same fullname —
unregister the old first (same-name conflict is the trap the CLAUDE.md NDI note
warns about).

## Coexistence with the NDI SDK's mDNS socket

The NDI failure (CLAUDE.md "NDI runtime mDNS binding is process-global") was its
announce socket binding a stale APIPA at `NDIlib_initialize()` and never
re-evaluating. `mdns-sd` binds `0.0.0.0:5353` with `SO_REUSEADDR` and
re-announces on IP change, so it does NOT share that failure mode; the two
sockets coexist as standard mDNS multi-responders. This module never touches
the NDI path. Windows `SO_REUSEADDR` co-reception is the one genuinely
uncertain bit — verify live, don't assume.

## IP selection: the default route's address, mDNS pinned to it (#255)

`select_lan_ipv4(addrs, default_route)` filters non-loopback / non-link-local
(169.254/16) / non-unspecified via std `Ipv4Addr` methods (#60's
`sp_ndi::network_ready` is deleted by #357; NDI's own rule is
`playback::ndi_runtime::bindable`).

- **The default route's address wins** when the host holds it as a real
  address: `default_route_ipv4` = a UDP socket `connect`ed to TEST-NET-2
  (198.51.100.1, no packet sent) and its `local_addr`. On a two-network PC
  (dstack `docs/two-networks.md`: the LAN leg holds the only default route,
  the Dante VLAN leg none) that is the LAN leg. The old rule — the lowest
  RFC1918 address — picked resolume-snv's Dante leg 10.77.7.107 over the LAN
  10.77.9.201 on 10.11.2026, so `sp.local` resolved to the Dante network.
- **Never the Dante card (#382).** `lan_ipv4(view, route)` takes only
  addresses outside the Dante guard's refused set, from the SAME read of the
  interfaces the guard judged (`dante_guard::current()`). No default route:
  the old rule (lowest private, else lowest routable), but only while
  `view.known`: the outputs were read and each typed `dante.ip` is held by
  some adapter. Otherwise any address may be the Dante card's new one, and
  only the default route's is trusted. Why: on 22.12.2026 at 11:48:32 CET the
  LAN lease was gone, `Dante70` had just got 10.77.7.21 and the output still
  named 10.77.7.107; `sp.local` named the Dante card for 30 s.
- **The daemon is pinned to that interface** before every register
  (`MdnsRegistrar::pin_interface`: `disable_interface(All)` then
  `enable_interface(Addr(ip))`; mdns-sd applies its selections in order, the
  last match wins), so nothing is announced on the Dante leg.
- The standard's next step (dstack, 10.11.2026): the LAN services refuse
  what arrives on the Dante leg — the Dante guard below (#255 item C).
- Live check: `/api/v1/status` `lan_ip` = the LAN address; from dev1
  `avahi-browse -rpt _http._tcp` shows no SongPlayer record on the Dante VLAN
  interface (`enp38s0.70`).

## Testability: the `MdnsRegistrar` seam

The real `ServiceDaemon` opens a socket and can't run in CI, so `reconcile`
(the register / re-register / clear state machine) is generic over a tiny
`MdnsRegistrar` trait (`register_service` / `unregister_service`, named
DIFFERENTLY from ServiceDaemon's inherent `register`/`unregister` to avoid any
resolution collision) and unit-tested with a call-recording fake. Errors are
reduced to `String` in the trait so the fake needn't construct an
`mdns_sd::Error`.

## Operator toggle + live verification

- `lan_mdns_enabled` DB setting (default on) — read ONCE at startup, so a flip
  needs a SongPlayer restart. Toggle via the
  generic `PATCH /api/v1/settings {"lan_mdns_enabled":"false"}`; no dedicated
  UI.
- The feature only ever DEGRADES: any mDNS failure logs a warn and leaves no
  advertisement (server never crashes, NDI untouched).
- Live resolution CANNOT be checked in Linux CI. Post-deploy: `Resolve-DnsName
  sp.local` from the box AND a phone on the LAN with internet dropped, then
  open `http://sp.local:8920`. The routes_tests + e2e only prove the
  wiring/plumbing.

## The Dante guard: LAN services refuse the Dante leg (#255 item C)

ROZHODNUTÉ (dstack, the two-network standard's owner, 10.11.2026; #255):
HTTP `:8920` keeps listening on `0.0.0.0` (#410 deleted the remote facade
`:4456`, the guard's second listener)
(a bind to the LAN address breaks when it changes) and DROPS, unread and
unanswered, every accepted connection whose LOCAL address
(`TcpStream::local_addr`) is in a Dante subnet. The app must be safe with
the firewall off; dstack's TCP-in block (the group `dstack Dante leg`) is
only the second line.

- **The set** (`dante_guard.rs`, pure): env `DANTE_SUBNET` (one IPv4 CIDR
  or a comma list, read ONCE at start; one bad item = the whole value
  ignored with one WARN) PLUS, always, the subnet of each enabled
  `type: dante` output's `ip`, its prefix from the host interface that
  holds that address (`if_addrs` `prefixlen`). #357: an address no
  interface holds right now keeps the subnet of the LAST set that contains
  it (`refused_set`'s `kept`, the live guard passes its own set), else it
  is refused as itself, a `/32`, until an interface shows its prefix — a
  Dante leg that drops its address (resolume-snv, 19.12.2026, 9 s) left the
  set empty, the guard refused nothing and the NDI address watch, which
  reads the same set, re-initialised for the Dante address. A disabled
  output or a moved `ip` drops the kept subnet. #382: an output that names
  its adapter (`dante.nic`) has EVERY subnet on that adapter refused, from
  its current addresses, the last ones kept while it has none
  (`dante_guard_leg.rs`), so a PC whose LAN and Dante addresses share one
  adapter must name the address, or its dashboard is refused. In a subnet an
  un-named adapter is on too (a LAN lease on the Dante card) only the named
  adapter's own address is refused (`/32`) and the subnet is never kept.
  An adapter renamed in Windows stays the Dante card: followed by its
  interface index (`NicNets::listed`), or, made again under another name, by
  the address it took over (`heirs`, its old subnet only). While the named
  adapter has no subnet of its own, now or kept (a typo, a rename while
  SongPlayer did not run), the `ip` beside it counts as a typed one, the card
  is not `known`, and once Windows says that no adapter has the name every
  address but the default route's is refused by itself (`all_but_lan`; the
  INFO says `unknown_adapter=true`), so NDI stays off it too. A settings PATCH that newly names the default route's adapter
  is refused (`dante_guard::check_names`). Neither = nothing refused. An IPv4-mapped IPv6 local
  address counts as its IPv4 one.
- **Live** (`dante_guard_live.rs`): one process-wide `DanteGuard`
  (`global()`), kept by `start` (awaited in `lib.rs` before mDNS, so its
  first pass is done; the interfaces through `if_addrs` every second, the
  audio outputs through `audio_out_config::load` every 10 s; a failed read
  keeps the set, an INFO when it changes). `current()` reads the interfaces
  now: mDNS and NDI's address watch use it. One listing runs at a time (one
  that hangs in Windows holds one thread); a reader beside it gets the last
  reading. Listings that fail or hang log one WARN, and one INFO once they
  work again. A connection
  on an address the last read does not list triggers one more read before it
  is judged (`judge`, at most one per 100 ms, a wait of 1 s at most and none
  while listings hang). The start waits 5 s for the
  first pass at most; until the outputs were read (then retried every second)
  and judged, only loopback and the default route's address are served.
  HTTP serves through `GuardedListener` (an axum 0.8 `serve::Listener`
  over `TcpListener` whose `accept` loops past refused streams). #404: the
  https listener on :443 wraps a second `GuardedListener` on the same guard,
  so it refuses the Dante leg before the TLS handshake. Each listener has its
  `Side`: its own count, its own once-a-minute WARN naming it.
- **Visible:** `GET /api/v1/status` `dante_refusals {http, https}` (the counts
  since the start; #410: no `remote` any more); one WARN per minute naming
  the peer and the local address (`warn_due`).
- **Tests:** pure in `dante_guard_tests.rs`; real sockets on 127.0.0.1 in
  `dante_guard_live_tests.rs` (axum). The refused set is written
  `127.0.0.1/8` — an address and
  its prefix, as an interface gives it — so the network's host bits must
  be cleared for the test to refuse (the RED kept them).
- **Live check (box):** from a Dante-leg host `curl http://<dante ip>:8920`
  gets the connection closed with no answer and `dante_refusals.http` +1;
  the LAN address is unaffected.
