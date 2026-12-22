//! #403: the outputs' gain and NDI's through `PATCH /api/v1/settings` (the
//! real router): stored and read back, a value out of range or no number
//! refuses the whole PATCH (400, nothing written).

use axum::http::StatusCode;
use sp_core::config::SETTING_AUDIO_OUTPUTS;
use sp_core::output_gain::SETTING_PROGRAM_NDI_GAIN_DB;

use super::tests::{body, patch, stored};
use crate::api::routes::tests::test_state;

const WITH_GAIN: &str =
    r#"[{"id":"out-1","name":"a","type":"vban","gain_db":-20.5,"vban":{"host":"h","port":6980}}]"#;

#[tokio::test]
async fn an_outputs_gain_is_stored_and_read_back() {
    let state = test_state().await;
    let (status, _) = patch(&state, &body(&[(SETTING_AUDIO_OUTPUTS, WITH_GAIN)])).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert_eq!(
        stored(&state.pool, SETTING_AUDIO_OUTPUTS).await.unwrap(),
        r#"[{"id":"out-1","name":"a","type":"vban","enabled":true,"rate":"network","delay_ms":85,"gain_db":-20.5,"vban":{"host":"h","port":6980,"stream_name":"sp-program","format":"int24"}}]"#
    );
    let read = crate::playback::audio_out_config::load(&state.pool)
        .await
        .unwrap();
    assert_eq!(read.entries[0].gain_db, -20.5);
}

#[tokio::test]
async fn an_outputs_gain_out_of_range_or_no_number_is_refused() {
    let state = test_state().await;
    for (gain, why) in [
        (
            "12.5",
            "entry 1 (id out-1): gain_db must be a number from -60 to +12 dB",
        ),
        (
            "-61",
            "entry 1 (id out-1): gain_db must be a number from -60 to +12 dB",
        ),
        (r#""-6""#, "entry 1 (id out-1): gain_db has the wrong type"),
    ] {
        let list = format!(
            r#"[{{"id":"out-1","name":"a","type":"vban","gain_db":{gain},"vban":{{"host":"h","port":6980}}}}]"#
        );
        let (status, text) = patch(&state, &body(&[(SETTING_AUDIO_OUTPUTS, &list)])).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{gain}");
        assert_eq!(text, why, "{gain}");
        assert_eq!(stored(&state.pool, SETTING_AUDIO_OUTPUTS).await, None);
    }
}

#[tokio::test]
async fn the_ndi_gain_is_checked_and_stored() {
    let state = test_state().await;
    let (status, _) = patch(&state, &body(&[(SETTING_PROGRAM_NDI_GAIN_DB, " -12 ")])).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert_eq!(
        stored(&state.pool, SETTING_PROGRAM_NDI_GAIN_DB)
            .await
            .as_deref(),
        Some("-12")
    );
    for bad in ["13", "abc"] {
        let (status, text) = patch(&state, &body(&[(SETTING_PROGRAM_NDI_GAIN_DB, bad)])).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{bad}");
        assert_eq!(
            text,
            "program_ndi_gain_db must be a number of dB from -60 to 12"
        );
    }
    assert_eq!(
        stored(&state.pool, SETTING_PROGRAM_NDI_GAIN_DB)
            .await
            .as_deref(),
        Some("-12"),
        "nothing written"
    );
}
