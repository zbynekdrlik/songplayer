/**
 * #404: the node's own HTTPS on :443 — the post-deploy gate's pure verdict
 * (unit-tested in the mock suite by `web-tls-gate.spec.ts`, run on the box by
 * `post-deploy-web-tls.spec.ts`).
 *
 * The box's own `web_tls_name` decides what must hold:
 *
 * - **empty:** HTTPS is off — `web_tls.state` is `off` and nothing accepts on
 *   :443 (nothing may be bound while no name is set);
 * - **set:** `web_tls.state` is `serving` for that very name with no
 *   `last_error` (a certificate that could not be stored is served, but the
 *   next start has none), the certificate
 *   presented on the box's :443 is one a browser trusts, covers the name, is
 *   in its validity and has more than `MIN_DAYS_LEFT` days left (SongPlayer
 *   renews at 30: fewer means its renewal has been failing for two weeks),
 *   and `GET /api/v1/status` over https answers with the version `:8920`
 *   answers with.
 */

/** `web_tls` of `GET /api/v1/status` (`sp_core::web_tls::WebTlsStatus`). */
export interface WebTlsStatus {
  name: string | null;
  state: string;
  listening: boolean;
  /** Unix seconds. */
  not_after: number | null;
  last_error: string | null;
  next_attempt: number | null;
}

/** What the box's :443 presented for the name. */
export interface PresentedCert {
  /** Its DNS names. */
  names: string[];
  /** Its validity, Unix milliseconds. */
  validFromMs: number;
  validToMs: number;
  /** `null` = the chain is trusted and names the host, else why not. */
  untrusted: string | null;
}

/** One read of everything the verdict needs. */
export interface WebTlsRead {
  /** `web_tls_name` as stored, trimmed; `null` = the settings did not answer. */
  configured: string | null;
  /** `version` and `web_tls` of `:8920`'s status; `null` = no answer. */
  status: { version: string; web_tls?: WebTlsStatus | null } | null;
  /** Whether anything accepts a connection on :443. */
  accepts: boolean;
  /** With a name set: the certificate presented, or why there is none. */
  cert: PresentedCert | { error: string } | null;
  /** With a name set: the `version` of the status over https, or why none. */
  https: { version: string } | { error: string } | null;
}

/** How long the gate waits for HTTPS after a deploy's restart. */
export const WEB_TLS_WAIT_MS = 90_000;
/** The poll's step. */
export const WEB_TLS_POLL_MS = 3_000;
/** The certificate must have more than this left. */
export const MIN_DAYS_LEFT = 14;

const DAY_MS = 86_400_000;

/** Days left, one decimal. */
function daysLeft(cert: PresentedCert, nowMs: number): number {
  return Math.round(((cert.validToMs - nowMs) / DAY_MS) * 10) / 10;
}

function certFailures(name: string, cert: WebTlsRead["cert"], nowMs: number): string[] {
  if (cert === null) return [`no certificate was read from :443 for ${name}`];
  if ("error" in cert) return [`no TLS handshake on :443 for ${name}: ${cert.error}`];
  const failures: string[] = [];
  if (!cert.names.some((n) => n.toLowerCase() === name)) {
    failures.push(`the certificate on :443 names [${cert.names.join(", ")}], not ${name}`);
  }
  if (cert.untrusted !== null) {
    failures.push(`the certificate on :443 is not trusted: ${cert.untrusted}`);
  }
  if (cert.validFromMs > nowMs) failures.push("the certificate on :443 is not valid yet");
  const left = daysLeft(cert, nowMs);
  if (cert.validToMs <= nowMs) {
    failures.push(`the certificate on :443 expired ${-left} days ago`);
  } else if (cert.validToMs - nowMs <= MIN_DAYS_LEFT * DAY_MS) {
    failures.push(
      `the certificate on :443 has ${left} days left, it must have more than ${MIN_DAYS_LEFT}`,
    );
  }
  return failures;
}

/** The gate's failures (none = it passes). */
export function webTlsFailures(read: WebTlsRead, nowMs: number): string[] {
  if (read.configured === null) return ["GET /api/v1/settings did not answer"];
  if (read.status === null) return ["GET /api/v1/status did not answer"];
  const shown = read.status.web_tls;
  if (!shown) return ["GET /api/v1/status carries no web_tls"];
  const failures: string[] = [];
  if (read.configured === "") {
    if (shown.state !== "off") {
      failures.push(`web_tls_name is empty, but web_tls.state is ${shown.state}`);
    }
    if (shown.listening) failures.push("web_tls_name is empty, but web_tls.listening is true");
    if (read.accepts) failures.push("web_tls_name is empty, but something accepts on :443");
    return failures;
  }
  const name = read.configured;
  if (shown.name !== name) failures.push(`web_tls.name is ${shown.name}, not ${name}`);
  if (shown.state !== "serving") {
    failures.push(
      `web_tls.state is ${shown.state}, not serving` +
        (shown.last_error ? `: ${shown.last_error}` : ""),
    );
  }
  if (shown.state === "serving" && shown.last_error) {
    failures.push(`web_tls is serving, but reports: ${shown.last_error}`);
  }
  if (!read.accepts) return [...failures, "nothing accepts on :443"];
  failures.push(...certFailures(name, read.cert, nowMs));
  if (read.https === null) {
    failures.push("the status was not read over https");
  } else if ("error" in read.https) {
    failures.push(`GET https://${name}/api/v1/status: ${read.https.error}`);
  } else if (read.https.version !== read.status.version) {
    failures.push(
      `https answers with version ${read.https.version}, :8920 with ${read.status.version}`,
    );
  }
  return failures;
}

/** One line for the run's log. */
export function webTlsSummary(read: WebTlsRead, nowMs: number): string {
  const shown = read.status?.web_tls;
  const cert =
    read.cert && !("error" in read.cert)
      ? `, certificate [${read.cert.names.join(", ")}] ${daysLeft(read.cert, nowMs)} days left`
      : "";
  return (
    `name ${read.configured ? read.configured : "(none)"}, state ${shown?.state ?? "?"}, ` +
    `:443 ${read.accepts ? "accepts" : "closed"}${cert}`
  );
}

/**
 * Polls `read` until the verdict has no failure or `waitMs` has passed on
 * `now`, and returns the read it ended on (the one judged).
 */
export async function pollWebTls(
  read: () => Promise<WebTlsRead>,
  waitMs: number,
  sleep: (ms: number) => Promise<void>,
  stepMs: number = WEB_TLS_POLL_MS,
  now: () => number = Date.now,
): Promise<WebTlsRead> {
  const end = now() + waitMs;
  let last = await read();
  while (webTlsFailures(last, now()).length > 0 && now() < end) {
    await sleep(stepMs);
    last = await read();
  }
  return last;
}
