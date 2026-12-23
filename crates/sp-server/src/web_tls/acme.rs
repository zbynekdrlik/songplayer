//! #404: one attempt at a certificate of the node's name from an ACME CA:
//! Let's Encrypt by DNS-01 through the Cloudflare DNS API, in SongPlayer
//! itself (no other machine, no other process). Ported from fohmixer's
//! `acme.rs`; when an attempt is made is `keeper.rs`'s.
//!
//! An attempt orders a certificate, writes the challenge record, lets it
//! reach Cloudflare's name servers ([`PROPAGATION`]), answers the challenge
//! and fetches the certificate. The challenge record is removed whatever
//! came of it — also when the attempt is cut off at [`ATTEMPT_LIMIT`] or
//! stopped — and one an interrupted process left goes at the next attempt.
//!
//! The ACME account (its key) is `account.json` beside the certificate
//! (`cert.rs`), made at the first attempt. No text here holds a key or the
//! token.

use std::collections::BTreeSet;
use std::time::Duration;

use instant_acme::{
    Account, AccountCredentials, AuthorizationStatus, ChallengeType, Identifier, LetsEncrypt,
    NewAccount, NewOrder, Order, OrderStatus, RetryPolicy,
};
use serde::{Deserialize, Serialize};
use tokio::sync::watch;
use tracing::{info, warn};

use super::cert::{CertStore, Pem};
use super::cloudflare::Dns;
use super::http::HttpClient;

/// How long a written challenge record is given to reach every one of
/// Cloudflare's name servers.
pub const PROPAGATION: Duration = Duration::from_secs(20);
/// How long the CA's checks (the DNS record's, then the certificate's) are
/// each polled.
pub const CA_CHECK: Duration = Duration::from_secs(120);
/// The longest one attempt may take: far beyond a slow one that works (the
/// propagation, the two [`CA_CHECK`]s and a few exchanges of
/// `http::TIMEOUT`).
pub const ATTEMPT_LIMIT: Duration = Duration::from_secs(30 * 60);

/// Waits until the node's HTTPS is told to stop (or its owner is gone).
pub(super) async fn stopped(stop: &mut watch::Receiver<bool>) {
    let _ = stop.wait_for(|stop| *stop).await;
}

/// The account on disk: the directory it belongs to and its credentials.
#[derive(Serialize, Deserialize)]
struct StoredAccount {
    directory: String,
    credentials: AccountCredentials,
}

/// The stored account when it belongs to `directory`. A file that does not
/// parse is logged ([`parse_problem`]) and replaced by a new account.
fn stored_account(json: &str, directory: &str) -> Option<StoredAccount> {
    match serde_json::from_str::<StoredAccount>(json) {
        Ok(account) => (account.directory == directory).then_some(account),
        Err(e) => {
            let problem = parse_problem(&e);
            warn!("https: the stored ACME account does not parse ({problem}); making a new one");
            None
        }
    }
}

/// What is logged of a stored account that does not parse: the kind and
/// place of the error, never serde's text (it can quote a value: the key).
fn parse_problem(e: &serde_json::Error) -> String {
    format!(
        "{:?} error at line {} column {}",
        e.classify(),
        e.line(),
        e.column()
    )
}

/// The ACME client of one name.
pub struct Acme {
    pub name: String,
    pub store: CertStore,
    pub http: HttpClient,
    /// The CA's directory (Let's Encrypt; a double in the tests).
    pub directory: String,
    /// The Cloudflare API (`cloudflare::API`; a double in the tests).
    pub cloudflare_api: String,
    pub propagation: Duration,
    /// How long the CA's checks are polled.
    pub retry: RetryPolicy,
    /// Where an attempt is cut off.
    pub attempt_limit: Duration,
}

impl Acme {
    /// The client of `name` with Let's Encrypt and the real Cloudflare API.
    pub fn new(name: &str, store: CertStore, http: HttpClient) -> Self {
        Self {
            name: name.to_string(),
            store,
            http,
            directory: LetsEncrypt::Production.url().to_string(),
            cloudflare_api: super::cloudflare::API.to_string(),
            propagation: PROPAGATION,
            retry: RetryPolicy::new().timeout(CA_CHECK),
            attempt_limit: ATTEMPT_LIMIT,
        }
    }

    /// The account: the stored one of this directory, else a new one (stored
    /// at once).
    async fn account(&self) -> Result<Account, String> {
        let path = self.store.account_path();
        let stored = self
            .store
            .account()
            .await
            .map_err(|e| format!("reading the ACME account {}: {e}", path.display()))?
            .and_then(|json| stored_account(&json, &self.directory));
        let builder = Account::builder_with_http(Box::new(self.http.clone()));
        if let Some(account) = stored {
            return builder
                .from_credentials(account.credentials)
                .await
                .map_err(|e| format!("the ACME account: {e}"));
        }
        let new = NewAccount {
            contact: &[],
            terms_of_service_agreed: true,
            only_return_existing: false,
        };
        let (account, credentials) = builder
            .create(&new, self.directory.clone(), None)
            .await
            .map_err(|e| format!("creating the ACME account: {e}"))?;
        let record = StoredAccount {
            directory: self.directory.clone(),
            credentials,
        };
        let json = serde_json::to_vec(&record).map_err(|e| format!("the ACME account: {e}"))?;
        self.store
            .save_account(json)
            .await
            .map_err(|e| format!("storing the ACME account {}: {e}", path.display()))?;
        info!(directory = %self.directory, "https: created an ACME account");
        Ok(account)
    }

