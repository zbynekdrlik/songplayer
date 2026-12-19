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

Design: #404 comment 7866926014. Ported from fohmixer (`acme.rs`,
`cloudflare.rs`, `tls.rs`, its `remote-access.md`), the house reference.
SongPlayer serves the SAME router as `:8920` over TLS on `0.0.0.0:443`, with a
Let's Encrypt certificate it gets and renews itself (DNS-01 through the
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
- **Every connection passes the Dante guard** (`GuardedListener` under the TLS
  listener, the process's one refused set; counted in `dante_refusals.http`).
- **A failed renewal never costs the served certificate.** It is swapped only
  after a new one was checked (it parses, goes with its key, covers the name).
- **No secret in a log, an error or on the API:** the Cloudflare client takes
  the token out of any text the far end quotes back (`Dns::safe`), an account
  file that does not parse is named by position only (serde quotes values),
  `Pem`'s `Debug` has no key.

## Settings (per node; read live from the database every 5 s)

- `web_tls_name`: one lower-case host name under a zone, ≥ 3 labels, no scheme,
  port, path, wildcard or IP (`sp_core::web_tls::checked`, 400 else). A new one
  opens the port and asks for its certificate, a cleared one closes the port.
- `acme_cf_token`: secret (`SECRET_SETTINGS`, the two JS copies). Zone > DNS >
  Edit on the name's zone. A changed one is used at once (the keeper wakes) and
  starts the back-off over.

## Parts (`crates/sp-server/src/web_tls/`)

- `mod.rs` `run`: follows the settings; one `Serving` (its port task + its
  keeper task) per name, stopped (≤ 10 s each) before the next name starts. The
  port is opened at once, before there is a certificate (a taken port shows
  early; a handshake without a certificate is refused at once), tried again
  every minute.
- `listener.rs` `TlsListener`: an `axum::serve::Listener`. Handshakes run in a
  `JoinSet` INSIDE the listener, so `accept` stays cancel safe and dropping it
  closes the socket at once; 10 s a handshake, 64 open at most. ALPN is
  `http/1.1` only: a WebSocket is an HTTP/1.1 upgrade.
- `cert.rs`: `<data dir>/tls/<name>/{cert.pem, key.pem, account.json}`, each
  replaced whole, 0600 on Unix, on the box guarded as the database beside them
  (which holds every other secret). `ServedCert` is the rustls resolver: one
  certificate for any SNI, swapped in place.
- `acme.rs` `Acme::issue`: ONE attempt. The challenge record goes whatever came
  of it: also when the attempt is cut off (30 min) or stopped (a cleared name),
  because the clean-up runs OUTSIDE the cut-off future; a record a killed
  process left goes at the next attempt. Only records with our comment
  (`TXT_COMMENT`) are touched.
- `keeper.rs`: a new certificate at < 30 days left, looked at every 12 h; after
  a failure 1 min doubling to 6 h; no token 5 min. One that cannot be stored is
  served all the same, with the reason in `last_error` (asking again would only
  meet Let's Encrypt's 5-a-week duplicate limit).
- `http.rs`: reqwest for both APIs (30 s and 1 MiB an exchange, redirects never
  followed), handed to instant-acme as its `HttpClient`: that crate's own client
  (feature `hyper-rustls`) has no time limit and would bring a second verifier
  stack. Keep its default features off: they pull in aws-lc.

## Status

`GET /api/v1/status` `web_tls {name, state, listening, not_after, last_error,
next_attempt}`, both instants Unix SECONDS; state `off` | `no_token` |
`waiting` | `serving` | `serving_renewal_failed` (`state.rs`). `waiting` with
`listening: false` and an error = the port. Nastavenia "Pripojenia" shows it as
one Slovak line (`sp_core::web_tls::line_sk`; the English `last_error` is its
tooltip). The share page names `web_tls.name` with a link
(`screen_share::insecure_sk`), never a fixed name.

## Tests

- Never a real call to Let's Encrypt or Cloudflare: `acme_double.rs` (checks the
  JWS, the nonce and the TXT record as a CA does, signs with a test CA;
  `refuse_challenges`, `rate_limited`, `hang_at`) and `cloudflare_double.rs`.
- WHICH certificate is served is proven by a handshake with a client that
  trusts one CA only (`test_certs::handshake`), never by a flag.
- `tests.rs` runs the whole node on port 0 with a real settings table.

## On a box

1. The token first (PATCH `acme_cf_token`), then the name: with the order the
   other way round the state reads `no_token` for a few seconds, nothing worse.
   Expect the certificate after about a minute (20 s of it the fixed wait for
   the record to reach Cloudflare's name servers).
2. **The LAN's DNS entry of the name is a CNAME to a local-only name, never an
   A**: an A entry answers A locally and lets AAAA and HTTPS (type 65) go
   upstream, whose hints lead an iPhone into the tunnel.
   `python3 scripts/check_lan_dns.py --name <name> --resolver <LAN DNS>` proves
   it; ci.yml's E2E job runs it against the box's own LAN DNS server whenever the
   status carries a name.
3. Gate: `e2e/post-deploy-web-tls.spec.ts` (SNV; verdict `web-tls-gate.ts`). No
   name → state `off` and nothing on :443; a name → state `serving`, the
   certificate on the box's own :443 trusted, for the name, > 14 days left, and
   the status over https with `:8920`'s version. PP's subset does not run it yet.
4. A request that came straight from the LAN has no `cf-ray` header.

`sp.newlevel.media` is NOT this: PP's node exchange reads SNV through it, its
Access service token is bound to that name (`peer-exchange.md`).
