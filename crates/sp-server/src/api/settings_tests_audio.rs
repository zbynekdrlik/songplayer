//! #233: `audio_outputs` / `audio_network_rate` through `PATCH /api/v1/settings`
//! (the real router): a good list is stored normalized, a bad one refuses the
//! whole PATCH (400, the reason names the entry and the field, nothing
//! written), the network rate is checked.

use axum::http::StatusCode;
use sp_core::config::{SETTING_AUDIO_NETWORK_RATE, SETTING_AUDIO_OUTPUTS, SETTING_GEMINI_MODEL};

use super::tests::{body, patch, stored};
use crate::api::routes::tests::test_state;

const ONE: &str = r#"[{"id":"out-1","name":"a","type":"vban","vban":{"host":"h","port":6980}}]"#;

#[tokio::test]
async fn a_valid_list_is_stored_normalized_with_its_defaults() {
    let state = test_state().await;
    let (status, _) = patch(&state, &body(&[(SETTING_AUDIO_OUTPUTS, ONE)])).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert_eq!(
        stored(&state.pool, SETTING_AUDIO_OUTPUTS).await.unwrap(),
        r#"[{"id":"out-1","name":"a","type":"vban","enabled":true,"rate":"network","delay_ms":85,"vban":{"host":"h","port":6980,"stream_name":"sp-program","format":"int24"}}]"#
    );
}

/// #289 step 4 (M1): a dashboard tab of the version before saves the key it
/// loaded. Its list lost the flag of an unsettled output, so nothing of it may
/// be taken: the PATCH is refused whole, with what to do.
#[tokio::test]
async fn a_tab_of_the_version_before_is_refused_and_moves_no_output() {
    let state = test_state().await;
    let moved = ONE.replace(
        "\"type\"",
        "\"hand_off_delay\":true,\"delay_ms\":0,\"type\"",
    );
    for (key, value) in [
        ("audio_outputs", ONE),
        ("audio_outputs_stamp", &moved),
        ("audio_low_latency", "true"),
    ] {
        crate::db::models::set_setting(&state.pool, key, value)
            .await
            .unwrap();
    }
    for (key, value) in [("audio_outputs", ONE), ("audio_low_latency", "false")] {
        let (status, text) =
            patch(&state, &body(&[(key, value), (SETTING_GEMINI_MODEL, "m")])).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{key}");
        assert_eq!(
            text,
            format!(
                "{key} is kept as it was for older versions of SongPlayer and is not written any more: reload the page (the outputs are in audio_outputs_stamp)"
            )
        );
    }
    let now = async |key| stored(&state.pool, key).await;
    assert_eq!(now("audio_outputs").await.unwrap(), ONE);
    assert_eq!(now("audio_outputs_stamp").await.unwrap(), moved);
    assert_eq!(now("audio_low_latency").await.unwrap(), "true");
    assert_eq!(now(SETTING_GEMINI_MODEL).await, None);
}

/// The new key's presence says the move ran, so a list written before it would
/// lose the outputs of the box for good.
#[tokio::test]
async fn a_list_is_refused_while_the_old_one_is_not_moved_yet() {
    let state = test_state().await;
    for (key, value) in [("audio_outputs", ONE), ("vban_targets", "h:6980")] {
        crate::db::models::set_setting(&state.pool, key, value)
            .await
            .unwrap();
        let (status, text) = patch(&state, &body(&[("audio_outputs_stamp", "[]")])).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{key}");
        assert_eq!(
            text,
            "the stored outputs are still being moved to audio_outputs_stamp: try again in a few seconds"
        );
        assert_eq!(stored(&state.pool, "audio_outputs_stamp").await, None);
        sqlx::query("DELETE FROM settings WHERE key = ?")
            .bind(key)
            .execute(&state.pool)
            .await
            .unwrap();
    }
}