    /// Writes the DNS-01 record of every pending authorization and answers
    /// its challenge; the record ids go to `made` as they are written.
    async fn authorize(
        &self,
        order: &mut Order,
        dns: &Dns<'_>,
        zone: &str,
        made: &mut Vec<String>,
    ) -> Result<(), String> {
        let mut authorizations = order.authorizations();
        while let Some(next) = authorizations.next().await {
            let mut authz = next.map_err(|e| format!("ACME authorization: {e}"))?;
            match authz.status {
                AuthorizationStatus::Pending => {}
                AuthorizationStatus::Valid => continue,
                other => return Err(format!("ACME authorization is {other:?}")),
            }
            let mut challenge = authz
                .challenge(ChallengeType::Dns01)
                .ok_or("the CA offers no DNS-01 challenge")?;
            let fqdn = challenge_name(&challenge.identifier().to_string());
            let value = challenge.key_authorization().dns_value();
            made.push(dns.add_txt(zone, &fqdn, &value).await?);
            tokio::time::sleep(self.propagation).await;
            challenge
                .set_ready()
                .await
                .map_err(|e| format!("ACME challenge: {e}"))?;
        }
        let status = order
            .poll_ready(&self.retry)
            .await
            .map_err(|e| format!("ACME check of the DNS record: {e}"))?;
        if status == OrderStatus::Ready {
            Ok(())
        } else {
            let why = refusal(order).await;
            Err(format!("the CA did not accept the DNS record: {why}"))
        }
    }

    /// The order from its start to the checked certificate.
    async fn order(
        &self,
        dns: &Dns<'_>,
        zone: &str,
        made: &mut Vec<String>,
    ) -> Result<Pem, String> {
        let account = self.account().await?;
        let mut order = account
            .new_order(&NewOrder::new(&[Identifier::Dns(self.name.clone())]))
            .await
            .map_err(|e| format!("ACME order: {e}"))?;
        self.authorize(&mut order, dns, zone, made).await?;
        let key = order
            .finalize()
            .await
            .map_err(|e| format!("ACME finalize: {e}"))?;
        let chain = order
            .poll_certificate(&self.retry)
            .await
            .map_err(|e| format!("ACME certificate: {e}"))?;
        super::cert::checked(format!("{chain}\n{key}"), &self.name)
    }

    /// Removes the challenge records of an ended attempt: the ones it wrote
    /// (`made`), and any other of this client's (one whose id an attempt cut
    /// off in the middle never learnt). One that stays is a WARN and goes at
    /// the next attempt.
    async fn clean_up(&self, dns: &Dns<'_>, zone: &str, made: Vec<String>) {
        let fqdn = challenge_name(&self.name);
        let mut ids: BTreeSet<String> = made.into_iter().collect();
        match dns.txt_records(zone, &fqdn).await {
            Ok(listed) => ids.extend(listed),
            Err(why) => warn!("https: the challenge records cannot be listed: {why}"),
        }
        for id in ids {
            if let Err(why) = dns.delete(zone, &id).await {
                warn!(record = %id, "https: a challenge record stays: {why}");
            }
        }
    }

    /// One attempt: a new certificate for the name, checked.
    pub async fn issue(
        &self,
        token: &str,
        stop: &mut watch::Receiver<bool>,
    ) -> Result<Pem, String> {
        let dns = Dns::new(&self.http, &self.cloudflare_api, token);
        let zone = dns.zone_id(&self.name).await?;
        // A record an interrupted process left behind.
        for id in dns.txt_records(&zone, &challenge_name(&self.name)).await? {
            dns.delete(&zone, &id).await?;
        }
        let mut made = Vec::new();
        let outcome = tokio::select! {
            done = tokio::time::timeout(self.attempt_limit, self.order(&dns, &zone, &mut made)) => {
                done.unwrap_or_else(|_| {
                    Err(format!("the attempt did not end within {:?}", self.attempt_limit))
                })
            }
            () = stopped(stop) => Err("the attempt was stopped".to_string()),
        };
        self.clean_up(&dns, &zone, made).await;
        outcome
    }
}

/// Why the CA found `order` invalid, in its own words. Let's Encrypt answers
/// a challenge at once and looks at the DNS record afterwards, so the reason
/// is on neither that answer nor the order: it is each failed challenge's
/// error in the order's authorizations, read again here (polling the order
/// dropped their earlier state).
async fn refusal(order: &mut Order) -> String {
    let mut reasons = Vec::new();
    let mut authorizations = order.authorizations();
    while let Some(next) = authorizations.next().await {
        match next {
            Ok(authz) => {
                let errors = authz.challenges.iter().filter_map(|c| c.error.as_ref());
                reasons.extend(errors.map(ToString::to_string));
            }
            Err(e) => reasons.push(format!("its reason cannot be read: {e}")),
        }
    }
    if reasons.is_empty() {
        return "the order is invalid, with no reason given".to_string();
    }
    reasons.join("; ")
}

/// Where the DNS-01 record of `name` goes.
fn challenge_name(name: &str) -> String {
    format!("_acme-challenge.{name}")
}

#[cfg(test)]
#[path = "acme_double.rs"]
pub(crate) mod double;

#[cfg(test)]
#[path = "acme_tests.rs"]
pub(crate) mod tests;
