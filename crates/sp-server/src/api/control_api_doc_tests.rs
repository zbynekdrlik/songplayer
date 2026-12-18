//! #410: `docs/control-api.md` names only routes the router has, each with
//! its method, so the contract a controller is built on cannot drift.

/// The doc's routes: every table cell that starts with `` `METHOD /api/v1/``.
fn doc_routes(doc: &str) -> Vec<(String, String)> {
    doc.lines()
        .filter_map(|line| line.strip_prefix("| `"))
        .filter_map(|rest| rest.split_once('`').map(|(route, _)| route))
        .filter_map(|route| route.split_once(' '))
        .filter(|(_, path)| path.starts_with("/api/v1/"))
        .map(|(method, path)| (method.to_lowercase(), path.to_string()))
        .collect()
}

/// Whether the router source registers `path` with `method`.
fn routed(router: &str, method: &str, path: &str) -> bool {
    let quoted = format!("\"{path}\"");
    let call = format!("routing::{method}(");
    router.match_indices(&quoted).any(|(at, _)| {
        let after = &router[at + quoted.len()..];
        let end = after.find(".route(").unwrap_or(after.len());
        after[..end].contains(&call)
    })
}

#[test]
fn every_route_of_the_doc_is_in_the_router_with_its_method() {
    let doc = include_str!("../../../../docs/control-api.md").replace("\r\n", "\n");
    let router = include_str!("mod.rs").replace("\r\n", "\n");
    let routes = doc_routes(&doc);
    assert_eq!(routes.len(), 11, "{routes:?}");
    for (method, path) in &routes {
        assert!(routed(&router, method, path), "{method} {path}");
    }
}

#[test]
fn a_wrong_method_or_an_unknown_route_is_seen() {
    let router = "        .route(\n            \"/api/v1/x\",\n            axum::routing::put(a::b),\n        )\n        .route(\"/api/v1/y\", axum::routing::get(c::d))\n";
    assert!(routed(router, "put", "/api/v1/x"));
    assert!(!routed(router, "post", "/api/v1/x"));
    assert!(routed(router, "get", "/api/v1/y"));
    assert!(!routed(router, "get", "/api/v1/z"));
    // A method of the NEXT route never counts for this one.
    assert!(!routed(router, "get", "/api/v1/x"));
    let doc = "| `GET /api/v1/a` | x |\n| `PUT /api/v1/b/{id}` | y |\n| `GET /elsewhere` | z |\n| other |\n";
    assert_eq!(
        doc_routes(doc),
        [
            ("get".to_string(), "/api/v1/a".to_string()),
            ("put".to_string(), "/api/v1/b/{id}".to_string()),
        ]
    );
}
