//! #404: the HTTP client of the certificate: the Cloudflare DNS API
//! (`cloudflare.rs`) and the ACME CA (`acme.rs`, through instant-acme's
//! `HttpClient`). reqwest like every other outgoing call of SongPlayer (the
//! CA roots compiled in), so each exchange is bounded in time and in size,
//! the CA's included (instant-acme's own client has no time limit). A
//! redirect is an answer, never followed: a bearer token never travels on. An
//! error names the URL, never a token.

use std::error::Error as _;
use std::future::Future;
use std::pin::Pin;
use std::time::Duration;

use axum::body::{Body, Bytes};
use axum::http::{Method, Request, Response};
use instant_acme::{BodyWrapper, BytesResponse};

/// How long one exchange (the request and the whole answer) may take. The CA
/// signs a certificate inside one.
pub const TIMEOUT: Duration = Duration::from_secs(30);
/// The largest answer read (a chain or an API answer is a few kB): 1 MiB.
pub const MAX_BODY: usize = 1_048_576;

/// An answer: the status and the body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reply {
    pub status: u16,
    pub body: Bytes,
}

impl Reply {
    /// The first 200 characters of the body, for an error message.
    pub fn snippet(&self) -> String {
        String::from_utf8_lossy(&self.body)
            .chars()
            .take(200)
            .collect()
    }
}

/// `e` with every cause under it: reqwest's own text leaves the reason out.
fn with_causes(e: &reqwest::Error) -> String {
    let mut text = e.to_string();
    let mut cause = e.source();
    while let Some(inner) = cause {
        text.push_str(&format!(": {inner}"));
        cause = inner.source();
    }
    text
}

/// A client, cheap to clone.
#[derive(Clone)]
pub struct HttpClient {
    client: reqwest::Client,
}

impl HttpClient {
    /// HTTPS against the compiled-in roots; plain http only ever meets a
    /// test's double on the loopback (the two API addresses are constants).
    pub fn new() -> Self {
        Self::with_timeout(TIMEOUT)
    }

    /// The same client with another time limit (tests).
    pub fn with_timeout(timeout: Duration) -> Self {
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(timeout)
            .user_agent(format!("SongPlayer/{}", sp_core::config::VERSION))
            .build()
            .expect("the HTTP client builds from static options");
        Self { client }
    }

    /// One exchange; any status is an answer.
    async fn exchange(&self, request: reqwest::Request) -> Result<Response<Bytes>, String> {
        let mut answer = self
            .client
            .execute(request)
            .await
            .map_err(|e| with_causes(&e))?;
        let mut response = Response::builder()
            .status(answer.status())
            .body(())
            .map_err(|e| e.to_string())?;
        *response.headers_mut() = std::mem::take(answer.headers_mut());
        let mut body = Vec::new();
        while let Some(chunk) = answer.chunk().await.map_err(|e| with_causes(&e))? {
            if body.len() + chunk.len() > MAX_BODY {
                return Err(format!("an answer over {MAX_BODY} bytes"));
            }
            body.extend_from_slice(&chunk);
        }
        Ok(response.map(|()| Bytes::from(body)))
    }

    /// `method url` with a bearer token and, when given, a JSON body.
    pub async fn send<T: serde::Serialize + ?Sized>(
        &self,
        method: Method,
        url: &str,
        bearer: &str,
        json: Option<&T>,
    ) -> Result<Reply, String> {
        let mut request = self.client.request(method, url).bearer_auth(bearer);
        if let Some(value) = json {
            request = request.json(value);
        }
        let request = request.build().map_err(|e| with_causes(&e))?;
        let response = self.exchange(request).await?;
        Ok(Reply {
            status: response.status().as_u16(),
            body: response.into_body(),
        })
    }
}

/// An error text as the ACME client carries it.
fn other(text: String) -> instant_acme::Error {
    instant_acme::Error::Other(text.into())
}

impl instant_acme::HttpClient for HttpClient {
    fn request(
        &self,
        request: Request<BodyWrapper<Bytes>>,
    ) -> Pin<Box<dyn Future<Output = Result<BytesResponse, instant_acme::Error>> + Send>> {
        let http = self.clone();
        Box::pin(async move {
            let (parts, body) = request.into_parts();
            let body = axum::body::to_bytes(Body::new(body), MAX_BODY)
                .await
                .map_err(|e| other(e.to_string()))?;
            let request = reqwest::Request::try_from(Request::from_parts(parts, body))
                .map_err(|e| other(with_causes(&e)))?;
            let response = http.exchange(request).await.map_err(other)?;
            Ok(BytesResponse::from(response.map(Body::from)))
        })
    }
}

#[cfg(test)]
#[path = "http_tests.rs"]
mod tests;
