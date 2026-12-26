//! #415: the loaded pages over the API. The routes go through the real
//! router; what a server that can show pages answers is asked of the
//! handlers, because this one cannot yet.

use axum::body::Body;
use axum::http::Request;
use serde_json::{Value, json};
use sp_core::web_page::WebPage;
use tower::ServiceExt;

use super::*;
use crate::api::routes::tests::test_state;
use crate::presentation::store;

async fn answer(r: Response) -> (StatusCode, String) {
    let status = r.status();
    let body = axum::body::to_bytes(r.into_body(), 1 << 20).await.unwrap();
    (status, String::from_utf8(body.to_vec()).unwrap())
}

async fn call(state: &AppState, method: &str, uri: &str, body: &str) -> (StatusCode, String) {
    let request = Request::builder()
        .method(method)
        .uri(uri)
        .body(Body::from(body.to_string()))
        .unwrap();
    let app = crate::api::router(state.clone(), None);
    answer(app.oneshot(request).await.unwrap()).await
}

/// A presentation with `n` pages that are kept loaded: its id, their items.
async fn pages(state: &AppState, n: i64) -> (i64, Vec<i64>) {
    let id = store::create(&state.pool, "a").await.unwrap();
    let mut items = Vec::new();
    for i in 0..n {
        let page = WebPage {
            url: format!("https://p{i}.sk/?password=x"),
            keep_loaded: true,
            ..WebPage::default()
        };
        let added = store::add_web_page(&state.pool, id, "t", &page, i).await;
        items.push(added.unwrap().0);
    }
    (id, items)
}

async fn status_of(state: &AppState) -> Value {
    let (code, body) = call(state, "GET", "/api/v1/web-pages", "").await;
    assert_eq!(code, StatusCode::OK);
    assert!(!body.contains("password"), "no address: {body}");
    serde_json::from_str(&body).unwrap()
}

#[tokio::test]
async fn while_no_page_can_be_shown_nothing_is_loaded() {
    let state = test_state().await;
    let (id, items) = pages(&state, 1).await;
    let at = format!("/api/v1/presentations/{id}/items/{}/web-page", items[0]);
    let refused = (StatusCode::CONFLICT, NO_HOST_SK.to_string());
    let open = call(&state, "POST", &format!("{at}/open"), "").await;
    assert_eq!(open, refused);
    let back = r#"{"type":"back"}"#;
    let input = call(&state, "POST", &format!("{at}/input"), back).await;
    assert_eq!(input, refused);
    let none = format!("/api/v1/presentations/{}/items/{}", id + 1, items[0]);
    let none = call(&state, "POST", &format!("{none}/web-page/open"), "").await;
    assert_eq!(none.0, StatusCode::NOT_FOUND);
    let expected = json!({
        "available": false,
        "limit": 3,
        "host": {"state": "off", "cef": null, "reason": null, "starts": 0},
        "pages": [],
    });
    assert_eq!(status_of(&state).await, expected);
}

