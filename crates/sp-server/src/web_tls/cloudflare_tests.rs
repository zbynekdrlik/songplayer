use axum::Json;
use axum::http::StatusCode;
use axum::routing::{get, post};
use serde_json::{Value, json};

use super::*;

/// A token-shaped value (a literal would read as a leaked credential).
fn secret() -> String {
    "k".repeat(24)
}

#[test]
fn a_name_belongs_to_one_of_its_parent_zones() {
    assert_eq!(
        zone_candidates("_acme-challenge.sp.example.org"),
        vec![
            "_acme-challenge.sp.example.org",
            "sp.example.org",
            "example.org"
        ]
    );
    assert_eq!(zone_candidates("example.org"), vec!["example.org"]);
    assert!(zone_candidates("org").is_empty());
    assert!(zone_candidates("").is_empty());
    assert_eq!(API, "https://api.cloudflare.com/client/v4");
}

#[tokio::test]
async fn the_zone_the_records_and_their_removal() {
    let secret = secret();
    let (base, api) = double::start(&secret, &[("example.org", "zone-1")]).await;
    let http = HttpClient::new();
    let dns = Dns::new(&http, &base, &secret);
    assert_eq!(dns.zone_id("sp.example.org").await.unwrap(), "zone-1");
    let fqdn = "_acme-challenge.sp.example.org";
    assert!(dns.txt_records("zone-1", fqdn).await.unwrap().is_empty());
    let first = dns.add_txt("zone-1", fqdn, "value-1").await.unwrap();
    let second = dns.add_txt("zone-1", fqdn, "value-2").await.unwrap();
    assert_ne!(first, second);
    assert_eq!(
        dns.txt_records("zone-1", fqdn).await.unwrap(),
        vec![first.clone(), second.clone()]
    );
    // A record another client made at the same name is not ours.
    api.lock().unwrap().records.insert(
        "foreign".into(),
        (fqdn.into(), "other".into(), "certbot".into()),
    );
    assert_eq!(
        dns.txt_records("zone-1", fqdn).await.unwrap(),
        vec![first.clone(), second.clone()]
    );
    assert!(
        dns.txt_records("zone-1", "other.example.org")
            .await
            .unwrap()
            .is_empty()
    );
    dns.delete("zone-1", &first).await.unwrap();
    assert_eq!(dns.txt_records("zone-1", fqdn).await.unwrap(), vec![second]);
    assert_eq!(
        dns.delete("zone-1", &first).await.unwrap_err(),
        format!("Cloudflare DELETE /zones/zone-1/dns_records/{first}: HTTP 404: Record not found")
    );
    let calls = api.lock().unwrap().calls.clone();
    assert_eq!(calls[0], "GET /zones?name=sp.example.org");
    assert_eq!(calls[1], "GET /zones?name=example.org");
}

#[tokio::test]
async fn an_error_names_the_call_and_cloudflares_message_never_the_token() {
    let secret = secret();
    let (base, api) = double::start(&secret, &[("example.org", "zone-1")]).await;
    let http = HttpClient::new();
    let wrong = "w".repeat(24);
    let refused = Dns::new(&http, &base, &wrong);
    assert_eq!(
        refused.zone_id("sp.example.org").await.unwrap_err(),
        "Cloudflare GET /zones?name=sp.example.org: HTTP 403: Authentication error"
    );
    // An answer that quotes the header back.
    api.lock().unwrap().echo_the_token = true;
    assert_eq!(
        refused.zone_id("sp.example.org").await.unwrap_err(),
        "Cloudflare GET /zones?name=sp.example.org: HTTP 403: bad header Bearer ***"
    );
    let dns = Dns::new(&http, &base, &secret);
    assert_eq!(
        dns.zone_id("sp.other.org").await.unwrap_err(),
        "no Cloudflare zone for sp.other.org: the token must see its zone (Zone > DNS > Edit)"
    );
    api.lock().unwrap().fail = Some((500, "Internal error".into()));
    assert_eq!(
        dns.add_txt("zone-1", "x.example.org", "v")
            .await
            .unwrap_err(),
        "Cloudflare POST /zones/zone-1/dns_records: HTTP 500: Internal error"
    );
    // Nothing answers: the call and the transport error.
    let gone = Dns::new(&http, "http://127.0.0.1:1/client/v4", &secret);
    let error = gone.zone_id("sp.example.org").await.unwrap_err();
    assert!(
        error.starts_with("Cloudflare GET /zones?name=sp.example.org: "),
        "{error}"
    );
    assert!(error.contains("http://127.0.0.1:1"), "{error}");
    assert!(!error.contains(&secret), "never the token");
}

async fn serve(app: axum::Router) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    format!("http://{addr}")
}

#[tokio::test]
async fn a_success_needs_a_2xx_status_success_true_and_a_result() {
    let ok = |value: Value| move || async move { Json(value) };
    let app = axum::Router::new()
        .route(
            "/ok-false",
            get(ok(
                json!({"success": false, "errors": [], "result": {"id": "r1"}}),
            )),
        )
        .route(
            "/no-result",
            get(ok(json!({"success": true, "errors": null, "result": null}))),
        )
        .route(
            "/created",
            get(|| async {
                (
                    StatusCode::CREATED,
                    Json(json!({"success": true, "result": {"id": "r9"}})),
                )
            }),
        )
        .route(
            "/redirect",
            get(|| async {
                (
                    StatusCode::MULTIPLE_CHOICES,
                    Json(json!({"success": true, "result": {"id": "r3"}})),
                )
            }),
        )
        .route(
            "/plain",
            get(|| async { (StatusCode::BAD_GATEWAY, "gateway down") }),
        );
    let base = serve(app).await;
    let (http, secret) = (HttpClient::new(), secret());
    let dns = Dns::new(&http, &base, &secret);
    let read = |path: &'static str| {
        let dns = &dns;
        async move {
            dns.call::<Created>(Method::GET, path, None)
                .await
                .map(|created| created.id)
        }
    };
    let error = read("/ok-false").await.unwrap_err();
    assert!(
        error.starts_with("Cloudflare GET /ok-false: HTTP 200: {"),
        "{error}"
    );
    assert!(error.contains("\"success\":false"), "{error}");
    let error = read("/no-result").await.unwrap_err();
    assert!(
        error.starts_with("Cloudflare GET /no-result: HTTP 200: {"),
        "{error}"
    );
    assert_eq!(read("/created").await, Ok(Some("r9".to_string())));
    let error = read("/redirect").await.unwrap_err();
    assert!(error.contains("HTTP 300"), "{error}");
    assert_eq!(
        read("/plain").await.unwrap_err(),
        "Cloudflare GET /plain: HTTP 502: gateway down"
    );
}

#[tokio::test]
async fn a_created_record_without_an_id_is_an_error() {
    let app = axum::Router::new().route(
        "/zones/z/dns_records",
        post(|| async { Json(json!({"success": true, "result": {}})) }),
    );
    let base = serve(app).await;
    let (http, secret) = (HttpClient::new(), secret());
    assert_eq!(
        Dns::new(&http, &base, &secret)
            .add_txt("z", "x.example.org", "v")
            .await
            .unwrap_err(),
        "Cloudflare created a TXT record without an id"
    );
}
