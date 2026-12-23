//! #404: the Cloudflare DNS API calls of the certificate's DNS-01 challenge:
//! find the zone of the node's name, list, add and delete the TXT records at
//! `_acme-challenge.<name>`. The token (`acme_cf_token`) needs Zone > DNS >
//! Edit on that zone only. The base URL is [`API`]; the tests point it at a
//! local double. Ported from fohmixer's `cloudflare.rs`, with the answers
//! read into typed structs (`rust-workspace.md`: foreign input never into
//! `serde_json::Value`).

use axum::http::Method;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use super::http::HttpClient;

/// The Cloudflare API.
pub const API: &str = "https://api.cloudflare.com/client/v4";
/// The TTL of a challenge record (seconds; Cloudflare's minimum).
pub const TXT_TTL: u32 = 60;
/// The comment of a challenge record: what tells this client's own records
/// from another ACME client's.
pub const TXT_COMMENT: &str = "SongPlayer ACME DNS-01 (removed after the check)";

/// The zones a name may belong to, longest first, down to two labels
/// (`a.b.example.org` → `a.b.example.org`, `b.example.org`, `example.org`).
pub fn zone_candidates(name: &str) -> Vec<String> {
    let labels: Vec<&str> = name.split('.').collect();
    (0..labels.len().saturating_sub(1))
        .map(|skip| labels[skip..].join("."))
        .collect()
}

/// Cloudflare's answer envelope of a call that worked.
#[derive(Deserialize)]
#[serde(bound = "T: DeserializeOwned")]
struct Answer<T> {
    #[serde(default)]
    success: bool,
    #[serde(default)]
    result: Option<T>,
}

/// The same envelope of a refused one (its `result` may be anything).
#[derive(Deserialize)]
struct Refusal {
    #[serde(default)]
    errors: Option<Vec<ApiError>>,
}

#[derive(Deserialize)]
struct ApiError {
    #[serde(default)]
    message: String,
}

#[derive(Deserialize)]
struct Zone {
    id: String,
}

#[derive(Deserialize)]
struct TxtRecord {
    id: String,
    #[serde(default)]
    comment: Option<String>,
}

/// A created (or deleted) record: all that is needed is its id.
#[derive(Deserialize)]
struct Created {
    #[serde(default)]
    id: Option<String>,
}

#[derive(Serialize)]
struct NewTxt<'a> {
    #[serde(rename = "type")]
    kind: &'static str,
    name: &'a str,
    content: &'a str,
    ttl: u32,
    comment: &'static str,
}

/// One API client for one token.
pub struct Dns<'a> {
    http: &'a HttpClient,
    base: &'a str,
    token: &'a str,
}

impl<'a> Dns<'a> {
    /// The API at `base` (normally [`API`]) with `token`.
    pub fn new(http: &'a HttpClient, base: &'a str, token: &'a str) -> Self {
        Self { http, base, token }
    }

    /// `text` without the token, whatever the far end put into its answer.
    fn safe(&self, text: &str) -> String {
        text.replace(self.token, "***")
    }

    /// One call: its `result`, or an error with the HTTP status and
    /// Cloudflare's first error message (never the token).
    async fn call<T: DeserializeOwned>(
        &self,
        method: Method,
        path: &str,
        body: Option<&NewTxt<'_>>,
    ) -> Result<T, String> {
        let what = format!("Cloudflare {method} {path}");
        let url = format!("{}{path}", self.base);
        let reply = self
            .http
            .send(method, &url, self.token, body)
            .await
            .map_err(|e| self.safe(&format!("{what}: {e}")))?;
        if (200..300).contains(&reply.status)
            && let Ok(Answer {
                success: true,
                result: Some(result),
            }) = serde_json::from_slice::<Answer<T>>(&reply.body)
        {
            return Ok(result);
        }
        let message = serde_json::from_slice::<Refusal>(&reply.body)
            .ok()
            .and_then(|refusal| refusal.errors?.into_iter().next())
            .map_or_else(|| reply.snippet(), |error| error.message);
        Err(self.safe(&format!("{what}: HTTP {}: {message}", reply.status)))
    }

    /// The id of the zone `name` belongs to (the longest zone this token sees).
    pub async fn zone_id(&self, name: &str) -> Result<String, String> {
        for candidate in zone_candidates(name) {
            let zones: Vec<Zone> = self
                .call(Method::GET, &format!("/zones?name={candidate}"), None)
                .await?;
            if let Some(zone) = zones.into_iter().next() {
                return Ok(zone.id);
            }
        }
        Err(format!(
            "no Cloudflare zone for {name}: the token must see its zone (Zone > DNS > Edit)"
        ))
    }

    /// The ids of this client's TXT records at `fqdn` (their comment is
    /// [`TXT_COMMENT`]; a record another client made is never touched).
    pub async fn txt_records(&self, zone: &str, fqdn: &str) -> Result<Vec<String>, String> {
        let path = format!("/zones/{zone}/dns_records?type=TXT&name={fqdn}");
        let records: Vec<TxtRecord> = self.call(Method::GET, &path, None).await?;
        Ok(records
            .into_iter()
            .filter(|r| r.comment.as_deref() == Some(TXT_COMMENT))
            .map(|r| r.id)
            .collect())
    }

    /// Adds the TXT record `fqdn` = `content`: its id.
    pub async fn add_txt(&self, zone: &str, fqdn: &str, content: &str) -> Result<String, String> {
        let record = NewTxt {
            kind: "TXT",
            name: fqdn,
            content,
            ttl: TXT_TTL,
            comment: TXT_COMMENT,
        };
        let path = format!("/zones/{zone}/dns_records");
        let created: Created = self.call(Method::POST, &path, Some(&record)).await?;
        created
            .id
            .ok_or_else(|| "Cloudflare created a TXT record without an id".to_string())
    }

    /// Deletes the record `id`.
    pub async fn delete(&self, zone: &str, id: &str) -> Result<(), String> {
        let path = format!("/zones/{zone}/dns_records/{id}");
        self.call::<Created>(Method::DELETE, &path, None)
            .await
            .map(|_| ())
    }
}

#[cfg(test)]
#[path = "cloudflare_double.rs"]
pub(crate) mod double;

#[cfg(test)]
#[path = "cloudflare_tests.rs"]
mod tests;
