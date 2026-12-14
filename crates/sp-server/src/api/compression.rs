//! #387: the API's JSON answers go out gzipped to a client that asks for it.
//!
//! On a 1 Mb/s link the dashboard's own 1 Hz polls (`/api/v1/ndi/health`
//! 28 KB and `/api/v1/program` 10 KB a read, ~350 kbit/s uncompressed) and
//! the ~570 kbit/s live preview did not fit: the preview's backlog grew past
//! 3 s and the player reconnected, holding the picture (measured A/B/A/B on
//! resolume-snv, #387). gzip takes those polls to ~50 kbit/s.
//!
//! Only `application/json` of at least [`MIN_BYTES`] is compressed: never a
//! video, a picture, a FLAC, a peer artifact or the app's own files, so no
//! CPU goes into media on the wall's PC. tower-http itself never compresses
//! a range or an answer that is already encoded, and a client that sends no
//! `Accept-Encoding` (the peer client) gets the plain body.

use axum::body::HttpBody;
use axum::http::{HeaderMap, Response, header};
use tower_http::compression::CompressionLayer;
use tower_http::compression::predicate::{Predicate, SizeAbove};

/// The smallest JSON body worth compressing (a tiny answer gains nothing).
pub const MIN_BYTES: u16 = 1024;

/// The media type compressed.
const JSON: &str = "application/json";

/// Whether the answer's `Content-Type` is JSON (its parameters, such as a
/// charset, ignored).
pub fn is_json(headers: &HeaderMap) -> bool {
    headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split(';').next())
        .is_some_and(|essence| essence.trim().eq_ignore_ascii_case(JSON))
}

/// Compress a JSON answer of at least [`MIN_BYTES`], nothing else.
// No `Default`: `CompressionLayer::default()` would then build this very
// layer, an equivalent `layer() -> Default::default()` mutant.
#[derive(Clone, Copy, Debug)]
pub struct JsonAnswers;

impl Predicate for JsonAnswers {
    fn should_compress<B>(&self, response: &Response<B>) -> bool
    where
        B: HttpBody,
    {
        is_json(response.headers()) && SizeAbove::new(MIN_BYTES).should_compress(response)
    }
}

/// The layer the API router wears: gzip for [`JsonAnswers`].
pub fn layer() -> CompressionLayer<JsonAnswers> {
    CompressionLayer::new().compress_when(JsonAnswers)
}

#[cfg(test)]
#[path = "compression_tests.rs"]
mod tests;
