//! #415: an NDI input as an item, through the real router.

use std::sync::Arc;

use axum::http::StatusCode;
use serde_json::{Value, json};
use sp_core::ndi_item::{NdiItem, NdiItemError};
use sp_ndi::FoundSource;
use sp_ndi::test_util::MockNdiSourceFinder;

use super::{json as ask, made, one_item, send};
use crate::EngineCommand;
use crate::api::routes::tests::{test_state, test_state_with_engine_rx};
use crate::playback::ndi_discover::At;
use crate::playback::ndi_item::LiveNdi;

const SOURCE: &str = "ALEX-NB (OBS)";

#[tokio::test]
async fn an_input_is_the_last_item_with_its_settings() {
    let state = test_state().await;
    let (id, _, _) = one_item(&state, "image", true).await;
    let uri = format!("/api/v1/presentations/{id}/ndi-inputs");
    let body = json!({"title": " Alex ", "input": {"source": SOURCE, "crop_left": 139}});
    let (status, added) = ask(&state, "POST", &uri, &body.to_string()).await;
    assert_eq!(
        (status, &added["title"]),
        (StatusCode::CREATED, &json!("Alex"))
    );
    let body = json!({"title": " ", "input": {"source": SOURCE}});
    let (_, named) = ask(&state, "POST", &uri, &body.to_string()).await;
    assert_eq!(named["title"], SOURCE);

    let shown = ask(&state, "GET", &format!("/api/v1/presentations/{id}"), "")
        .await
        .1;
    let first = &shown["items"][0];
    assert_eq!(first["ndi_input"], Value::Null);
    let ndi = &shown["items"][1];
    assert_eq!(
        (&ndi["kind"], &ndi["id"]),
        (&json!("ndi"), &added["item_id"])
    );
    assert_eq!(
        (&ndi["ready"], &ndi["web_page"]),
        (&json!(true), &Value::Null)
    );
    let settings = json!({"source": SOURCE, "crop_left": 139, "crop_top": 0, "crop_right": 0,
                          "crop_bottom": 0, "gain_db": 0.0, "vban": null,
                          "dante": false});
    assert_eq!(ndi["ndi_input"], settings);

    let sound = json!({"input": {"source": "", "vban": {"stream": "cg-resolume"}}});
    let (_, named) = ask(&state, "POST", &uri, &sound.to_string()).await;
    assert_eq!(named["title"], "cg-resolume");
    let sound = json!({"input": {"source": "", "dante": true}});
    let (_, named) = ask(&state, "POST", &uri, &sound.to_string()).await;
    assert_eq!(named["title"], "Dante");
}

#[tokio::test]
async fn a_refused_input_stores_nothing() {
    let state = test_state().await;
    let id = made(&state, "r").await;
    let uri = format!("/api/v1/presentations/{id}/ndi-inputs");
    let post = |body: Value| send(&state, "POST", &uri, body.to_string().into_bytes());
    for (input, why) in [
        (json!({"source": " "}), NdiItemError::Source),
        (
            json!({"source": SOURCE, "crop_top": 4097}),
            NdiItemError::Crop,
        ),
        (
            json!({"source": SOURCE, "vban": {"stream": ""}}),
            NdiItemError::Vban,
        ),
        (
            json!({"source": SOURCE, "gain_db": 13.0}),
            NdiItemError::Gain,
        ),
    ] {
        let got = post(json!({ "input": input })).await;
        assert_eq!(got, (StatusCode::BAD_REQUEST, why.text().to_string()));
    }
    for body in [
        json!({"title": "x".repeat(201), "input": {"source": SOURCE}}),
        json!({"input": {"source": SOURCE, "x": 1}}),
        json!({"title": "x"}),
    ] {
        assert_eq!(post(body).await.0, StatusCode::BAD_REQUEST);
    }
    let to_none = "/api/v1/presentations/999/ndi-inputs";
    let body = json!({"input": {"source": SOURCE}}).to_string();
    let (status, _) = send(&state, "POST", to_none, body.into_bytes()).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let shown = ask(&state, "GET", &format!("/api/v1/presentations/{id}"), "")
        .await
        .1;
    assert_eq!(shown["items"], json!([]));
}

