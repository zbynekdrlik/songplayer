//! #404: the node's https name and its Cloudflare token through the real
//! router: the name checked (400, nothing written), the token never shown,
//! the state on `GET /api/v1/status`.

use axum::body::Body;
use axum::http::{Request, StatusCode};
use sp_core::config::SECRET_MASK;
use sp_core::web_tls::{SETTING_ACME_CF_TOKEN, SETTING_WEB_TLS_NAME};
use tower::ServiceExt;

use super::tests::{body, get_all, patch, stored};
use crate::api::routes::tests::{app, test_state};

const TOKEN: &str = "example-acme-token-for-tests";

#[tokio::test]
async fn a_name_and_a_token_are_stored_and_the_token_is_never_shown() {
    let state = test_state().await;
    let sent = body(&[
        (SETTING_WEB_TLS_NAME, " sp.example.org "),
        (SETTING_ACME_CF_TOKEN, TOKEN),
    ]);
    let (status, text) = patch(&state, &sent).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{text}");
    let all = get_all(&state).await;
    assert_eq!(all[SETTING_WEB_TLS_NAME], "sp.example.org");
    assert!(all[SETTING_ACME_CF_TOKEN] == SECRET_MASK, "not masked");
    // The mask sent back keeps the token; a cleared name switches HTTPS off.
    let sent = body(&[
        (SETTING_WEB_TLS_NAME, ""),
        (SETTING_ACME_CF_TOKEN, SECRET_MASK),
    ]);
    assert_eq!(patch(&state, &sent).await.0, StatusCode::NO_CONTENT);
    let token = stored(&state.pool, SETTING_ACME_CF_TOKEN).await;
    assert!(token.as_deref() == Some(TOKEN), "the token is kept");
    let name = stored(&state.pool, SETTING_WEB_TLS_NAME).await;
    assert_eq!(name.as_deref(), Some(""));
}

#[tokio::test]
async fn a_bad_name_or_token_refuses_the_whole_patch_without_its_value() {
    let state = test_state().await;
    for bad in [
        "https://sp.example.org",
        "sp.example.org:443",
        "*.example.org",
    ] {
        let sent = body(&[(SETTING_WEB_TLS_NAME, bad), (SETTING_ACME_CF_TOKEN, TOKEN)]);
        let (status, text) = patch(&state, &sent).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{bad}");
        assert!(
            text.starts_with("web_tls_name must be one lower-case host name"),
            "{text}"
        );
    }
    let wrong = format!("{TOKEN} {TOKEN}");
    let sent = body(&[
        (SETTING_WEB_TLS_NAME, "sp.example.org"),
        (SETTING_ACME_CF_TOKEN, &wrong),
    ]);
    let (status, text) = patch(&state, &sent).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(!text.contains(TOKEN), "the refusal holds the value");
    assert_eq!(
        text,
        "acme_cf_token must be 20 to 256 letters, digits, _ or -"
    );
    for key in [SETTING_WEB_TLS_NAME, SETTING_ACME_CF_TOKEN] {
        assert!(
            stored(&state.pool, key).await.is_none(),
            "{key}: nothing written"
        );
    }
}

#[tokio::test]
async fn the_status_says_https_is_off_with_no_name() {
    let state = test_state().await;
    let request = Request::builder()
        .uri("/api/v1/status")
        .body(Body::empty())
        .unwrap();
    let answer = app(state).oneshot(request).await.unwrap();
    let bytes = axum::body::to_bytes(answer.into_body(), 1 << 20)
        .await
        .unwrap();
    let json: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(
        json["web_tls"],
        serde_json::json!({
            "name": null,
            "state": "off",
            "listening": false,
            "not_after": null,
            "last_error": null,
            "next_attempt": null,
        })
    );
}
