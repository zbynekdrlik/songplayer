//! Tests of the files for a page (#415), through the router.

use axum::http::Request;
use http_body_util::BodyExt;
use sp_core::web_page::WebPage;
use sp_web::ask::Question;
use tower::ServiceExt;

use super::*;
use crate::api::routes::tests::test_state;
use crate::presentation::store;
use crate::web_host::client::InHand;
use crate::web_host::stored;
use crate::web_host::tests::SHOWS_PAGES;

struct Rig {
    state: AppState,
    at: (i64, i64),
    page: i64,
    hand: InHand,
    dir: tempfile::TempDir,
}

/// A page that asks for files, question 1.
async fn rig() -> Rig {
    SHOWS_PAGES.set(true);
    let state = test_state().await;
    let id = store::create(&state.pool, "a").await.unwrap();
    let page = WebPage {
        url: "https://p.sk/".into(),
        ..WebPage::default()
    };
    let added = store::add_web_page(&state.pool, id, "t", &page, 0).await;
    let item = added.unwrap().0;
    let found = stored::of_item(&state.pool, id, item).await;
    let (page, settings) = found.unwrap().unwrap();
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("old"), "x").unwrap();
    state.web_host.files_in(dir.path().join("web-uploads"));
    let hand = state.web_host.take(page, &settings, true).unwrap();
    let any = Question::file(true, Vec::<String>::new());
    state.web_host.ask_for_test(page, 1, any);
    Rig {
        at: (id, item),
        state,
        page,
        hand,
        dir,
    }
}

impl Rig {
    fn path(&self, query: &str) -> String {
        let (id, item) = self.at;
        format!("/api/v1/presentations/{id}/items/{item}/web-page/files?{query}")
    }

    async fn send(&self, request: Request<Body>) -> (StatusCode, String) {
        let app = crate::api::router(self.state.clone(), None);
        let answer = app.oneshot(request).await.unwrap();
        let status = answer.status();
        let body = answer.into_body().collect().await.unwrap().to_bytes();
        (status, String::from_utf8(body.to_vec()).unwrap())
    }

    async fn post(&self, query: &str, body: impl Into<Body>) -> (StatusCode, String) {
        let request = Request::post(self.path(query)).header("host", "box:8920");
        self.send(request.body(body.into()).unwrap()).await
    }

    /// The files of question 1.
    fn files(&self) -> Vec<String> {
        let dir = self.dir.path().join("web-uploads").join("1");
        let Ok(all) = std::fs::read_dir(dir) else {
            return Vec::new();
        };
        let name = |f: std::io::Result<std::fs::DirEntry>| f.unwrap().file_name();
        let mut all: Vec<_> = all.map(name).map(|n| n.into_string().unwrap()).collect();
        all.sort();
        all
    }
}

fn parts(count: usize) -> Body {
    let part = || Ok::<_, std::io::Error>(vec![7u8; 1000]);
    Body::from_stream(futures::stream::iter((0..count).map(move |_| part())))
}

#[tokio::test]
async fn a_file_comes_whole_and_its_number_answers_the_question() {
    let rig = rig().await;
    let all: Vec<u8> = (0..300_000u32).map(|n| n as u8).collect();
    let (status, body) = rig.post("ask=1&name=Moja%20fotka.JPG", all.clone()).await;
    assert_eq!((status, &*body), (StatusCode::OK, r#"{"file":1}"#));
    let (status, body) = rig.post("ask=1", Body::empty()).await;
    assert_eq!((status, &*body), (StatusCode::OK, r#"{"file":2}"#));
    assert_eq!(rig.files(), ["subor-1.jpg", "subor-2"]);
    let path = rig.dir.path().join("web-uploads").join("1");
    assert!(std::fs::read(path.join("subor-1.jpg")).unwrap() == all);
    assert!(rig.hand.answer_files(1, &[1, 2]));
    let (status, body) = rig.post("ask=1", "x").await;
    assert_eq!((status, &*body), (StatusCode::CONFLICT, OVER_SK));
}

#[tokio::test]
async fn what_no_page_asks_for_is_not_taken() {
    let mut rig = rig().await;
    let (status, body) = rig.post("ask=2", "x").await;
    assert_eq!((status, &*body), (StatusCode::CONFLICT, OVER_SK));
    let foreign = Request::post(rig.path("ask=1"))
        .header("host", "box:8920")
        .header("origin", "https://evil.sk")
        .body(Body::from("x"));
    let (status, _) = rig.send(foreign.unwrap()).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    rig.at.1 += 1;
    let (status, _) = rig.post("ask=1", "x").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(rig.files(), [""; 0]);
}

#[tokio::test]
async fn a_file_that_is_too_big_or_broken_off_leaves_nothing() {
    let rig = rig().await;
    // By its own word, before a byte is read.
    let said = Request::post(rig.path("ask=1"))
        .header("host", "box:8920")
        .header("content-length", "90000001")
        .body(Body::empty());
    let (status, body) = rig.send(said.unwrap()).await;
    let too_big = (StatusCode::PAYLOAD_TOO_LARGE, "Súbor je väčší ako 90 MB.");
    assert_eq!((status, &*body), too_big);
    assert_eq!(rig.files(), [""; 0]);
    let asked = For {
        ask: 1,
        name: "a.bin".into(),
    };
    // A browser says the length too: just what may come is taken.
    let mut headers = HeaderMap::new();
    headers.insert(header::CONTENT_LENGTH, "5000".parse().unwrap());
    let take = |body| take(&rig.state, rig.at, &asked, &headers, body, 5000);
    assert_eq!(take(parts(5)).await.status(), StatusCode::OK);
    let big = take(parts(6)).await;
    assert_eq!(big.status(), StatusCode::PAYLOAD_TOO_LARGE);
    let broken = [Ok(vec![1u8]), Err(std::io::Error::other("gone"))];
    let broken = Body::from_stream(futures::stream::iter(broken));
    assert_eq!(take(broken).await.status(), StatusCode::BAD_REQUEST);
    assert_eq!(rig.files(), ["subor-1.bin"]);
    assert!(!rig.hand.answer_files(1, &[1, 2]));
    assert!(rig.hand.answer_files(1, &[1]));
}

#[tokio::test]
async fn a_file_that_comes_after_the_question_is_deleted() {
    let rig = rig().await;
    let web = rig.state.web_host.clone();
    let hand = &rig.hand;
    let body = futures::stream::once(async move {
        assert!(hand.answer(1, sp_web::ask::Answer::Cancel));
        Ok::<_, std::io::Error>("x")
    });
    let slot = web.file_slot(rig.page, 1, "a").unwrap();
    let folder = slot.path.parent().unwrap().to_path_buf();
    // The question ends while the body comes.
    let body: Vec<_> = body.collect().await;
    let body = Body::from_stream(futures::stream::iter(body));
    assert_eq!(write(body, &slot, 9).await.unwrap(), 1);
    assert!(slot.path.is_file());
    assert!(!web.file_came(rig.page, 1, &slot));
    drop(slot);
    assert!(crate::web_host::files::tests::gone(&folder));
}

#[tokio::test]
async fn the_folder_for_files_is_emptied_at_the_start() {
    let rig = rig().await;
    let (status, _) = rig.post("ask=1", "x").await;
    assert_eq!(status, StatusCode::OK);
    let web = crate::web_host::WebHost::default();
    web.files_in(rig.dir.path().join("web-uploads"));
    assert_eq!(rig.files(), [""; 0]);
    assert!(rig.dir.path().join("old").exists());
}