#[tokio::test]
async fn a_bad_list_refuses_the_whole_patch_and_writes_nothing() {
    let state = test_state().await;
    let bad = r#"[{"id":"out-1","name":"a","type":"vban","vban":{"host":"h","port":0}}]"#;
    let (status, text) = patch(
        &state,
        &body(&[
            (SETTING_AUDIO_OUTPUTS, bad),
            (SETTING_GEMINI_MODEL, "model-x"),
        ]),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(text, "entry 1 (id out-1): vban.port must be 1-65535");
    assert_eq!(stored(&state.pool, SETTING_AUDIO_OUTPUTS).await, None);
    assert_eq!(
        stored(&state.pool, SETTING_GEMINI_MODEL).await,
        None,
        "nothing written"
    );
}

#[tokio::test]
async fn a_type_error_names_the_field_never_the_value() {
    let state = test_state().await;
    let bad =
        r#"[{"id":"out-1","name":"a","type":"vban","vban":{"host":"h","port":"secret-ish-text"}}]"#;
    let (status, text) = patch(&state, &body(&[(SETTING_AUDIO_OUTPUTS, bad)])).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(!text.contains("secret-ish"), "no echo of the input");
    assert_eq!(text, "entry 1 (id out-1): vban.port has the wrong type");
}

#[tokio::test]
async fn the_network_rate_is_checked() {
    let state = test_state().await;
    let (status, _) = patch(&state, &body(&[(SETTING_AUDIO_NETWORK_RATE, "96000")])).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert_eq!(
        stored(&state.pool, SETTING_AUDIO_NETWORK_RATE)
            .await
            .unwrap(),
        "96000"
    );
    let (status, text) = patch(&state, &body(&[(SETTING_AUDIO_NETWORK_RATE, "32000")])).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(text.starts_with("audio_network_rate must be one of"));
    assert_eq!(
        stored(&state.pool, SETTING_AUDIO_NETWORK_RATE)
            .await
            .unwrap(),
        "96000",
        "the refused value wrote nothing"
    );
}

/// #233 lane 3: an ASIO entry through the real router — stored normalized;
/// a second entry on the same driver refuses the whole PATCH.
#[tokio::test]
async fn an_asio_entry_is_stored_and_one_driver_twice_is_refused() {
    let state = test_state().await;
    let dvs = r#"{"id":"out-2","name":"DVS","type":"asio","asio":{"driver":"Dante Virtual Soundcard (x64)","channels":[0,1]}}"#;
    let one = format!("[{dvs}]");
    let (status, _) = patch(&state, &body(&[(SETTING_AUDIO_OUTPUTS, &one)])).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let normalized = r#"[{"id":"out-2","name":"DVS","type":"asio","enabled":true,"rate":"network","delay_ms":85,"asio":{"driver":"Dante Virtual Soundcard (x64)","channels":[0,1]}}]"#;
    assert_eq!(
        stored(&state.pool, SETTING_AUDIO_OUTPUTS).await.unwrap(),
        normalized
    );
    let twice = format!("[{dvs},{}]", dvs.replace("out-2", "out-3"));
    let (status, text) = patch(&state, &body(&[(SETTING_AUDIO_OUTPUTS, &twice)])).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        text,
        "entry 2 (id out-3): asio.driver is already used by an earlier ASIO entry (a driver takes one client)"
    );
    assert_eq!(
        stored(&state.pool, SETTING_AUDIO_OUTPUTS).await.unwrap(),
        normalized,
        "the refused list wrote nothing"
    );
}