#[tokio::test]
async fn an_opened_page_is_listed_and_takes_input_when_it_is_ready() {
    let state = test_state().await;
    let (id, items) = pages(&state, 4).await;
    let give = async |item: i64, body: &str| {
        let body = Bytes::from(body.to_string());
        answer(given(&state, (id, item), &body, true).await).await
    };
    let click = r#"{"type":"click","x":5,"y":6}"#;
    let (code, text) = give(items[0], click).await;
    assert_eq!(code, StatusCode::CONFLICT);
    assert_eq!(text, "Stránka nie je načítaná.");
    for item in &items[..3] {
        let (code, _) = answer(opened(&state, (id, *item), true).await).await;
        assert_eq!(code, StatusCode::NO_CONTENT);
    }
    let (code, text) = answer(opened(&state, (id, items[3]), true).await).await;
    assert_eq!(code, StatusCode::CONFLICT);
    assert_eq!(text, crate::web_host::pages::Full.text());
    let status = status_of(&state).await;
    assert_eq!(status["pages"].as_array().unwrap().len(), 3);
    let last = &status["pages"][2];
    let page_id = last["page_id"].as_i64().unwrap();
    let expected = json!({
        "page_id": page_id,
        "presentation_id": id,
        "item_id": items[2],
        "state": "loading",
        "reason": null,
        "http_status": null,
        "live": false,
        "clicked": true,
        "keep_loaded": true,
        "crashes": 0,
        "pictures": 0,
        "sound_blocks": 0,
    });
    assert_eq!(last, &expected);
    // The size is known before the page is there; it is not ready yet.
    let (code, text) = give(items[2], click).await;
    assert_eq!(code, StatusCode::CONFLICT);
    assert_eq!(text, "Stránka ešte nie je pripravená.");
    // The one opened before it is not in the hand any more.
    let (code, text) = give(items[0], click).await;
    assert_eq!(code, StatusCode::CONFLICT);
    assert_eq!(text, "Otvorená je iná stránka.");
    for wrong in [
        r#"{"type":"click","x":1}"#,
        r#"{"type":"zoom"}"#,
        r#"{"type":"click","x":1,"y":1,"z":1}"#,
        "",
    ] {
        assert_eq!(give(items[2], wrong).await.0, StatusCode::BAD_REQUEST);
    }
    assert_eq!(give(-1, click).await.0, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn a_failed_and_a_ready_page_say_so() {
    use crate::web_host::pages::Failure;
    let of = stored::Of {
        page: 7,
        presentation: 2,
        item: 3,
    };
    let status = |state, reason: Option<String>| PageStatus {
        id: 7,
        state,
        reason,
        live: true,
        clicked: false,
        keep_loaded: false,
        crashes: 1,
        size: (1920, 1080),
        feed: Default::default(),
    };
    let failed = page(
        &status(State::Failed(Failure::TimedOut), Some("Prečo".into())),
        &[of],
    );
    assert_eq!(failed.state, "failed");
    assert_eq!(failed.reason, Some("Prečo".into()));
    assert_eq!((failed.presentation_id, failed.item_id), (Some(2), Some(3)));
    let ready = page(&status(State::Ready { http_status: 404 }, None), &[]);
    assert_eq!(ready.http_status, Some(404));
    assert_eq!((ready.reason, ready.item_id), (None, None));
}

#[tokio::test]
async fn a_playlists_health_names_the_page_it_plays() {
    use crate::rig::status::tests::row;
    let state = test_state().await;
    let (id, items) = pages(&state, 2).await;
    state.ndi_health_registry.update(row(id));
    state.ndi_health_registry.update(row(id + 1));
    let web_page = async || {
        let (code, body) = call(&state, "GET", "/api/v1/ndi/health", "").await;
        assert_eq!(code, StatusCode::OK);
        let rows: Vec<Value> = serde_json::from_str(&body).unwrap();
        assert_eq!(rows.len(), 2);
        let of = |id: i64| rows.iter().find(|r| r["playlist_id"] == id).unwrap();
        assert_eq!(of(id + 1)["web_page"], Value::Null);
        of(id)["web_page"].clone()
    };
    let _ = opened(&state, (id, items[1]), true).await;
    assert_eq!(web_page().await, Value::Null, "opened is not playing");
    let host = &state.web_host;
    host.page_live(&state.pool, id, items[0]).await.unwrap();
    let playing = json!({"item_id": items[0], "state": "loading", "reason": null});
    assert_eq!(web_page().await, playing);
    host.leave_program(id);
    assert_eq!(web_page().await, Value::Null);
}

#[tokio::test]
async fn the_health_row_names_the_input_that_plays() {
    use crate::rig::status::tests::row;
    let state = test_state().await;
    let registry = &state.ndi_health_registry;
    registry.update(row(3));
    registry.update(row(4));
    let settings = sp_core::ndi_item::NdiItem {
        source: "A (x)".to_string(),
        ..Default::default()
    };
    let live = std::sync::Arc::new(crate::playback::ndi_item::LiveNdi::new(8, settings, None));
    registry.set_ndi_item(4, Some(live));
    let (_, body) = call(&state, "GET", "/api/v1/ndi/health", "").await;
    let rows: Value = serde_json::from_str(&body).unwrap();
    let of = |id: i64| {
        let rows = rows.as_array().unwrap().iter();
        rows.clone().find(|r| r["playlist_id"] == id).unwrap()["ndi_input"].clone()
    };
    assert_eq!(of(3), Value::Null);
    let told = json!({"item_id": 8, "source": "A (x)", "shows": "waiting", "quiet": false});
    assert_eq!(of(4), told);
    registry.set_ndi_item(4, None);
    assert!(registry.ndi_item(4).is_none());
}

#[tokio::test]
async fn signing_out_is_for_the_dashboard_of_a_server_with_pages() {
    use crate::web_host::tests::SHOWS_PAGES;
    let state = test_state().await;
    let logout = async |origin: &str| {
        let request = axum::http::Request::post("/api/v1/web-pages/logout")
            .header("host", "box:8920")
            .header("origin", origin)
            .body(axum::body::Body::empty())
            .unwrap();
        let app = crate::api::router(state.clone(), None);
        tower::ServiceExt::oneshot(app, request)
            .await
            .unwrap()
            .status()
    };
    let own = "http://box:8920";
    assert_eq!(logout(own).await, StatusCode::CONFLICT);
    SHOWS_PAGES.set(true);
    assert_eq!(logout("https://evil.sk").await, StatusCode::FORBIDDEN);
    let web = &state.web_host;
    let dir = tempfile::tempdir().unwrap();
    let profile = dir.path().join("web-profile");
    let answer = async {
        while !web.wants_sign_out() {
            tokio::task::yield_now().await;
        }
        web.delete_logins(&profile).await;
    };
    let (code, ()) = tokio::join!(logout(own), answer);
    assert_eq!(code, StatusCode::NO_CONTENT);
    std::fs::write(&profile, "no folder").unwrap();
    let answer = async {
        while !web.wants_sign_out() {
            tokio::task::yield_now().await;
        }
        web.delete_logins(&profile).await;
    };
    let (code, ()) = tokio::join!(logout(own), answer);
    assert_eq!(code, StatusCode::INTERNAL_SERVER_ERROR);
}

#[tokio::test(start_paused = true)]
async fn signing_out_that_takes_longer_says_so() {
    let web = crate::web_host::WebHost::default();
    let (code, text) = signed_out(web.sign_out().await).unwrap_err();
    assert_eq!(code, StatusCode::SERVICE_UNAVAILABLE);
    assert!(text.contains("ešte neskončil"));
}
