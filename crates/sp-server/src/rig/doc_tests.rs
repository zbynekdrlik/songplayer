//! #405: `docs/rig-service.md` is what dcontroller's side reads: its three
//! tables are the routes the router serves, the status' keys and the
//! config's fields with their types and ranges.

use axum::body::Body;
use axum::http::{Request, StatusCode};
use tower::ServiceExt;

use super::config::tests::{TWO_OUTPUTS, stored};
use super::config::tree;
use super::tree::{Kind, Node};
use crate::api::routes::tests::test_state;

fn doc() -> String {
    include_str!("../../../../docs/rig-service.md").replace("\r\n", "\n")
}

/// The rows of the table under `## <section>`: the first cell's code and
/// the second cell.
fn rows(doc: &str, section: &str) -> Vec<(String, String)> {
    let start = doc.find(&format!("\n## {section}\n")).unwrap();
    let body = &doc[start + 4..];
    let body = &body[..body.find("\n## ").unwrap_or(body.len())];
    body.lines()
        .filter_map(|line| line.strip_prefix("| `"))
        .map(|line| {
            let (first, rest) = line.split_once("` | ").unwrap();
            let second = rest.split(" |").next().unwrap();
            (first.to_string(), second.to_string())
        })
        .collect()
}

#[tokio::test]
async fn every_route_of_the_doc_answers_and_beats_the_pages_fallback() {
    let dist = tempfile::tempdir().unwrap();
    std::fs::write(dist.path().join("index.html"), "<html>the page</html>").unwrap();
    let app = crate::api::router(test_state().await, Some(dist.path().to_path_buf()));
    let ask = |method: String, path: String| {
        let app = app.clone();
        async move {
            let req = Request::builder().method(&*method).uri(&*path);
            let resp = app.oneshot(req.body(Body::empty()).unwrap()).await.unwrap();
            let status = resp.status();
            let body = axum::body::to_bytes(resp.into_body(), 1 << 20).await;
            (status, String::from_utf8(body.unwrap().to_vec()).unwrap())
        }
    };
    // The fallback works: an unknown path is the page.
    let (_, page) = ask("GET".into(), "/api/nothing".into()).await;
    assert!(page.contains("the page"));

    let routes = rows(&doc(), "Routes");
    let named: Vec<&str> = routes.iter().map(|(route, _)| route.as_str()).collect();
    assert_eq!(
        named,
        [
            "GET /api/status",
            "GET /api/config",
            "PUT /api/config",
            "GET /api/schema",
            "GET /api/sources",
            "PUT /api/state",
        ]
    );
    for route in named {
        let (method, path) = route.split_once(' ').unwrap();
        let (status, body) = ask(method.into(), path.into()).await;
        let expected = match route {
            "PUT /api/config" => StatusCode::PRECONDITION_FAILED,
            "PUT /api/state" => StatusCode::BAD_REQUEST,
            _ => StatusCode::OK,
        };
        assert_eq!(status, expected, "{route}: {body}");
        assert!(body.starts_with('{'), "{route}: {body}");
    }
}

#[test]
fn the_docs_status_keys_are_the_statuss() {
    let status = super::status::status(super::status::Facts::default());
    let json: serde_json::Value = serde_json::to_value(status).unwrap();
    let mut served: Vec<String> = json.as_object().unwrap().keys().cloned().collect();
    let mut named: Vec<String> = rows(&doc(), "Status").into_iter().map(|r| r.0).collect();
    served.sort();
    named.sort();
    assert_eq!(named, served);
}

/// A field as the doc's table writes it.
fn takes(kind: &Kind) -> String {
    match kind {
        Kind::Bool => "boolean".to_string(),
        Kind::Number {
            min,
            max,
            whole,
            unit,
        } => {
            let word = if *whole { "integer" } else { "number" };
            format!("{word}, {min} to {max} {unit}")
        }
        Kind::Choice(words) => format!("one of {}", words.join(", ")),
        Kind::ReadOnly => "string, read only".to_string(),
    }
}

fn fields(node: &Node, path: &str, out: &mut Vec<(String, String)>) {
    match node {
        Node::Field(f) => out.push((path.to_string(), takes(&f.kind))),
        Node::Group { members, .. } => {
            for (key, member) in members {
                let key = if path == "audio_outputs" { "<id>" } else { key };
                let at = if path.is_empty() {
                    key.to_string()
                } else {
                    format!("{path}.{key}")
                };
                fields(member, &at, out);
            }
        }
    }
}

#[test]
fn the_docs_config_fields_are_the_configs_with_their_ranges() {
    let mut served = Vec::new();
    fields(
        &tree(&stored(&[("audio_outputs_stamp", TWO_OUTPUTS)])),
        "",
        &mut served,
    );
    let mut once: Vec<(String, String)> = Vec::new();
    for field in served {
        if !once.contains(&field) {
            once.push(field);
        }
    }
    assert_eq!(rows(&doc(), "Config"), once);
}
