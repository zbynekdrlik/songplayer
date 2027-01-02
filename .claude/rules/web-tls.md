---
paths:
  - "crates/sp-server/src/web_tls/**"
  - "crates/sp-core/src/web_tls*.rs"
  - "crates/sp-server/src/api/settings_tests_web_tls.rs"
  - "sp-ui/src/components/web_tls_fields.rs"
  - "e2e/settings-web-tls.spec.ts"
  - "e2e/web-tls-gate*.ts"
  - "e2e/post-deploy-web-tls.spec.ts"
  - "scripts/check_lan_dns.py"
  - "scripts/tests/test_check_lan_dns.py"
---

# The node's own HTTPS on :443 (#404)

Design: #404 comment 7866926014; since #427 (comment 8078139901) the certificate
is `wstack-https`'s, the part shared with fohmixer, iemmixer and smixer: a fault
in asking, renewing or storing goes to zbynekdrlik/wstack, never into a copy here.
SongPlayer serves the SAME router as `:8920` over TLS on `0.0.0.0:443`, with a
Let's Encrypt certificate wstack gets and renews (DNS-01 through the
Cloudflare DNS API). Why: a page on plain http is no secure context, so a
notebook could share its screen only through the Cloudflare tunnel.

## Invariants

- **`:8920` never depends on any of it.** It is bound first and served as ever
  (plain http, the emergency path and the tunnel's origin); nothing redirects
  to https. A taken port 443, a missing token, a refused order are a state on
  the status and a WARN, tried again.
- **Off with no name** (`web_tls_name` empty, the default): nothing is bound,
  no task does network I/O, no folder is made. A stored value that is no valid
  name counts as none (the name is also the store's folder name).
- **The port is shared** (#448, wstack#86): on songs-snv wall-songs serves its page on
  :443 too. wstack's `Shared` opens the port, or says our name to the program that has
  it, which then passes our visitors on before the handshake. Either may hold it, and
  the other takes it when that one ends. A program with an older wstack or none does not
  share: the status then says the port cannot be opened, tried again every 5 s.
- **Every connection passes the Dante guard**, also one that is passed on, in either
  direction (the process's one refused set; counted and named as its own listener:
  `Side::Https`, `dante_refusals.https`). `Shared`'s `allow` asks it by the addresses
  last read; the handshake's task asks again with `judge`, which reads them anew
  for an address that is not listed yet. A visitor of another program's page is asked
  for only by the addresses last read: that program has a guard of its own or none.
- **`keep` + `config` + `Shared` of wstack are used, never its `serve`:** that one
  has no Dante guard.
- **No child process may hold the port.** wstack listens with the standard library's
  sockets, which no child inherits (`a_running_child_process_does_not_keep_the_port_open`).
- **No secret in a log, an error or on the API.** The token's `Debug` is
  `Token(..)`; never print the files below `tls\`.

## Settings (per node; read live from the database every 5 s)

- `web_tls_name`: one lower-case host name under a zone, ≥ 3 labels, no scheme,
  port, path, wildcard or IP (`sp_core::web_tls::checked`, 400 else). A new one
  opens the port and asks for its certificate, a cleared one closes the port.
- `acme_cf_token`: secret (`SECRET_SETTINGS`, the two JS copies). Zone > DNS >
  Edit on the name's zone. The setting is its source; `mod.rs` `follow` puts a
  changed one into wstack's store (`tls/cloudflare-token.sealed`) or takes it
  away (`run` does with no name), then keeps the certificate anew behind the same open port, because
  wstack itself looks for a token only every 5 min.

## Parts (`crates/sp-server/src/web_tls/`)

- `mod.rs` `run`: follows the settings; one `Serving` (its port task + wstack's
  `Kept`) per name, stopped (open requests ≤ 2 s) before the next name starts.
  The port is opened at once, before there is a certificate (a taken port shows
  early; a handshake without a certificate is refused at once). A challenge record of an attempt the exit cut off stays at
  Cloudflare until wstack's next attempt removes it.
- `listener.rs` `TlsListener`: an `axum::serve::Listener`. Handshakes run in a
  `JoinSet` INSIDE the listener, so `accept` stays cancel safe and dropping it
  closes the socket at once; 10 s a handshake, 64 open at most, both
  counted from the whole ClientHello on (before it: wstack's 10 s, no bound on the number). ALPN is
  `http/1.1` only: a WebSocket is an HTTP/1.1 upgrade.
- `cert.rs`: the store (`<data dir>/tls/<name>/{certificate,account}.sealed`,
  on Windows sealed for the user SongPlayer runs as: another user or PC cannot
  read them), the one-time move of `certificate.pem` of 1.1 and older (when it can be the only good one and
  the disk does not give or take it yet, it is waited for: nothing is asked for in its place), and
  `Slot`, which hands each handshake to the present `Kept`.
- `state.rs`: joins the port's side with what wstack tells. An ended `keep` can
  still tell something, so each has a number and only the present one counts.
- wstack's own rules (renewal under 30 days, back-off 1 min to 6 h, a served
  certificate that could not be written) are in its source, `serve/keeper.rs`.

## Status

`GET /api/v1/status` `web_tls {name, state, listening, not_after, last_error}`,
the instant in Unix SECONDS; state `off` | `no_token` |
`waiting` | `serving` | `serving_renewal_failed` (`state.rs`). `waiting` with
`listening: false` and an error = the port. Nastavenia "Pripojenia" shows it as
one Slovak line (`sp_core::web_tls::line_sk`; the English `last_error` is its
tooltip). The share page names `web_tls.name` with a link
(`screen_share::insecure_sk`), never a fixed name.

## Tests

- Never a real call to Let's Encrypt or Cloudflare: `keep` asks for a certificate
  when a token is stored and the stored certificate is missing or due, so a test
  gives it a token only beside one that is good (`tests.rs`'s `keep` asserts it).
  The asking itself is tested in wstack.
- A `keep` that just began reads its certificate from the disk first, so a
  handshake right after another token can be refused for a few milliseconds
  (`tests.rs` `presented` waits for it).
- WHICH certificate is served is proven by a handshake with a client that
  trusts one CA only (`test_certs::handshake`), never by a flag.
- `tests.rs` runs the whole node with a real settings table; `Shared` takes no port 0,
  so `test_certs::free_addr` finds a free one on an IP of the test's own.
- `a_running_child_process_does_not_keep_the_port_open` can fail on the Windows
  job only (on Unix both binds are close-on-exec).

## On a box

1. The token first (PATCH `acme_cf_token`), then the name: with the order the
   other way round the state reads `no_token` for a few seconds, nothing worse.
   Expect the certificate after about a minute (20 s of it the fixed wait for
   the record to reach Cloudflare's name servers).
2. **The LAN's DNS entry of the name is a CNAME to a local-only name, never an
   A**: an A entry answers A locally and lets AAAA and HTTPS (type 65) go
   upstream, whose hints lead an iPhone into the tunnel.
   `python3 scripts/check_lan_dns.py --name <name> --resolver <LAN DNS>
   --expect <the PC's LAN address>` proves it; ci.yml's E2E job runs it against
   the box's own LAN DNS server whenever the status carries a name, expecting the
   status's `lan_ip` (any other private address, the Dante leg included, fails).
3. Gate: `e2e/post-deploy-web-tls.spec.ts` (SNV; verdict `web-tls-gate.ts`). No
   name → state `off` and nothing on :443; a name → state `serving` with no
   `last_error`, the
   certificate on the box's own :443 trusted, for the name, > 14 days left, and
   the status over https with `:8920`'s version. PP's subset does not run it yet.
4. A request that came straight from the LAN has no `cf-ray` header.

PP's node exchange reads SNV through `spsnv.newlevel.media` too, but from Poprad
it goes over the tunnel; its Access service token opens only `/api/v1/peer`
there (`peer-exchange.md`).
