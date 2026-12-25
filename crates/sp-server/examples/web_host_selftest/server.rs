//! The test's web server, and the trap that stands for SongPlayer's own port.
//! Both on loopback only.

use std::collections::VecDeque;
use std::net::Ipv4Addr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::extract::{Query, State, WebSocketUpgrade};
use axum::http::{StatusCode, header};
use axum::response::{Html, IntoResponse, Redirect, Response};
use axum::routing::{get, post};
use futures::StreamExt;
use serde_json::Value;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

#[derive(Clone, Default)]
pub struct Said(Arc<Mutex<VecDeque<(String, Value)>>>);

impl Said {
    fn add(&self, kind: String, value: Value) {
        let mut all = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        all.push_back((kind, value));
    }

    pub fn all(&self, kind: &str) -> Vec<Value> {
        let all = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let of = all.iter().filter(|(k, _)| k == kind);
        of.map(|(_, v)| v.clone()).collect()
    }

    pub fn clear(&self) {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
    }

    /// Wait for the last word of `kind` to be `want`; the last one.
    pub async fn until(&self, kind: &str, want: &Value) -> (bool, Option<Value>) {
        for _ in 0..200 {
            if self.all(kind).last() == Some(want) {
                return (true, Some(want.clone()));
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        (false, self.all(kind).pop())
    }
}

pub struct Server {
    pub port: u16,
    pub said: Said,
}

async fn listener() -> Result<(TcpListener, u16), String> {
    let l = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await;
    let l = l.map_err(|e| format!("a listener on loopback: {e}"))?;
    let port = l.local_addr().map_err(|e| e.to_string())?.port();
    Ok((l, port))
}

async fn say(State(said): State<Said>, body: String) {
    if let Ok(Value::Object(mut o)) = serde_json::from_str(&body) {
        let kind = o.remove("kind").unwrap_or_default();
        let value = o.remove("value").unwrap_or_default();
        said.add(kind.as_str().unwrap_or_default().to_string(), value);
    }
}

async fn socket(up: WebSocketUpgrade) -> Response {
    up.on_upgrade(|mut s| async move {
        let _ = s.send("hello".into()).await;
        let _ = s.recv().await;
    })
}

const BLUE: &str = "<!doctype html><body style='background:#2060c0'>";

fn file() -> Response {
    let head = [
        (header::CONTENT_TYPE, "application/zip"),
        (header::CONTENT_DISPOSITION, "attachment; filename=a.zip"),
    ];
    (head, "PK").into_response()
}

fn endless() -> Response {
    let first = futures::stream::once(async { Ok::<_, std::io::Error>(BLUE) });
    let body = Body::from_stream(first.chain(futures::stream::pending()));
    ([(header::CONTENT_TYPE, "text/html")], body).into_response()
}

#[derive(serde::Deserialize)]
struct To {
    u: String,
}

impl Server {
    pub async fn start() -> Result<Self, String> {
        let (l, port) = listener().await?;
        crate::network::SERVER.store(port, Ordering::Relaxed);
        let said = Said::default();
        let app =
            Router::new()
                .route("/form", get(|| async { Html(include_str!("form.html")) }))
                .route(
                    "/browser",
                    get(|| async { Html(include_str!("browser.html")) }),
                )
                .route("/tone", get(|| async { Html(include_str!("tone.html")) }))
                .route("/beat", get(|| async { Html(include_str!("beat.html")) }))
                .route("/count", get(|| async { Html(include_str!("count.html")) }))
                .route("/press", get(|| async { Html(include_str!("press.html")) }))
                .route("/reach", get(|| async { Html(include_str!("reach.html")) }))
                .route(
                    "/to",
                    get(|Query(to): Query<To>| async move {
                        Redirect::temporary(&to.u).into_response()
                    }),
                )
                // Says nothing, for ever.
                .route("/silent", get(std::future::pending::<Response>))
                // A file to save, and no answer at all.
                .route("/file", get(|| async { file() }))
                .route("/nothing", get(|| async { StatusCode::NO_CONTENT }))
                // Its first part comes, its end never.
                .route("/endless", get(|| async { endless() }))
                // Kept from its end by a picture.
                .route(
                    "/waiting",
                    get(|| async { Html(format!("{BLUE}<img src=/silent>")) }),
                )
                .route("/ws", get(socket))
                .route("/say", post(say))
                .with_state(said.clone());
        tokio::spawn(async move {
            if let Err(e) = axum::serve(l, app).await {
                println!("the test's server ended: {e}");
            }
        });
        Ok(Self { port, said })
    }
}

/// Counts who connects, and answers so that the visitor knows it got there.
pub struct Trap {
    pub port: u16,
    hits: Arc<AtomicU64>,
}

impl Trap {
    pub async fn start() -> Result<Self, String> {
        let (l, port) = listener().await?;
        let hits = Arc::new(AtomicU64::new(0));
        let count = hits.clone();
        tokio::spawn(async move {
            while let Ok((mut c, _)) = l.accept().await {
                count.fetch_add(1, Ordering::Relaxed);
                tokio::spawn(async move {
                    let mut head = [0u8; 2048];
                    let n = c.read(&mut head).await.unwrap_or(0);
                    println!("the trap: {}", String::from_utf8_lossy(&head[..n]).trim());
                    let answer =
                        "HTTP/1.1 200 OK\r\nContent-Length: 4\r\nConnection: close\r\n\r\ntrap";
                    let _ = c.write_all(answer.as_bytes()).await;
                });
            }
        });
        Ok(Self { port, hits })
    }

    pub fn hits(&self) -> u64 {
        self.hits.load(Ordering::Relaxed)
    }
}
