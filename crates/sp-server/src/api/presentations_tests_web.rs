//! #415: a web page as an item, through the real router: added, listed,
//! changed, removed, and never opened as a file. Addresses are numbers, so
//! no test asks a name server (the names: `presentation::web_address`).

use axum::http::StatusCode;
use serde_json::{Value, json};
use sp_core::web_page::{NO_HOST_SK, WebPageError};

use super::{json as ask, made, one_item, send};
use crate::AppState;
use crate::api::routes::tests::{test_state, test_state_with_engine_rx};
use crate::presentation::store;

const ADDRESS: &str = "http://192.0.2.7/event/x?y=1";

async fn page(state: &AppState, id: i64) -> (i64, i64) {
    let uri = format!("/api/v1/presentations/{id}/web-pages");
    let body = json!({"title": "Slido", "page": {"url": ADDRESS, "height": 700}});
    let (status, added) = ask(state, "POST", &uri, &body.to_string()).await;
    assert_eq!(status, StatusCode::CREATED, "{added}");
    assert_eq!(added["title"], "Slido");
    (
        added["item_id"].as_i64().unwrap(),
        added["video_id"].as_i64().unwrap(),
    )
}

async fn view(state: &AppState, id: i64) -> Value {
    let uri = format!("/api/v1/presentations/{id}");
    ask(state, "GET", &uri, "").await.1
}

async fn pages(state: &AppState) -> i64 {
    sqlx::query_scalar("SELECT COUNT(*) FROM web_pages")
        .fetch_one(&state.pool)
        .await
        .unwrap()
}

#[tokio::test]
async fn a_page_is_the_last_item_with_its_settings() {
    let state = test_state().await;
    let (id, photo, _) = one_item(&state, "image", true).await;
    let (item, video) = page(&state, id).await;
    let shown = view(&state, id).await;
    assert_eq!(shown["web_host"], false, "nothing can show a page yet");
    let first = &shown["items"][0];
    assert_eq!(
        (&first["id"], &first["kind"]),
        (&json!(photo), &json!("image"))
    );
    assert_eq!(
        (&first["ready"], &first["web_page"]),
        (&json!(true), &Value::Null)
    );
    let web = &shown["items"][1];
    assert_eq!(
        (&web["id"], &web["video_id"]),
        (&json!(item), &json!(video))
    );
    assert_eq!(
        (&web["kind"], &web["title"]),
        (&json!("web"), &json!("Slido"))
    );
    assert_eq!(web["ready"], false);
    assert_eq!(
        web["web_page"],
        json!({"url": ADDRESS, "width": 1920, "height": 700, "zoom_percent": 100,
               "gain_db": 0.0, "keep_loaded": false, "css": ""})
    );
}

#[tokio::test]
async fn a_page_without_a_title_takes_its_host() {
    let state = test_state().await;
    let id = made(&state, "w").await;
    let uri = format!("/api/v1/presentations/{id}/web-pages");
    for body in [
        json!({"page": {"url": ADDRESS}}),
        json!({"title": "  ", "page": {"url": ADDRESS}}),
    ] {
        let (status, added) = ask(&state, "POST", &uri, &body.to_string()).await;
        assert_eq!(status, StatusCode::CREATED);
        assert_eq!(added["title"], "192.0.2.7");
    }
}

