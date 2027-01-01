use std::time::Duration;

use wiremock::matchers::{body_json, header, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use super::{Ask, Completion, OpenRouterClient, read_answer, redacted_excerpt};
use crate::ai::retry::RetryPolicy;

const KEY: &str = "example-openrouter-key-for-tests";

fn ask<'a>(system: &'a str, user: &'a str) -> Ask<'a> {
    Ask {
        purpose: "song_translation",
        model: "google/gemini-4-hydrogen",
        system,
        user,
        max_tokens: 64,
        timeout: Duration::from_secs(10),
        effort: None,
    }
}

fn client(server: &MockServer) -> OpenRouterClient {
    OpenRouterClient::new(format!("{}/api/v1", server.uri()))
        .with_retry_policy(RetryPolicy::NO_WAIT)
}

fn answer(text: &str) -> serde_json::Value {
    serde_json::json!({
        "id": "gen-1",
        "model": "google/gemini-4-hydrogen-20261112",
        "choices": [{"index": 0, "message": {"role": "assistant", "content": text}}]
    })
}

/// The request is the proxy client's shape with the key as a Bearer token:
/// the system message first, then the user's, the model and the bounds.
#[tokio::test]
async fn a_completion_sends_the_tasks_prompt_with_the_key_and_reads_the_text() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/v1/chat/completions"))
        .and(header("authorization", format!("Bearer {KEY}").as_str()))
        .and(body_json(serde_json::json!({
            "model": "google/gemini-4-hydrogen",
            "messages": [
                {"role": "system", "content": "sys"},
                {"role": "user", "content": "hello"}
            ],
            "temperature": 0.1,
            "max_tokens": 64,
            "user": "song_translation"
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(answer("ahoj")))
        .expect(1)
        .mount(&server)
        .await;
    let got = client(&server)
        .complete(KEY, &ask("sys", "hello"))
        .await
        .unwrap();
    assert_eq!(
        got,
        Completion {
            text: "ahoj".into(),
            model: Some("google/gemini-4-hydrogen-20261112".into())
        }
    );
}

/// No system prompt (the translator, the register check) = the user's
/// message alone.
#[tokio::test]
async fn an_empty_system_prompt_sends_the_users_message_alone() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/v1/chat/completions"))
        .and(body_json(serde_json::json!({
            "model": "google/gemini-4-hydrogen",
            "messages": [{"role": "user", "content": "only"}],
            "temperature": 0.1,
            "max_tokens": 64,
            "user": "song_translation"
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(answer("x")))
        .expect(1)
        .mount(&server)
        .await;
    let got = client(&server)
        .complete(KEY, &ask("", "only"))
        .await
        .unwrap();
    assert_eq!(got.text, "x");
}

/// A 503 then a 200: retried, the second answer read.
#[tokio::test]
async fn a_refusal_the_policy_retries_is_asked_again() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(503).set_body_string("busy"))
        .up_to_n_times(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(200).set_body_json(answer("again")))
        .mount(&server)
        .await;
    let got = client(&server).complete(KEY, &ask("", "q")).await.unwrap();
    assert_eq!(got.text, "again");
}

/// A 429 every time: the first request and the policy's 3 retries, then an
/// error naming the status and the body.
#[tokio::test]
async fn a_call_refused_every_time_gives_up_after_its_retries() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(429).set_body_string("rate limited"))
        .expect(4)
        .mount(&server)
        .await;
    let err = client(&server)
        .complete(KEY, &ask("", "q"))
        .await
        .unwrap_err()
        .to_string();
    assert!(err.contains("HTTP 429"), "{err}");
    assert!(err.contains("rate limited"), "{err}");
}

/// A 401 is final (no retry), and the key an error body echoes is cut out.
#[tokio::test]
async fn a_refused_key_fails_at_once_and_never_names_the_key() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(
            ResponseTemplate::new(401)
                .set_body_string(format!("{{\"error\":{{\"message\":\"bad key {KEY}\"}}}}")),
        )
        .expect(1)
        .mount(&server)
        .await;
    let err = client(&server)
        .complete(KEY, &ask("", "q"))
        .await
        .unwrap_err()
        .to_string();
    assert!(err.contains("HTTP 401"), "{err}");
    assert!(err.contains("bad key [REDACTED]"), "{err}");
    assert!(!err.contains(KEY), "{err}");
}

/// OpenRouter's moderation refusal is typed as a content-filter refusal
/// (final, never retried), the key cut out; any other 403 is not.
#[tokio::test]
async fn a_moderation_refusal_is_a_content_filter_refusal() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(403).set_body_string(format!(
            "{{\"error\":{{\"code\":403,\"message\":\"flagged {KEY}\",\"metadata\":{{\"reasons\":[\"x\"],\"flagged_input\":\"what was asked\"}}}}}}"
        )))
        .expect(1)
        .mount(&server)
        .await;
    let err = client(&server)
        .complete(KEY, &ask("", "q"))
        .await
        .unwrap_err();
    assert!(crate::ai::retry::content_filtered(&err));
    let text = format!("{err:#}");
    assert!(!text.contains(KEY));
    assert!(text.contains("HTTP 403"), "{text}");
    assert!(!text.contains("what was asked"), "{text}");

    assert!(super::is_moderation_refusal(
        403,
        r#"{"error":{"message":"Moderation"}}"#
    ));
    assert!(super::is_moderation_refusal(
        403,
        r#"{"metadata":{"flagged_input":"q"}}"#
    ));
    assert!(!super::is_moderation_refusal(
        403,
        r#"{"error":{"message":"forbidden"}}"#
    ));
    assert!(!super::is_moderation_refusal(
        400,
        r#"{"metadata":{"reasons":[]}}"#
    ));
}