/// #355: `audio_fx_profile` takes `snv`, `pp` or `""` only (stored lower
/// case); anything else refuses the whole PATCH and writes nothing.
#[tokio::test]
async fn the_playlist_sound_profile_takes_snv_pp_or_blank_only() {
    use sp_core::audio_fx_profile::SETTING_AUDIO_FX_PROFILE;
    let state = test_state().await;
    let (status, _) = patch(&state, &body(&[(SETTING_AUDIO_FX_PROFILE, " PP ")])).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert_eq!(
        stored(&state.pool, SETTING_AUDIO_FX_PROFILE).await.unwrap(),
        "pp"
    );
    let (status, text) = patch(
        &state,
        &body(&[
            (SETTING_AUDIO_FX_PROFILE, "joint"),
            (SETTING_GEMINI_MODEL, "model-x"),
        ]),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(text, "audio_fx_profile must be snv or pp");
    assert_eq!(
        stored(&state.pool, SETTING_AUDIO_FX_PROFILE).await.unwrap(),
        "pp",
        "the refused value wrote nothing"
    );
    assert_eq!(stored(&state.pool, SETTING_GEMINI_MODEL).await, None);
}

/// #389: the global presentation gain takes blank or a gain in the limits;
/// anything else refuses the whole PATCH and writes nothing.
#[tokio::test]
async fn the_presentation_gain_is_checked() {
    use sp_core::presentation_gain::SETTING_PRESENTATION_GAIN_DB;
    let state = test_state().await;
    let (status, _) = patch(&state, &body(&[(SETTING_PRESENTATION_GAIN_DB, " -6 ")])).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert_eq!(
        stored(&state.pool, SETTING_PRESENTATION_GAIN_DB)
            .await
            .as_deref(),
        Some("-6")
    );
    let (status, text) = patch(&state, &body(&[(SETTING_PRESENTATION_GAIN_DB, "-40")])).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(text.contains(SETTING_PRESENTATION_GAIN_DB), "{text}");
    assert_eq!(
        stored(&state.pool, SETTING_PRESENTATION_GAIN_DB)
            .await
            .as_deref(),
        Some("-6"),
        "nothing written"
    );
}

/// #389 review: a change of the global presentation gain asks the push to
/// PP's peer to send again: the push's body carries it
/// (`peer::playlist_fx_push::push_once`). Counted on this test's thread
/// (`changes`), never waited on: the push's one wake-up is shared by every
/// test of the process.
#[tokio::test]
async fn a_presentation_gain_change_asks_for_a_push() {
    use sp_core::presentation_gain::SETTING_PRESENTATION_GAIN_DB;
    let state = test_state().await;
    let before = crate::peer::playlist_fx_push::changes();
    let (status, _) = patch(&state, &body(&[(SETTING_PRESENTATION_GAIN_DB, "-3")])).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert_eq!(
        crate::peer::playlist_fx_push::changes(),
        before + 1,
        "the push was asked to send again"
    );
    let (status, _) = patch(&state, &body(&[("gemini_model", "m2")])).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert_eq!(
        crate::peer::playlist_fx_push::changes(),
        before + 1,
        "another setting asks for none"
    );
}

/// #364: the AirPlay settings go through their check: stored clean, a bad
/// value refuses the whole PATCH with nothing written.
#[tokio::test]
async fn the_airplay_settings_are_checked() {
    use sp_core::screen_share_airplay::{
        SETTING_AIRPLAY_ENABLED, SETTING_AIRPLAY_NAME, SETTING_AIRPLAY_PIN,
    };
    let state = test_state().await;
    let (status, _) = patch(
        &state,
        &body(&[
            (SETTING_AIRPLAY_ENABLED, " True "),
            (SETTING_AIRPLAY_NAME, " Sála "),
            (SETTING_AIRPLAY_PIN, "0719"),
        ]),
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    for (key, want) in [
        (SETTING_AIRPLAY_ENABLED, "true"),
        (SETTING_AIRPLAY_NAME, "Sála"),
        (SETTING_AIRPLAY_PIN, "0719"),
    ] {
        assert_eq!(
            stored(&state.pool, key).await.as_deref(),
            Some(want),
            "{key}"
        );
    }
    let (status, text) = patch(
        &state,
        &body(&[(SETTING_AIRPLAY_NAME, "Iná"), (SETTING_AIRPLAY_PIN, "12")]),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(text.contains(SETTING_AIRPLAY_PIN), "{text}");
    assert_eq!(
        stored(&state.pool, SETTING_AIRPLAY_NAME).await.as_deref(),
        Some("Sála"),
        "nothing written"
    );
}

/// #364 round 5 (ROZHODNUTÉ): AirPlay on with no PIN gets one made in the
/// same PATCH, so the page reads it back with its save.
#[tokio::test]
async fn airplay_on_with_no_pin_gets_one_made_in_the_same_patch() {
    use sp_core::screen_share_airplay::{SETTING_AIRPLAY_ENABLED, SETTING_AIRPLAY_PIN};
    let four_digits = |p: Option<String>| {
        p.is_some_and(|p| p.len() == 4 && p.bytes().all(|b| b.is_ascii_digit()))
    };
    // switched on with a blank PIN
    let state = test_state().await;
    let (status, _) = patch(
        &state,
        &body(&[(SETTING_AIRPLAY_ENABLED, "true"), (SETTING_AIRPLAY_PIN, "")]),
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert!(four_digits(stored(&state.pool, SETTING_AIRPLAY_PIN).await));
    // switched on with no PIN sent and none stored
    let state = test_state().await;
    let (status, _) = patch(&state, &body(&[(SETTING_AIRPLAY_ENABLED, "true")])).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert!(four_digits(stored(&state.pool, SETTING_AIRPLAY_PIN).await));
    // already on, the PIN blanked
    let (status, _) = patch(&state, &body(&[(SETTING_AIRPLAY_PIN, " ")])).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert!(four_digits(stored(&state.pool, SETTING_AIRPLAY_PIN).await));
}

#[tokio::test]
async fn a_typed_pin_is_kept_and_off_with_a_blank_pin_stays_blank() {
    use sp_core::screen_share_airplay::{SETTING_AIRPLAY_ENABLED, SETTING_AIRPLAY_PIN};
    let state = test_state().await;
    patch(
        &state,
        &body(&[
            (SETTING_AIRPLAY_ENABLED, "true"),
            (SETTING_AIRPLAY_PIN, "0719"),
        ]),
    )
    .await;
    assert_eq!(
        stored(&state.pool, SETTING_AIRPLAY_PIN).await.as_deref(),
        Some("0719")
    );
    patch(
        &state,
        &body(&[
            (SETTING_AIRPLAY_ENABLED, "false"),
            (SETTING_AIRPLAY_PIN, ""),
        ]),
    )
    .await;
    assert_eq!(
        stored(&state.pool, SETTING_AIRPLAY_PIN).await.as_deref(),
        Some("")
    );
}

/// #364 round 5: the PIN made in the PATCH is one of its writes, asked of
/// the maker only when AirPlay stays on with no PIN after a PATCH that
/// touches AirPlay.
#[tokio::test]
async fn the_made_pin_is_one_of_the_patchs_writes() {
    use std::collections::HashMap;

    use sp_core::config::SETTING_GEMINI_MODEL;
    use sp_core::screen_share_airplay::{SETTING_AIRPLAY_ENABLED, SETTING_AIRPLAY_PIN};

    use super::prepare_with;
    let map = |pairs: &[(&str, &str)]| -> HashMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    };
    let writes = |pairs: &[(&str, &str)]| -> Vec<(String, String)> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    };
    let state = test_state().await;
    let pool = &state.pool;
    let never = || -> String { panic!("no PIN is to be made") };
    // switched on with a blank PIN: the made one replaces the blank
    let w = prepare_with(
        pool,
        &map(&[
            (SETTING_AIRPLAY_ENABLED, "true"),
            (SETTING_AIRPLAY_PIN, " "),
        ]),
        || "4826".into(),
    )
    .await
    .unwrap();
    assert_eq!(
        w,
        writes(&[
            (SETTING_AIRPLAY_ENABLED, "true"),
            (SETTING_AIRPLAY_PIN, "4826")
        ])
    );
    // a typed PIN, or AirPlay off: nothing made
    let w = prepare_with(
        pool,
        &map(&[
            (SETTING_AIRPLAY_ENABLED, "true"),
            (SETTING_AIRPLAY_PIN, "0719"),
        ]),
        never,
    )
    .await
    .unwrap();
    assert_eq!(
        w,
        writes(&[
            (SETTING_AIRPLAY_ENABLED, "true"),
            (SETTING_AIRPLAY_PIN, "0719")
        ])
    );
    let w = prepare_with(pool, &map(&[(SETTING_AIRPLAY_PIN, "")]), never)
        .await
        .unwrap();
    assert_eq!(w, writes(&[(SETTING_AIRPLAY_PIN, "")]));
    // AirPlay stored on with no PIN: only a PATCH that touches AirPlay
    // makes one
    crate::db::models::set_setting(pool, SETTING_AIRPLAY_ENABLED, "true")
        .await
        .unwrap();
    let w = prepare_with(pool, &map(&[(SETTING_GEMINI_MODEL, "m")]), never)
        .await
        .unwrap();
    assert_eq!(w, writes(&[(SETTING_GEMINI_MODEL, "m")]));
    let w = prepare_with(pool, &map(&[(SETTING_AIRPLAY_PIN, "")]), || "1357".into())
        .await
        .unwrap();
    assert_eq!(w, writes(&[(SETTING_AIRPLAY_PIN, "1357")]));
    // a stored PIN is kept when only the switch is sent
    crate::db::models::set_setting(pool, SETTING_AIRPLAY_PIN, "2468")
        .await
        .unwrap();
    let w = prepare_with(pool, &map(&[(SETTING_AIRPLAY_ENABLED, "true")]), never)
        .await
        .unwrap();
    assert_eq!(w, writes(&[(SETTING_AIRPLAY_ENABLED, "true")]));
}

/// #364 round 6: a PATCH's writes are ONE transaction — a write that fails
/// leaves none of the others (so the switch is never stored without the PIN
/// made with it).
#[tokio::test]
async fn a_patch_whose_write_fails_stores_none_of_its_keys() {
    use sp_core::screen_share_airplay::{SETTING_AIRPLAY_ENABLED, SETTING_AIRPLAY_PIN};
    let state = test_state().await;
    sqlx::query(
        "CREATE TRIGGER refuse_zz BEFORE INSERT ON settings WHEN NEW.key = 'zz_refused' \
         BEGIN SELECT RAISE(ABORT, 'refused'); END",
    )
    .execute(&state.pool)
    .await
    .unwrap();
    let (status, _) = patch(
        &state,
        &body(&[(SETTING_AIRPLAY_ENABLED, "true"), ("zz_refused", "x")]),
    )
    .await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(stored(&state.pool, SETTING_AIRPLAY_ENABLED).await, None);
    assert_eq!(stored(&state.pool, SETTING_AIRPLAY_PIN).await, None);
}

#[tokio::test]
async fn a_name_only_patch_makes_no_pin() {
    use std::collections::HashMap;

    use sp_core::screen_share_airplay::{SETTING_AIRPLAY_ENABLED, SETTING_AIRPLAY_NAME};

    use super::prepare_with;
    let state = test_state().await;
    crate::db::models::set_setting(&state.pool, SETTING_AIRPLAY_ENABLED, "true")
        .await
        .unwrap();
    let sent: HashMap<String, String> = [(SETTING_AIRPLAY_NAME.to_string(), "Sála".to_string())]
        .into_iter()
        .collect();
    let w = prepare_with(&state.pool, &sent, || -> String {
        panic!("a rename makes no PIN")
    })
    .await
    .unwrap();
    assert_eq!(w, [(SETTING_AIRPLAY_NAME.to_string(), "Sála".to_string())]);
}

/// #382: the check of a Dante output's adapter name reads the stored outputs;
/// it runs for the outputs alone, whatever text another setting holds.
#[tokio::test]
async fn only_the_outputs_are_checked_for_a_dante_adapters_name() {
    let text = r#"[{"id":"out-4","name":"Dante","type":"dante","dante":{"device":"songplayer-snv","ip":"10.77.7.21","nic":"Dante70"}}]"#;
    let read = crate::playback::audio_out_config::parse_stored(Some(text)).entries;
    assert_eq!(read[0].dante.as_ref().unwrap().nic(), Some("Dante70"));
    let state = test_state().await;
    state.pool.close().await;
    let refused = crate::dante_guard::check_names(&state.pool, text).await;
    assert!(refused.is_err(), "the check reads the stored outputs");
    let sent = std::collections::HashMap::from([(SETTING_GEMINI_MODEL.into(), text.into())]);
    let writes = crate::api::settings::prepare(&state.pool, &sent).await;
    assert_eq!(
        writes,
        Ok(vec![(SETTING_GEMINI_MODEL.to_string(), text.to_string())])
    );
}
