use std::time::Duration;

use axum::Router;
use axum::body::Bytes;
use axum::http::{HeaderMap, Method, Request, StatusCode, header};
use axum::routing::{any, get};
use instant_acme::{BodyWrapper, HttpClient as _};

use super::{HttpClient, MAX_BODY, Reply, TIMEOUT};

/// A server on 127.0.0.1: `/echo` answers what it received, `/teapot` a 418,
/// `/moved` a redirect to `/echo`, `/limit` a body of exactly the limit,
/// `/big` one byte more, `/slow` nothing ever.
async fn server() -> String {
    async fn echo(method: Method, headers: HeaderMap, body: Bytes) -> String {
        let h = |name: header::HeaderName| {
            headers
                .get(name)
                .map(|v| v.to_str().unwrap().to_string())
                .unwrap_or_else(|| "-".into())
        };
        format!(
            "{method} | {} | {} | {} | {}",
            h(header::USER_AGENT),
            h(header::AUTHORIZATION),
            h(header::CONTENT_TYPE),
            String::from_utf8(body.to_vec()).unwrap()
        )
    }
    let app = Router::new()
        .route("/echo", any(echo))
        .route(
            "/teapot",
            get(|| async { (StatusCode::IM_A_TEAPOT, "short and stout") }),
        )
        .route(
            "/moved",
            get(|| async { (StatusCode::FOUND, [(header::LOCATION, "/echo")]) }),
        )
        .route("/limit", get(|| async { vec![b'x'; MAX_BODY] }))
        .route("/big", get(|| async { vec![b'x'; MAX_BODY + 1] }))
        .route("/slow", get(std::future::pending::<&'static str>));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    format!("http://{addr}")
}

async fn get_reply(http: &HttpClient, url: &str) -> Result<Reply, String> {
    http.send::<()>(Method::GET, url, "tok", None).await
}

#[tokio::test]
async fn a_send_carries_the_agent_the_token_and_the_json_body() {
    let base = server().await;
    let http = HttpClient::new();
    let agent = format!("SongPlayer/{}", sp_core::config::VERSION);
    let plain = get_reply(&http, &format!("{base}/echo")).await.unwrap();
    assert_eq!(plain.status, 200);
    assert_eq!(
        plain.snippet(),
        format!("GET | {agent} | Bearer tok | - | ")
    );
    let posted = http
        .send(
            Method::POST,
            &format!("{base}/echo"),
            "tok",
            Some(&serde_json::json!({"type": "TXT"})),
        )
        .await
        .unwrap();
    assert_eq!(
        posted.snippet(),
        format!("POST | {agent} | Bearer tok | application/json | {{\"type\":\"TXT\"}}")
    );
}

#[tokio::test]
async fn any_status_is_an_answer_and_a_redirect_is_not_followed() {
    let base = server().await;
    let http = HttpClient::new();
    let teapot = get_reply(&http, &format!("{base}/teapot")).await.unwrap();
    assert_eq!(
        (teapot.status, teapot.snippet().as_str()),
        (418, "short and stout")
    );
    let moved = get_reply(&http, &format!("{base}/moved")).await.unwrap();
    assert_eq!((moved.status, moved.body.len()), (302, 0));
}

#[tokio::test]
async fn an_exchange_is_bounded_in_size_and_in_time() {
    assert_eq!(TIMEOUT, Duration::from_secs(30));
    let base = server().await;
    let http = HttpClient::new();
    let whole = get_reply(&http, &format!("{base}/limit")).await.unwrap();
    assert_eq!(whole.body.len(), 1_048_576);
    assert_eq!(whole.snippet().len(), 200);
    assert_eq!(
        get_reply(&http, &format!("{base}/big")).await.unwrap_err(),
        "an answer over 1048576 bytes"
    );
    let hasty = HttpClient::with_timeout(Duration::from_millis(200));
    let error = get_reply(&hasty, &format!("{base}/slow"))
        .await
        .unwrap_err();
    assert!(error.contains(&format!("{base}/slow")), "{error}");
    assert!(error.contains("timed out"), "the cause is named: {error}");
}

#[tokio::test]
async fn a_failed_connection_names_the_url_and_its_cause_never_the_token() {
    let http = HttpClient::new();
    let error = http
        .send::<()>(Method::GET, "http://127.0.0.1:1/x", &"s".repeat(24), None)
        .await
        .unwrap_err();
    assert!(error.contains("http://127.0.0.1:1/x"), "{error}");
    assert!(error.contains("onnect"), "{error}");
    assert!(!error.contains(&"s".repeat(24)), "never the token");
}

#[tokio::test]
async fn the_acme_client_s_requests_go_through_it() {
    let base = server().await;
    let http = HttpClient::new();
    let request = Request::builder()
        .method(Method::POST)
        .uri(format!("{base}/echo"))
        .header(header::USER_AGENT, "acme")
        .header(header::CONTENT_TYPE, "application/jose+json")
        .body(BodyWrapper::from(b"{\"a\":1}".to_vec()))
        .unwrap();
    let mut answer = http.request(request).await.unwrap();
    assert_eq!(answer.parts.status, StatusCode::OK);
    assert!(answer.parts.headers.contains_key(header::CONTENT_LENGTH));
    let body = answer.body.into_bytes().await.unwrap();
    assert_eq!(
        String::from_utf8(body.to_vec()).unwrap(),
        "POST | acme | - | application/jose+json | {\"a\":1}"
    );
    let gone = Request::builder()
        .uri("http://127.0.0.1:1/directory")
        .body(BodyWrapper::default())
        .unwrap();
    let Err(error) = http.request(gone).await else {
        panic!("nothing listens there");
    };
    assert!(
        error.to_string().contains("http://127.0.0.1:1/directory"),
        "{error}"
    );
}
