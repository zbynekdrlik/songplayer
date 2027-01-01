//! #451: the wall text socket through the real router.

use std::time::Duration;

use futures::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message as WsMessage;

use crate::api::routes::tests::test_state;
use crate::resolume::ResolumeCommand;

type Socket =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

async fn next(ws: &mut Socket) -> Value {
    loop {
        let msg = tokio::time::timeout(Duration::from_secs(10), ws.next())
            .await
            .expect("a frame in time")
            .expect("the socket is open")
            .expect("a message");
        if let WsMessage::Text(text) = msg {
            return serde_json::from_str(&text).unwrap();
        }
    }
}

#[tokio::test]
async fn a_reader_gets_the_present_words_at_once_and_then_every_change() {
    let state = test_state().await;
    let (commands, rx) = mpsc::channel(8);
    tokio::spawn(state.resolume_registry.forward(rx));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!(
        "ws://{}/api/v1/wall/text/ws",
        listener.local_addr().unwrap()
    );
    let app = crate::api::router(state.clone(), None);
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

    let (mut first, _) = tokio_tungstenite::connect_async(&url).await.unwrap();
    let empty = json!({"type": "wall_text", "v": 1, "title": null,
        "line": "", "next_line": "", "line_sk": "", "next_line_sk": ""});
    assert_eq!(next(&mut first).await, empty);

    // What a client says changes nothing and sends nothing.
    first.send(WsMessage::Text("hello".into())).await.unwrap();
    let show = ResolumeCommand::ShowSubtitles {
        en: "Holy".into(),
        next_en: "Worthy".into(),
        sk: Some("Svätý".into()),
        next_sk: None,
        suppress_en: false,
    };
    commands.send(show).await.unwrap();
    let sung = json!({"type": "wall_text", "v": 1, "title": null,
        "line": "Holy", "next_line": "Worthy", "line_sk": "Svätý", "next_line_sk": ""});
    assert_eq!(next(&mut first).await, sung);

    let (mut later, _) = tokio_tungstenite::connect_async(&url).await.unwrap();
    assert_eq!(next(&mut later).await, sung, "who connects later");
    first.close(None).await.unwrap();
}
