//! #321: the A/B route's refusals and the task model
//! settings' PATCH, through the real router.

use axum::body::Body;
use axum::http::{Request, StatusCode};
use serde_json::Value;
use tower::ServiceExt;

use crate::AppState;
use crate::api::routes::tests::{app, test_state};
use crate::db::models::{get_setting, set_setting};

async fn send(state: AppState, m: &str, uri: &str, body: &str) -> (StatusCode, String) {
    let req = Request::builder()
        .method(m)
        .uri(uri)
        .header("content-type", "application/json")
        .body(Body::from(body.to_string()))
        .unwrap();
    let resp = app(state).oneshot(req).await.unwrap();
    let status = resp.status();
    let bytes = axum::body::to_bytes(resp.into_body(), 64 * 1024)
        .await
        .unwrap();
    (status, String::from_utf8(bytes.to_vec()).unwrap())
}

#[tokio::test]
async fn the_ab_route_refuses_a_bad_body_and_paid_ai_off() {
    let state = test_state().await;
    let (status, text) = send(
        state.clone(),
        "POST",
        "/api/v1/ai/translate-ab",
        r#"{"youtube_ids":["nope"]}"#,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{text}");
    assert!(text.contains("not a YouTube id"), "{text}");
    set_setting(&state.pool, "paid_ai_enabled", "false")
        .await
        .unwrap();
    let (status, text) = send(
        state,
        "POST",
        "/api/v1/ai/translate-ab",
        r#"{"youtube_ids":["abcdefghijk"]}"#,
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{text}");
    assert!(text.contains("paid AI is off"), "{text}");
}

#[tokio::test]
async fn the_ab_status_route_answers_a_state() {
    let (status, text) = send(test_state().await, "GET", "/api/v1/ai/translate-ab", "").await;
    assert_eq!(status, StatusCode::OK);
    let v: Value = serde_json::from_str(&text).unwrap();
    assert!(v["state"].is_string(), "{v}");
}

/// A task's model is stored trimmed through the settings PATCH.
#[tokio::test]
async fn a_tasks_model_is_stored_trimmed() {
    let state = test_state().await;
    let (status, _) = send(
        state.clone(),
        "PATCH",
        "/api/v1/settings",
        r#"{"ai_model_translate":" google/gemini-4-carbon "}"#,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert_eq!(
        get_setting(&state.pool, "ai_model_translate")
            .await
            .unwrap()
            .as_deref(),
        Some("google/gemini-4-carbon")
    );
}
