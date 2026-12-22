//! #405: the contract over the real router: a save's whole life, its
//! refusals, and the log line of an applied change.

use std::net::SocketAddr;

use axum::body::Body;
use axum::extract::ConnectInfo;
use axum::http::{Request, StatusCode};
use tower::ServiceExt;

use super::caller::{Caller, shown};
use super::config::tests::TWO_OUTPUTS;
use crate::AppState;
use crate::api::routes::tests::{app, test_state};
use crate::db::models::{get_setting, set_setting};
use crate::test_log::{Captured, capturing};

struct Answer {
    status: StatusCode,
    etag: Option<String>,
    body: String,
}

async fn ask(state: &AppState, req: Request<Body>) -> Answer {
    let resp = app(state.clone()).oneshot(req).await.unwrap();
    let status = resp.status();
    let etag = resp
        .headers()
        .get("etag")
        .map(|v| v.to_str().unwrap().to_string());
    let body = axum::body::to_bytes(resp.into_body(), 1 << 20)
        .await
        .unwrap();
    Answer {
        status,
        etag,
        body: String::from_utf8(body.to_vec()).unwrap(),
    }
}

async fn get(state: &AppState, path: &str) -> Answer {
    let req = Request::builder().uri(path).body(Body::empty()).unwrap();
    ask(state, req).await
}

async fn put(state: &AppState, etag: Option<&str>, body: &str) -> Answer {
    let from = SocketAddr::from(([10, 77, 9, 5], 4000));
    let mut req = Request::builder()
        .method("PUT")
        .uri("/api/config")
        .extension(ConnectInfo(Caller(from)));
    if let Some(etag) = etag {
        req = req.header("If-Match", etag);
    }
    ask(state, req.body(Body::from(body.to_string())).unwrap()).await
}

async fn seeded() -> AppState {
    let state = test_state().await;
    for (key, value) in [
        ("audio_outputs_stamp", TWO_OUTPUTS),
        ("gemini_api_key", "example-secret"),
        ("program_transition", "fade"),
    ] {
        set_setting(&state.pool, key, value).await.unwrap();
    }
    state
}

async fn every_setting(state: &AppState) -> Vec<(String, String)> {
    sqlx::query_as("SELECT key, value FROM settings ORDER BY key")
        .fetch_all(&state.pool)
        .await
        .unwrap()
}

#[tokio::test]
async fn a_change_is_stored_answered_with_a_new_etag_and_logged_with_its_caller() {
    let state = seeded().await;
    let read = get(&state, "/api/config").await;
    assert_eq!(read.status, StatusCode::OK);
    let tag = read.etag.unwrap();
    let asked = read
        .body
        .replace("-20.5", "-6")
        .replace("\"fade\"", "\"cut\"");
    let cap = Captured::default();
    let saved = {
        let _log = tracing::subscriber::set_default(capturing(&cap));
        put(&state, Some(&tag), &asked).await
    };
    assert_eq!(saved.status, StatusCode::OK, "{}", saved.body);
    assert_eq!(saved.body, asked, "the config as applied");
    let new_tag = saved.etag.unwrap();
    assert_ne!(new_tag, tag);
    let again = get(&state, "/api/config").await;
    assert_eq!((again.body, again.etag.unwrap()), (asked, new_tag));

    let list = get_setting(&state.pool, "audio_outputs_stamp")
        .await
        .unwrap();
    assert_eq!(list.unwrap(), TWO_OUTPUTS.replace("-20.5", "-6.0"));
    let lines = cap.lines_with("a setting changed through");
    assert_eq!(lines.len(), 2, "{lines:?}");
    for part in [
        "caller=10.77.9.5",
        "field=audio_outputs.out-2.gain_db",
        "before=-20.5",
        "after=-6",
        " INFO ",
    ] {
        assert!(lines[0].contains(part), "{part}: {}", lines[0]);
    }
    assert!(lines[1].contains("field=program_transition.kind before=fade after=cut"));
}

#[tokio::test]
async fn an_unchanged_config_writes_nothing_and_keeps_its_etag() {
    let state = seeded().await;
    let read = get(&state, "/api/config").await;
    let before = every_setting(&state).await;
    let cap = Captured::default();
    let saved = {
        let _log = tracing::subscriber::set_default(capturing(&cap));
        put(&state, read.etag.as_deref(), &read.body).await
    };
    assert_eq!(saved.status, StatusCode::OK);
    assert_eq!((saved.body, saved.etag), (read.body, read.etag));
    assert_eq!(every_setting(&state).await, before);
    assert_eq!(cap.lines_with("a setting changed"), Vec::<String>::new());
}