#[tokio::test]
async fn a_refused_page_stores_nothing() {
    let state = test_state().await;
    let id = made(&state, "r").await;
    let uri = format!("/api/v1/presentations/{id}/web-pages");
    let post = |body: Value| send(&state, "POST", &uri, body.to_string().into_bytes());
    for (page, why) in [
        (json!({"url": "file:///c:/x"}), WebPageError::Scheme),
        (
            json!({"url": "http://localhost:8920/"}),
            WebPageError::ThisPc,
        ),
        (
            json!({"url": "http://127.0.0.1:8920/"}),
            WebPageError::ThisPc,
        ),
        (json!({"url": ADDRESS, "width": 2562}), WebPageError::Size),
        (
            json!({"url": ADDRESS, "zoom_percent": 501}),
            WebPageError::Zoom,
        ),
        (json!({"url": ADDRESS, "gain_db": 12.5}), WebPageError::Gain),
    ] {
        let got = post(json!({ "page": page })).await;
        assert_eq!(got, (StatusCode::BAD_REQUEST, why.text().to_string()));
    }
    // One of this PC's own addresses, whatever adapter it is on.
    for own in if_addrs::get_if_addrs().unwrap() {
        let url = match own.ip() {
            std::net::IpAddr::V4(ip) => format!("http://{ip}:8920/"),
            std::net::IpAddr::V6(ip) => format!("http://[{ip}]:8920/"),
        };
        let got = post(json!({"page": {"url": url}})).await;
        assert_eq!(got.1, WebPageError::ThisPc.text(), "{url}");
    }
    for body in [
        json!({"title": "x".repeat(201), "page": {"url": ADDRESS}}),
        json!({"page": {"url": ADDRESS, "x": 1}}),
        json!({"page": {"url": ADDRESS}, "x": 1}),
        json!({"page": {"url": ADDRESS, "width": -1}}),
        json!({"title": "x"}),
    ] {
        assert_eq!(
            post(body.clone()).await.0,
            StatusCode::BAD_REQUEST,
            "{body}"
        );
    }
    assert_eq!(view(&state, id).await["items"], json!([]));
    assert_eq!(pages(&state).await, 0);
    let other = format!("/api/v1/presentations/{}/web-pages", id + 1);
    let body = json!({"page": {"url": ADDRESS}}).to_string();
    let (status, _) = send(&state, "POST", &other, body.into_bytes()).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn a_pages_settings_are_replaced_whole() {
    let state = test_state().await;
    let id = made(&state, "s").await;
    let (item, _) = page(&state, id).await;
    let (other, _) = page(&state, id).await;
    let uri = |id: i64, item: i64| format!("/api/v1/presentations/{id}/items/{item}/web-page");
    let put = |uri: String, body: Value| {
        let state = &state;
        async move {
            send(state, "PUT", &uri, body.to_string().into_bytes())
                .await
                .0
        }
    };
    let new = json!({"url": "https://192.0.2.8/", "width": 1280, "height": 720,
                     "zoom_percent": 150, "gain_db": -4.5, "keep_loaded": true,
                     "css": "body { zoom: 115%; }"});
    assert_eq!(
        put(uri(id, item), new.clone()).await,
        StatusCode::NO_CONTENT
    );
    let shown = view(&state, id).await;
    assert_eq!(shown["items"][0]["web_page"], new);
    assert_eq!(shown["items"][0]["title"], "Slido");
    assert_eq!(
        shown["items"][1]["web_page"]["url"], ADDRESS,
        "the other page"
    );

    let bad = json!({"url": "http://127.0.0.1/"});
    assert_eq!(put(uri(id, item), bad).await, StatusCode::BAD_REQUEST);
    assert_eq!(view(&state, id).await["items"][0]["web_page"], new);
    // No page of that presentation, and an item that is no page.
    let (photos, photo, _) = one_item(&state, "image", true).await;
    for uri in [uri(photos, item), uri(photos, photo), uri(id, other + 100)] {
        assert_eq!(
            put(uri.clone(), new.clone()).await,
            StatusCode::NOT_FOUND,
            "{uri}"
        );
    }
}

/// An item removed, and a presentation deleted, take their pages with them.
#[tokio::test]
async fn a_page_goes_with_its_item_and_with_its_presentation() {
    let state = test_state().await;
    let id = made(&state, "g").await;
    let (item, _) = page(&state, id).await;
    page(&state, id).await;
    let uri = format!("/api/v1/presentations/{id}/items/{item}");
    let (status, _) = send(&state, "DELETE", &uri, vec![]).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert_eq!(pages(&state).await, 1, "the other item's page stays");
    let other = made(&state, "h").await;
    page(&state, other).await;
    let uri = format!("/api/v1/playlists/{id}");
    assert!(send(&state, "DELETE", &uri, vec![]).await.0.is_success());
    assert_eq!(
        pages(&state).await,
        1,
        "the other presentation's page stays"
    );
    assert_eq!(view(&state, other).await["items"][0]["kind"], "web");
}

/// A page is no file: a tap is refused with the reason and the engine hears
/// nothing, so what plays, and the program, stay.
#[tokio::test]
async fn a_tap_on_a_page_is_refused_and_the_engine_hears_nothing() {
    let (state, mut engine) = test_state_with_engine_rx().await;
    let (id, photo, photo_video) = one_item(&state, "image", true).await;
    let (item, video) = page(&state, id).await;
    // Even a row that wrongly reads as made.
    sqlx::query("UPDATE videos SET normalized = 1, file_path = 'v', audio_file_path = 'a'")
        .execute(&state.pool)
        .await
        .unwrap();
    while engine.try_recv().is_ok() {}
    let uri = format!("/api/v1/playlists/{id}/play-video");
    for body in [
        json!({"video_id": video, "item_id": item}),
        json!({"video_id": video}),
    ] {
        let got = send(&state, "POST", &uri, body.to_string().into_bytes()).await;
        assert_eq!(got, (StatusCode::CONFLICT, NO_HOST_SK.to_string()));
        assert!(engine.try_recv().is_err(), "the engine is not told");
    }
    let body = json!({"video_id": photo_video, "item_id": photo}).to_string();
    let (status, _) = send(&state, "POST", &uri, body.into_bytes()).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "the photo beside it plays");
    assert!(engine.try_recv().is_ok());
}

