//! #387: the API's JSON answers are gzipped for a client that asks, and only
//! they are.

use super::{JsonAnswers, MIN_BYTES, is_json};
use axum::body::Body;
use axum::http::{HeaderMap, HeaderValue, Request, Response, StatusCode, header};
use std::io::Read;
use tower::ServiceExt;
use tower_http::compression::predicate::Predicate;

fn answer(content_type: Option<&str>, bytes: usize) -> Response<String> {
    let mut b = Response::builder();
    if let Some(ct) = content_type {
        b = b.header(header::CONTENT_TYPE, ct);
    }
    b.body("x".repeat(bytes)).unwrap()
}

fn headers(content_type: &str) -> HeaderMap {
    let mut h = HeaderMap::new();
    h.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_str(content_type).unwrap(),
    );
    h
}

#[test]
fn json_is_read_from_the_content_type_essence() {
    assert!(is_json(&headers("application/json")));
    assert!(is_json(&headers("application/json; charset=utf-8")));
    assert!(is_json(&headers("Application/JSON")));
    assert!(!is_json(&headers("image/jpeg")));
    assert!(!is_json(&headers("text/plain; charset=utf-8")));
    assert!(!is_json(&headers("application/jsonp")));
    assert!(!is_json(&HeaderMap::new()));
}

#[test]
fn a_json_answer_of_at_least_the_minimum_is_compressed() {
    let min = usize::from(MIN_BYTES);
    assert_eq!(MIN_BYTES, 1024);
    assert!(JsonAnswers.should_compress(&answer(Some("application/json"), min)));
    assert!(JsonAnswers.should_compress(&answer(Some("application/json"), 28_347)));
    assert!(JsonAnswers.should_compress(&answer(Some("application/json; charset=utf-8"), min)));
    assert!(!JsonAnswers.should_compress(&answer(Some("application/json"), min - 1)));
}

#[test]
fn media_pictures_files_and_untyped_answers_are_never_compressed() {
    for ct in [
        "video/mp4",
        "audio/flac",
        "image/jpeg",
        "application/octet-stream",
        "application/wasm",
        "text/html",
    ] {
        assert!(
            !JsonAnswers.should_compress(&answer(Some(ct), 1 << 20)),
            "{ct}"
        );
    }
    assert!(!JsonAnswers.should_compress(&answer(None, 1 << 20)));
}

async fn get_status(gzip: bool) -> (StatusCode, Option<String>, Vec<u8>) {
    let state = crate::api::routes::tests::test_state().await;
    let app = crate::api::router(state, None);
    let mut req = Request::builder().uri("/api/v1/status");
    if gzip {
        req = req.header(header::ACCEPT_ENCODING, "gzip");
    }
    let resp = app.oneshot(req.body(Body::empty()).unwrap()).await.unwrap();
    let status = resp.status();
    let encoding = resp
        .headers()
        .get(header::CONTENT_ENCODING)
        .map(|v| v.to_str().unwrap().to_string());
    let body = axum::body::to_bytes(resp.into_body(), usize::MAX)
        .await
        .unwrap()
        .to_vec();
    (status, encoding, body)
}

#[tokio::test]
async fn the_router_gzips_a_json_answer_for_a_client_that_asks() {
    let (status, encoding, plain) = get_status(false).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(encoding, None, "no Accept-Encoding = the plain body");
    assert!(
        plain.len() >= usize::from(MIN_BYTES),
        "the status answer must be big enough to be compressed: {} bytes",
        plain.len()
    );

    let (status, encoding, packed) = get_status(true).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(encoding.as_deref(), Some("gzip"));
    let mut unpacked = Vec::new();
    flate2::read::GzDecoder::new(packed.as_slice())
        .read_to_end(&mut unpacked)
        .unwrap();
    let a: serde_json::Value = serde_json::from_slice(&plain).unwrap();
    let b: serde_json::Value = serde_json::from_slice(&unpacked).unwrap();
    // The status carries clocks; compare its shape, not its times.
    let keys = |v: &serde_json::Value| {
        let mut k: Vec<String> = v.as_object().unwrap().keys().cloned().collect();
        k.sort();
        k
    };
    assert_eq!(keys(&a), keys(&b));
    assert!(
        packed.len() < plain.len(),
        "{} !< {}",
        packed.len(),
        plain.len()
    );
}