#[tokio::test]
async fn a_missing_or_stale_if_match_is_412_and_writes_nothing() {
    let state = seeded().await;
    let read = get(&state, "/api/config").await;
    let asked = read.body.replace("\"fade\"", "\"cut\"");
    // A Nastavenia save in between.
    set_setting(&state.pool, "program_ndi_gain_db", "-3")
        .await
        .unwrap();
    let before = every_setting(&state).await;
    for tag in [None, Some("*"), Some("\"x\""), read.etag.as_deref()] {
        let refused = put(&state, tag, &asked).await;
        assert_eq!(refused.status, StatusCode::PRECONDITION_FAILED, "{tag:?}");
        assert!(
            refused.body.starts_with(r#"{"error":"the config changed"#),
            "{}",
            refused.body
        );
    }
    assert_eq!(every_setting(&state).await, before);
}

/// One field refused among good ones: none is written.
#[tokio::test]
async fn a_refusal_is_400_naming_the_field_and_writes_nothing() {
    let state = seeded().await;
    let read = get(&state, "/api/config").await;
    let before = every_setting(&state).await;
    let asked = read
        .body
        .replace("\"fade\"", "\"cut\"")
        .replace("\"presentation_gain_db\":0", "\"presentation_gain_db\":-31");
    let refused = put(&state, read.etag.as_deref(), &asked).await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST);
    assert_eq!(
        refused.body,
        r#"{"error":"presentation_gain_db must be a number from -30 to 12 dB"}"#
    );
    let secret = read.body.replacen('{', "{\"gemini_api_key\":\"x\",", 1);
    let refused = put(&state, read.etag.as_deref(), &secret).await;
    assert_eq!(
        refused.body,
        r#"{"error":"gemini_api_key is no field of this config"}"#
    );
    assert_eq!(every_setting(&state).await, before);
}