#[tokio::test]
async fn a_page_has_no_points_fade_end_or_thumbnail_but_a_transition_and_a_place() {
    let state = test_state().await;
    let id = made(&state, "p").await;
    let (item, _) = page(&state, id).await;
    let at = |what: &str| format!("/api/v1/presentations/{id}/items/{item}/{what}");
    for (what, body, status) in [
        ("trim", r#"{"start_ms":1}"#, StatusCode::BAD_REQUEST),
        ("fade", r#"{"fade_ms":1}"#, StatusCode::BAD_REQUEST),
        ("end", r#"{"hold":true}"#, StatusCode::BAD_REQUEST),
        ("transition", r#"{"xfade_ms":0}"#, StatusCode::NO_CONTENT),
        ("fit", r#"{"fit":"fill"}"#, StatusCode::NO_CONTENT),
    ] {
        let got = send(&state, "PUT", &at(what), body.as_bytes().to_vec()).await;
        assert_eq!(got.0, status, "{what}: {}", got.1);
    }
    let got = send(&state, "GET", &at("thumb"), vec![]).await;
    let none = "a web page has no thumbnail".to_string();
    assert_eq!(got, (StatusCode::NOT_FOUND, none));
    let shown = store::items(&state.pool, id).await.unwrap();
    assert_eq!((shown[0].xfade_ms, shown[0].fit), (Some(0), "fill"));
}

/// The stored address is the one that was checked, not the text that came:
/// what a browser reads differently from the text must not get past the check.
#[tokio::test]
async fn the_checked_spelling_of_the_address_is_stored() {
    let state = test_state().await;
    let id = made(&state, "s").await;
    let uri = format!("/api/v1/presentations/{id}/web-pages");
    let body = json!({"page": {"url": "HTTP://192.0.2.7:80/a/../b"}});
    let (status, _) = ask(&state, "POST", &uri, &body.to_string()).await;
    assert_eq!(status, StatusCode::CREATED);
    let shown = view(&state, id).await;
    assert_eq!(shown["items"][0]["web_page"]["url"], "http://192.0.2.7/b");
}

/// Where pages can be shown, a tap loads the page and the engine plays it.
#[tokio::test]
async fn a_tap_plays_a_page_that_can_be_shown() {
    crate::web_host::tests::SHOWS_PAGES.set(true);
    let (state, mut engine) = test_state_with_engine_rx().await;
    let id = made(&state, "w").await;
    let mut kept = Vec::new();
    for _ in 0..4 {
        kept.push(page(&state, id).await);
    }
    sqlx::query("UPDATE web_pages SET keep_loaded = 1")
        .execute(&state.pool)
        .await
        .unwrap();
    let shown = view(&state, id).await;
    assert_eq!(shown["web_host"], true);
    assert_eq!(shown["items"][0]["ready"], true);
    while engine.try_recv().is_ok() {}
    let uri = format!("/api/v1/playlists/{id}/play-video");
    let mut tap = async |(item, video): (i64, i64)| {
        let body = json!({"video_id": video, "item_id": item}).to_string();
        let got = send(&state, "POST", &uri, body.into_bytes()).await;
        (got, engine.try_recv().ok())
    };
    let (got, told) = tap(kept[0]).await;
    assert_eq!(got.0, StatusCode::NO_CONTENT, "{}", got.1);
    let Some(crate::EngineCommand::PlayVideo { part, video_id, .. }) = told else {
        panic!("the engine is told: {told:?}");
    };
    assert_eq!((part.item, video_id), (Some(kept[0].0), kept[0].1));
    assert!(state.web_host.status().pages[0].live);
    assert_eq!(tap(kept[2]).await.0.0, StatusCode::NO_CONTENT);
    // Three pages stay loaded: the fourth is refused with the reason, and
    // what plays goes on.
    let (got, told) = tap(kept[3]).await;
    let full = crate::web_host::pages::Full.text().to_string();
    assert_eq!(got, (StatusCode::CONFLICT, full));
    assert!(told.is_none());
}
