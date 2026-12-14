//! #358: under the PP profile the playlist sound is EDITABLE. The switch to
//! `pp` LOADS PP's last stored copy into a local working set (profile
//! `pp_edit`); a PUT under `pp` writes that set and plays at once, SNV's own
//! row untouched; a later push from PP never overwrites an edit; the next
//! switch into `pp` loads PP's copy again; nothing needs PP to be reachable.
//! Wired via `#[cfg(test)] #[path = "playlist_audio_tests_pp_edit.rs"] mod tests_pp_edit;`.

use axum::body::Body;
use axum::http::{Request, StatusCode};
use sp_core::audio_fx::PlaylistFx;
use tower::ServiceExt;

use crate::AppState;
use crate::api::routes::tests::{app, test_state};
use crate::db::models_playlist_fx::{get_playlist_fx, set_playlist_fx};
use crate::db::models_playlist_fx_profiles::replace_profile;
use crate::playback::playlist_fx::global;

async fn state_with(id: i64) -> AppState {
    let state = test_state().await;
    sqlx::query("INSERT INTO playlists (id, name, youtube_url) VALUES (?, 'p', ?)")
        .bind(id)
        .bind(format!("u{id}"))
        .execute(&state.pool)
        .await
        .unwrap();
    state
}

async fn send(state: &AppState, method: &str, uri: &str, body: &str) -> (StatusCode, String) {
    let request = Request::builder()
        .method(method)
        .uri(uri)
        .header("content-type", "application/json")
        .body(Body::from(body.to_string()))
        .unwrap();
    let response = app(state.clone()).oneshot(request).await.unwrap();
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
        .await
        .unwrap();
    (status, String::from_utf8_lossy(&bytes).to_string())
}