#[tokio::test]
async fn a_body_over_the_limit_is_413() {
    assert_eq!(super::BODY_LIMIT, 65_536);
    let state = seeded().await;
    let big = " ".repeat(super::BODY_LIMIT + 1);
    let refused = put(&state, Some("x"), &big).await;
    assert_eq!(refused.status, StatusCode::PAYLOAD_TOO_LARGE);
    assert!(refused.body.starts_with(r#"{"error":"config is not read"#));
    let fits = " ".repeat(super::BODY_LIMIT);
    let stale = put(&state, Some("x"), &fits).await;
    assert_eq!(stale.status, StatusCode::PRECONDITION_FAILED);
}

/// Two saves of one read at once: the second sees the first's config.
#[tokio::test]
async fn of_two_saves_of_one_read_only_one_lands() {
    let state = seeded().await;
    let read = get(&state, "/api/config").await;
    let a = read.body.replace("\"ms\":300", "\"ms\":400");
    let b = read.body.replace("\"ms\":300", "\"ms\":500");
    let tag = read.etag.as_deref();
    let (a, b) = tokio::join!(put(&state, tag, &a), put(&state, tag, &b));
    let mut codes = [a.status.as_u16(), b.status.as_u16()];
    codes.sort_unstable();
    assert_eq!(codes, [200, 412]);
}

/// A switch into the PP set drops the edits made under it, as the settings
/// PATCH does (#358): the one `store`.
#[tokio::test]
async fn a_switch_to_the_pp_set_goes_through_the_settings_store() {
    let state = seeded().await;
    sqlx::query("INSERT INTO playlists (id, name, youtube_url) VALUES (900, 'p', 'u')")
        .execute(&state.pool)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO playlist_fx_profiles (playlist_id, profile, audio_gain_db, audio_eq, received_at_ms, from_node) \
         VALUES (900, 'pp_edit', 1.0, '', 0, 'pp')",
    )
    .execute(&state.pool)
    .await
    .unwrap();
    let read = get(&state, "/api/config").await;
    let asked = read.body.replace("\"snv\"", "\"pp\"");
    let saved = put(&state, read.etag.as_deref(), &asked).await;
    assert_eq!(saved.status, StatusCode::OK, "{}", saved.body);
    let edits: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM playlist_fx_profiles WHERE profile = 'pp_edit'")
            .fetch_one(&state.pool)
            .await
            .unwrap();
    assert_eq!(edits, 0);
}

#[tokio::test]
async fn the_status_names_the_stored_machine_and_one_run() {
    let state = seeded().await;
    set_setting(&state.pool, "rig_machine_name", "resolume-snv")
        .await
        .unwrap();
    let one = get(&state, "/api/status").await;
    let status: serde_json::Value = serde_json::from_str(&one.body).unwrap();
    assert_eq!(status["machine"]["name"], "resolume-snv");
    assert_eq!(status["contract"], 2);
    // No NDI sender runs in a test.
    assert_eq!(status["health"], "bad");
    let run = status["run_id"].as_str().unwrap().to_string();
    assert_eq!(run.len(), 16);
    let two: serde_json::Value =
        serde_json::from_str(&get(&state, "/api/status").await.body).unwrap();
    assert_eq!(two["run_id"], run.as_str());
}

#[tokio::test]
async fn the_state_is_never_switched_and_no_secret_leaves() {
    let state = seeded().await;
    let req = Request::builder()
        .method("PUT")
        .uri("/api/state")
        .body(Body::from(r#"{"state":"off"}"#))
        .unwrap();
    let refused = ask(&state, req).await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST);
    assert!(refused.body.contains("switchable: false"));
    assert_eq!(get(&state, "/api/sources").await.body, r#"{"errors":[]}"#);
    for path in ["/api/status", "/api/config", "/api/schema"] {
        let body = get(&state, path).await.body;
        assert!(!body.contains("example-secret"), "{path}");
        assert!(!body.contains("gemini"), "{path}");
    }
}

/// The address the listener hands over is the connection's own.
#[tokio::test]
async fn the_guarded_listener_hands_the_callers_address_over() {
    use crate::dante_guard::{GuardedListener, Side};
    let tcp = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = tcp.local_addr().unwrap();
    let who = |ConnectInfo(c): ConnectInfo<Caller>| async move { shown(Some(c)) };
    let router = axum::Router::new().route("/", axum::routing::get(who));
    let service = router.into_make_service_with_connect_info::<Caller>();
    let listener = GuardedListener::new(tcp, std::sync::Arc::default(), Side::Http);
    tokio::spawn(async move { axum::serve(listener, service).await.unwrap() });
    let text = reqwest::get(format!("http://{addr}/")).await.unwrap();
    assert_eq!(text.text().await.unwrap(), "127.0.0.1");
    assert_eq!(shown(None), "unknown");
}

/// Nastavenia's save of the machine's name: checked by the settings PATCH.
#[tokio::test]
async fn the_settings_patch_takes_a_host_like_machine_name_only() {
    let state = seeded().await;
    let patch = |value: &str| {
        let body = format!(r#"{{"rig_machine_name":"{value}"}}"#);
        Request::builder()
            .method("PATCH")
            .uri("/api/v1/settings")
            .header("content-type", "application/json")
            .body(Body::from(body))
            .unwrap()
    };
    let saved = ask(&state, patch(" foh-snv ")).await;
    assert_eq!(saved.status, StatusCode::NO_CONTENT);
    let refused = ask(&state, patch("FOH PC")).await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST);
    assert!(refused.body.starts_with("rig_machine_name must be"));
    let kept = get_setting(&state.pool, "rig_machine_name").await.unwrap();
    assert_eq!(kept.as_deref(), Some("foh-snv"));
}

/// A store that cannot be read is a 500 that says so, never defaults.
#[tokio::test]
async fn an_unreadable_store_is_a_500_on_every_route_that_reads_it() {
    let state = seeded().await;
    sqlx::query("ALTER TABLE settings RENAME TO gone")
        .execute(&state.pool)
        .await
        .unwrap();
    for path in ["/api/status", "/api/config", "/api/schema"] {
        let failed = get(&state, path).await;
        assert_eq!(failed.status, StatusCode::INTERNAL_SERVER_ERROR, "{path}");
        assert_eq!(failed.body, r#"{"error":"the settings cannot be read"}"#);
    }
    let failed = put(&state, Some("x"), "{}").await;
    assert_eq!(failed.status, StatusCode::INTERNAL_SERVER_ERROR);
    assert!(failed.body.starts_with(r#"{"error":"#));
}

/// The write is in: the answer is a success even when the store cannot be
/// read any more (a trigger here leaves a value that reads as an error).
#[tokio::test]
async fn a_stored_change_is_never_answered_as_a_failure() {
    let state = seeded().await;
    set_setting(&state.pool, "program_ndi_gain_db", "-3")
        .await
        .unwrap();
    sqlx::query(
        "CREATE TRIGGER spoil AFTER UPDATE ON settings WHEN NEW.key = 'program_transition' \
         BEGIN UPDATE settings SET value = x'ff' WHERE key = 'program_ndi_gain_db'; END",
    )
    .execute(&state.pool)
    .await
    .unwrap();
    let read = get(&state, "/api/config").await;
    let asked = read.body.replace("\"fade\"", "\"cut\"");
    let saved = put(&state, read.etag.as_deref(), &asked).await;
    let unread = get(&state, "/api/config").await;
    assert_eq!(unread.status, StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!((saved.status, saved.body), (StatusCode::OK, asked));
}

/// The status reads the on-air playlist's own row.
#[tokio::test]
async fn the_status_names_a_source_on_program_that_cannot_play() {
    let state = seeded().await;
    let problems = |body: String| {
        let status: serde_json::Value = serde_json::from_str(&body).unwrap();
        status["problems"].to_string()
    };
    for id in [7, 8] {
        let mut row = super::status::tests::row(id);
        row.degraded_reason = Some(format!("reason {id}"));
        state.ndi_health_registry.update(row);
    }
    let none = problems(get(&state, "/api/status").await.body);
    assert!(!none.contains("reason"), "nothing on program: {none}");
    state.program_bus.select_initial(7, None);
    let on_air = problems(get(&state, "/api/status").await.body);
    assert!(
        on_air.contains("reason 7") && !on_air.contains("reason 8"),
        "{on_air}"
    );
    let input = seeded().await;
    input.program_bus.select_initial(-1, None);
    let lost = problems(get(&input, "/api/status").await.body);
    assert!(lost.contains("OBS manuál"), "{lost}");
}
