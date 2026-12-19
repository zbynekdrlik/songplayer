//! #357: the supervisor's routes: a re-init asked through the control, its
//! status, `503` without the NDI SDK (every test binary: no library is ever
//! opened here) or once stopped.

use axum::body::Body;
use axum::http::{Request, StatusCode};
use tower::ServiceExt;

use super::{reinit, status};
use crate::api::routes::tests::{app, test_state};
use crate::playback::ndi_runtime::run::RuntimeControl;

#[test]
fn a_reinit_is_asked_through_the_control_and_answers_its_status() {
    let control = RuntimeControl::new();
    let (code, body) = reinit(Some(&control)).expect("accepted");
    assert_eq!(code, StatusCode::ACCEPTED);
    assert_eq!(body.0.state, "starting");
    assert_eq!(
        control.wait_request(),
        Some("api".to_string()),
        "the request is the supervisor's"
    );
}

#[test]
fn no_control_or_a_stopped_one_is_503() {
    assert_eq!(reinit(None).err(), Some(StatusCode::SERVICE_UNAVAILABLE));
    assert_eq!(status(None).err(), Some(StatusCode::SERVICE_UNAVAILABLE));
    let control = RuntimeControl::new();
    control.stop();
    assert_eq!(
        reinit(Some(&control)).err(),
        Some(StatusCode::SERVICE_UNAVAILABLE)
    );
    assert_eq!(
        status(Some(&control)).map(|j| j.0.state).ok(),
        Some("starting")
    );
}

#[tokio::test]
async fn the_routes_answer_503_without_the_ndi_sdk() {
    let state = test_state().await;
    for req in [
        Request::post("/api/v1/program/ndi-reinit")
            .body(Body::empty())
            .unwrap(),
        Request::get("/api/v1/program/ndi-runtime")
            .body(Body::empty())
            .unwrap(),
    ] {
        let resp = app(state.clone()).oneshot(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::SERVICE_UNAVAILABLE);
    }
}