async fn switch(state: &AppState, profile: &str) {
    let body = format!(r#"{{"audio_fx_profile":"{profile}"}}"#);
    let (status, text) = send(state, "PATCH", "/api/v1/settings", &body).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{text}");
}

fn gain(db: f64) -> PlaylistFx {
    PlaylistFx {
        gain_db: db,
        eq: Vec::new(),
    }
}

async fn view(state: &AppState, id: i64) -> serde_json::Value {
    let (status, body) = send(state, "GET", &format!("/api/v1/playlists/{id}/audio"), "").await;
    assert_eq!(status, StatusCode::OK);
    serde_json::from_str(&body).unwrap()
}

#[tokio::test]
async fn under_pp_a_put_plays_at_once_and_leaves_snvs_own_row() {
    let id = 358_001;
    let state = state_with(id).await;
    set_playlist_fx(&state.pool, id, &gain(-2.0)).await.unwrap();
    replace_profile(
        &state.pool,
        "pp",
        "pp",
        4_242,
        0.0,
        &[(id, gain(-12.0))],
        &[],
    )
    .await
    .unwrap();
    switch(&state, "pp").await;

    let v = view(&state, id).await;
    assert_eq!(v["active_profile"], "pp");
    assert_eq!(v["source"], "pp");
    assert_eq!(v["gain_db"], -12.0, "the panel loads PP's copy");
    assert_eq!(v["edited"], false);

    let before = global().slot(id).generation();
    let uri = format!("/api/v1/playlists/{id}/audio");
    let (status, _) = send(&state, "PUT", &uri, r#"{"gain_db":-5,"eq":[]}"#).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert_eq!(
        global().slot(id).read(),
        (before + 1, gain(-5.0)),
        "the edit plays at once"
    );
    assert_eq!(
        get_playlist_fx(&state.pool, id).await.unwrap(),
        Some(gain(-2.0)),
        "SNV's own set is untouched"
    );
    let v = view(&state, id).await;
    assert_eq!(v["gain_db"], -5.0);
    assert_eq!(v["edited"], true);
    assert_eq!(v["pp"]["gain_db"], -12.0, "PP's received copy is kept");
}

#[tokio::test]
async fn a_push_from_pp_never_overwrites_an_edit_and_the_next_switch_loads_again() {
    let id = 358_002;
    let state = state_with(id).await;
    set_playlist_fx(&state.pool, id, &gain(-2.0)).await.unwrap();
    replace_profile(&state.pool, "pp", "pp", 1, 0.0, &[(id, gain(-12.0))], &[])
        .await
        .unwrap();
    switch(&state, "pp").await;
    let uri = format!("/api/v1/playlists/{id}/audio");
    let (status, _) = send(&state, "PUT", &uri, r#"{"gain_db":-5,"eq":[]}"#).await;
    assert_eq!(status, StatusCode::NO_CONTENT);

    // PP pushes a newer set: the edit keeps playing.
    replace_profile(&state.pool, "pp", "pp", 2, 0.0, &[(id, gain(-9.0))], &[])
        .await
        .unwrap();
    let set = crate::playback::playlist_fx_profile::active_set(&state.pool)
        .await
        .unwrap();
    assert!(
        set.playlists
            .contains(&(id, sp_core::audio_fx_profile::FxProfile::Pp, gain(-5.0)))
    );
    assert_eq!(view(&state, id).await["gain_db"], -5.0);

    // Back to SNV: SNV's own set plays.
    switch(&state, "snv").await;
    let set = crate::playback::playlist_fx_profile::active_set(&state.pool)
        .await
        .unwrap();
    assert!(
        set.playlists
            .contains(&(id, sp_core::audio_fx_profile::FxProfile::Snv, gain(-2.0)))
    );

    // Into PP again: PP's last copy is loaded, the old edit is gone.
    switch(&state, "pp").await;
    let v = view(&state, id).await;
    assert_eq!(v["gain_db"], -9.0);
    assert_eq!(v["edited"], false);

    // A PATCH that keeps `pp` loads nothing (the edit survives).
    let (status, _) = send(&state, "PUT", &uri, r#"{"gain_db":-4,"eq":[]}"#).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    switch(&state, "pp").await;
    assert_eq!(view(&state, id).await["gain_db"], -4.0);
}

#[tokio::test]
async fn under_pp_without_a_copy_from_pp_the_edit_starts_from_snvs_set() {
    let id = 358_003;
    let state = state_with(id).await;
    set_playlist_fx(&state.pool, id, &gain(-2.0)).await.unwrap();
    switch(&state, "pp").await;
    let v = view(&state, id).await;
    assert_eq!(v["gain_db"], -2.0);
    assert_eq!(v["source"], "snv");
    assert!(v["pp"].is_null());

    let uri = format!("/api/v1/playlists/{id}/audio");
    let (status, _) = send(&state, "PUT", &uri, r#"{"gain_db":-6,"eq":[]}"#).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert_eq!(global().slot(id).read().1, gain(-6.0));
    assert_eq!(
        get_playlist_fx(&state.pool, id).await.unwrap(),
        Some(gain(-2.0)),
        "SNV's own set is untouched"
    );
    let v = view(&state, id).await;
    assert_eq!(v["source"], "pp");
    assert_eq!(v["edited"], true);
}

#[tokio::test]
async fn under_pp_an_unknown_playlist_is_404_and_writes_no_edit() {
    let state = state_with(358_004).await;
    switch(&state, "pp").await;
    let (status, _) = send(
        &state,
        "PUT",
        "/api/v1/playlists/358999/audio",
        r#"{"gain_db":-5,"eq":[]}"#,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let edits: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM playlist_fx_profiles")
        .fetch_one(&state.pool)
        .await
        .unwrap();
    assert_eq!(edits, 0);
}

/// A save that names the profile its values were loaded under is refused
/// (409, nothing written) once the profile switched; a matching one and one
/// that names none are taken.
#[tokio::test]
async fn a_save_loaded_under_another_profile_is_refused() {
    let id = 358_005;
    let state = state_with(id).await;
    set_playlist_fx(&state.pool, id, &gain(-2.0)).await.unwrap();
    let uri = format!("/api/v1/playlists/{id}/audio");
    let body = r#"{"gain_db":-5,"eq":[]}"#;
    switch(&state, "pp").await;
    let before = global().slot(id).generation();
    let (status, text) = send(&state, "PUT", &format!("{uri}?profile=snv"), body).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(text, super::PROFILE_SWITCHED);
    assert_eq!(global().slot(id).generation(), before, "nothing played");
    assert_eq!(view(&state, id).await["edited"], false, "nothing written");

    switch(&state, "snv").await;
    let (status, _) = send(&state, "PUT", &format!("{uri}?profile=pp"), body).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(
        get_playlist_fx(&state.pool, id).await.unwrap(),
        Some(gain(-2.0)),
        "SNV's row untouched"
    );
    let (status, _) = send(&state, "PUT", &format!("{uri}?profile=snv"), body).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert_eq!(
        get_playlist_fx(&state.pool, id).await.unwrap(),
        Some(gain(-5.0))
    );
}

/// #389 review: a PUT under `pp` of a presentation PP sent a copy of plays
/// at once with PP's global presentation gain (its last push's, -4 dB); one
/// PP sent none is an edit of its own and plays with this node's (-6 dB).
#[tokio::test]
async fn a_presentation_edited_under_pp_plays_with_the_gain_of_its_set() {
    use sp_core::audio_fx_profile::SETTING_AUDIO_FX_PROFILE;
    use sp_core::presentation_gain::SETTING_PRESENTATION_GAIN_DB;
    let state = test_state().await;
    let (copied, own) = (389_011, 389_012);
    for id in [copied, own] {
        sqlx::query(
            "INSERT INTO playlists (id, name, youtube_url, kind) \
             VALUES (?, ?, '', 'presentation')",
        )
        .bind(id)
        .bind(format!("pres{id}"))
        .execute(&state.pool)
        .await
        .unwrap();
    }
    let copy = PlaylistFx {
        gain_db: -9.0,
        eq: Vec::new(),
    };
    replace_profile(&state.pool, "pp", "pp", 1_000, -4.0, &[(copied, copy)], &[])
        .await
        .unwrap();
    for (key, value) in [
        (SETTING_AUDIO_FX_PROFILE, "pp"),
        (SETTING_PRESENTATION_GAIN_DB, "-6"),
    ] {
        crate::db::models::set_setting(&state.pool, key, value)
            .await
            .unwrap();
    }
    for id in [copied, own] {
        let (status, _) = send(
            &state,
            "PUT",
            &format!("/api/v1/playlists/{id}/audio?profile=pp"),
            r#"{"gain_db":-1,"eq":[]}"#,
        )
        .await;
        assert_eq!(status, StatusCode::NO_CONTENT);
    }
    assert_eq!(
        (
            global().slot(copied).read().1.gain_db,
            global().slot(own).read().1.gain_db
        ),
        (-5.0, -7.0)
    );
}