/// A 200 whose choice has no text is an error, never an empty translation.
#[tokio::test]
async fn an_answer_with_no_text_is_an_error() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "choices": [{"message": {"role": "assistant", "content": null}}]
        })))
        .mount(&server)
        .await;
    let err = client(&server)
        .complete(KEY, &ask("", "q"))
        .await
        .unwrap_err()
        .to_string();
    assert!(err.contains("no text"), "{err}");
}

#[test]
fn an_answer_is_read_into_typed_fields_only() {
    // A raw-value key at the top is an unknown field, skipped unparsed.
    let body =
        r#"{"$serde_json::private::RawValue":"[[[[1]]]]","choices":[{"message":{"content":"t"}}]}"#;
    assert_eq!(
        read_answer(body).unwrap(),
        Completion {
            text: "t".into(),
            model: None
        }
    );
    let err = read_answer("<html>").unwrap_err().to_string();
    assert!(err.contains("line 1, column 1"), "{err}");
    assert!(read_answer(r#"{"choices":[]}"#).is_err());
    assert!(read_answer(r#"{"choices":[{"message":{"content":"  "}}]}"#).is_err());
}

#[test]
fn the_excerpt_cuts_the_key_before_the_cut_and_keeps_one_line() {
    let long = format!("{}{KEY}", "x".repeat(290));
    let excerpt = redacted_excerpt(&long, KEY);
    assert!(!excerpt.contains("exam"), "{excerpt}");
    assert_eq!(excerpt.chars().count(), 300);
    assert_eq!(redacted_excerpt("a\nb", ""), "a b");
    assert_eq!(redacted_excerpt("k=abc", "abc"), "k=[REDACTED]");
}

/// #321 (the A/B's failed song): a 200 whose choice carries no text is a
/// RETRYABLE failure through the policy, never a silent empty result — an
/// empty answer, then a real one: the real one is read.
#[tokio::test]
async fn an_answer_with_no_text_is_asked_again() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "choices": [{"message": {"role": "assistant", "content": ""}}]
        })))
        .up_to_n_times(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(200).set_body_json(answer("druhý pokus")))
        .mount(&server)
        .await;
    let got = client(&server).complete(KEY, &ask("", "q")).await.unwrap();
    assert_eq!(got.text, "druhý pokus");
}

/// #321: an answer with no text every time gets the first request and the
/// policy's 3 retries, then fails naming the model, never the key.
#[tokio::test]
async fn an_answer_with_no_text_every_time_fails_naming_the_model_not_the_key() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "choices": [{"message": {"role": "assistant"}}]
        })))
        .expect(4)
        .mount(&server)
        .await;
    let err = client(&server)
        .complete(KEY, &ask("", "q"))
        .await
        .unwrap_err()
        .to_string();
    assert!(err.contains("google/gemini-4-hydrogen"), "{err}");
    assert!(err.contains("no text"), "{err}");
    assert!(!err.contains(KEY), "{err}");
}

/// #352: each paid answer leaves its price in the log, the empty one too, and
/// neither the key nor the text. An answer that names no price is logged as
/// such, never as free.
#[tokio::test]
async fn every_answered_call_logs_what_it_cost_and_what_for() {
    let priced = |text: &str, cost: f64| {
        let mut body = answer(text);
        body["usage"] =
            serde_json::json!({"prompt_tokens": 210, "completion_tokens": 35, "cost": cost});
        ResponseTemplate::new(200).set_body_json(body)
    };
    let server = MockServer::start().await;
    for reply in [priced("", 0.00025), priced("ahoj", 0.0005)] {
        Mock::given(method("POST"))
            .respond_with(reply)
            .up_to_n_times(1)
            .mount(&server)
            .await;
    }
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(200).set_body_json(answer("free?")))
        .mount(&server)
        .await;
    let cap = crate::test_log::Captured::default();
    let _log = tracing::subscriber::set_default(crate::test_log::capturing(&cap));
    let client = client(&server);
    client.complete(KEY, &ask("", "q")).await.unwrap();
    client.complete(KEY, &ask("", "q")).await.unwrap();
    let lines = cap.lines_with("openrouter: paid call");
    assert_eq!(lines.iter().filter(|l| l.contains("INFO")).count(), 3);
    for (line, cost) in lines.iter().zip(["cost_usd=0.00025", "cost_usd=0.0005"]) {
        for part in [
            cost,
            "song_translation",
            "prompt_tokens=210",
            "completion_tokens=35",
        ] {
            assert!(line.contains(part), "{part}: {line}");
        }
    }
    assert!(!lines[2].contains("cost_usd"), "{}", lines[2]);
    assert!(!cap.text().contains(KEY) && !cap.text().contains("ahoj"));
}

/// One field OpenRouter leaves empty costs only itself; and what was asked is
/// never in the log.
#[tokio::test]
async fn an_empty_count_leaves_the_price_and_the_question_stays_out_of_the_log() {
    let mut body = answer("ahoj");
    body["usage"] =
        serde_json::json!({"prompt_tokens": 210, "completion_tokens": null, "cost": 0.0005});
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(200).set_body_json(body))
        .mount(&server)
        .await;
    let cap = crate::test_log::Captured::default();
    let _log = tracing::subscriber::set_default(crate::test_log::capturing(&cap));
    let asked = ask("tajny pokyn", "tajna piesen");
    client(&server).complete(KEY, &asked).await.unwrap();
    let lines = cap.lines_with("openrouter: paid call");
    assert_eq!(lines.len(), 1);
    for part in ["cost_usd=0.0005", "prompt_tokens=210"] {
        assert!(lines[0].contains(part), "{part}: {}", lines[0]);
    }
    assert!(!cap.text().contains("tajn"), "{}", cap.text());
}