#[tokio::test]
async fn a_change_reaches_the_input_that_plays() {
    let state = test_state().await;
    let (id, photo, _) = one_item(&state, "image", true).await;
    let uri = format!("/api/v1/presentations/{id}/ndi-inputs");
    let body = json!({"input": {"source": SOURCE}}).to_string();
    let item = ask(&state, "POST", &uri, &body).await.1["item_id"]
        .as_i64()
        .unwrap();
    let playing = |item| {
        let settings = NdiItem {
            source: SOURCE.to_string(),
            ..NdiItem::default()
        };
        let live = Arc::new(LiveNdi::new(item, settings, None));
        state
            .ndi_health_registry
            .set_ndi_item(id, Some(live.clone()));
        live
    };
    let put = |item: i64, input: Value| {
        let uri = format!("/api/v1/presentations/{id}/items/{item}/ndi-input");
        let state = state.clone();
        async move {
            send(&state, "PUT", &uri, input.to_string().into_bytes())
                .await
                .0
        }
    };
    let changed = json!({"source": "B (y)", "gain_db": -6.0});
    let other = playing(item + 1);
    assert_eq!(put(item, changed.clone()).await, StatusCode::NO_CONTENT);
    assert_eq!(other.settings().source, SOURCE, "another item plays");
    let live = playing(item);
    assert_eq!(put(item, changed.clone()).await, StatusCode::NO_CONTENT);
    assert_eq!(
        (live.settings().source.as_str(), live.feed().gain_db()),
        ("B (y)", -6.0)
    );
    assert_eq!(put(photo, changed).await, StatusCode::NOT_FOUND);
    assert_eq!(
        put(item, json!({"source": ""})).await,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(live.settings().source, "B (y)");
}

#[tokio::test]
async fn an_input_can_be_played() {
    let (state, mut engine) = test_state_with_engine_rx().await;
    let id = made(&state, "p").await;
    let uri = format!("/api/v1/presentations/{id}/ndi-inputs");
    let body = json!({"input": {"source": SOURCE}}).to_string();
    let added = ask(&state, "POST", &uri, &body).await.1;
    while engine.try_recv().is_ok() {}
    let play = json!({"video_id": added["video_id"], "item_id": added["item_id"]});
    let uri = format!("/api/v1/playlists/{id}/play-video");
    let (status, why) = send(&state, "POST", &uri, play.to_string().into_bytes()).await;
    assert!(status.is_success(), "{status} {why}");
    let sent = engine.try_recv().expect("the engine is told");
    assert!(matches!(sent, EngineCommand::PlayVideo { .. }), "{sent:?}");
}

#[tokio::test]
async fn the_sources_are_the_network_s_without_our_own() {
    let state = test_state().await;
    let sources = || async { ask(&state, "GET", "/api/v1/ndi/sources", "").await.1 };
    assert_eq!(sources().await, json!([]));
    let finder = MockNdiSourceFinder::default();
    let found = ["PPT (b)", "pc (SP-program)", SOURCE, "", "PPT (b)"];
    let found = found.map(|name| FoundSource {
        name: name.to_string(),
        url: "10.0.0.1:5961".to_string(),
    });
    finder.set_sources(found.to_vec());
    let at = At {
        mono_ms: 0,
        utc_ms: 0,
    };
    let discover = &state.program_bus.max().ndi.discover;
    discover.begin("PC (SP-program)".to_string(), at);
    discover.poll(&finder, &[], || at);
    assert_eq!(sources().await, json!([SOURCE, "PPT (b)"]));
}

/// Its own program as an input would show itself in itself, louder each time.
#[tokio::test]
async fn our_own_program_is_no_input() {
    let state = test_state().await;
    let id = made(&state, "own").await;
    let at = At {
        mono_ms: 0,
        utc_ms: 0,
    };
    let discover = &state.program_bus.max().ndi.discover;
    discover.begin("PC (SP-program)".to_string(), at);
    let uri = format!("/api/v1/presentations/{id}/ndi-inputs");
    let post = |source: &str| {
        let body = json!({"input": {"source": source}}).to_string();
        send(&state, "POST", &uri, body.into_bytes())
    };
    let refused = (
        StatusCode::BAD_REQUEST,
        NdiItemError::Own.text().to_string(),
    );
    assert_eq!(post("pc (SP-program)").await, refused);
    let (status, added) = post("PP (SP-program)").await;
    assert_eq!(status, StatusCode::CREATED, "another PC's");
    let added: Value = serde_json::from_str(&added).unwrap();
    let uri = format!(
        "/api/v1/presentations/{id}/items/{}/ndi-input",
        added["item_id"]
    );
    let body = json!({"source": "PC (SP-program)"}).to_string();
    assert_eq!(send(&state, "PUT", &uri, body.into_bytes()).await, refused);
}
