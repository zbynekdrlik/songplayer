//! #414: the crashes in the ledger, and the dashboard's answer.

use super::*;

const NOW: i64 = 1_800_000_000_000;

fn end(at_ms: i64, exit_code: Option<u32>) -> CrashEnd {
    CrashEnd {
        at_ms,
        exit_code,
        ran_s: 40,
        streak: 1,
        restart_in_s: Some(2),
    }
}

async fn pool() -> SqlitePool {
    let pool = crate::db::create_memory_pool().await.unwrap();
    crate::db::run_migrations(&pool).await.unwrap();
    pool
}

async fn stored(pool: &SqlitePool) -> Vec<(i64, i64)> {
    sqlx::query_as("SELECT ts_ms, amount FROM audio_faults ORDER BY ts_ms")
        .fetch_all(pool)
        .await
        .unwrap()
}

#[tokio::test]
async fn each_crash_is_in_the_ledger_once_with_its_exit_code() {
    let pool = pool().await;
    let old = end(NOW - RETENTION_MS, Some(9));
    let first = end(NOW - 5_000, Some(0xC000_0005));
    let ends = [old, first.clone()];
    assert_eq!(record(&pool, &ends, NOW).await.unwrap(), 1);
    assert_eq!(record(&pool, &ends, NOW).await.unwrap(), 0);
    let second = end(NOW - 1_000, None);
    let ends = [first, second];
    assert_eq!(record(&pool, &ends, NOW).await.unwrap(), 1);
    assert_eq!(
        stored(&pool).await,
        [(NOW - 5_000, 0xC000_0005), (NOW - 1_000, -1)]
    );

    // The dashboard's answer: a loss each, whatever the code.
    let totals = store::totals(&pool, 0).await.unwrap();
    assert_eq!(totals.len(), 1);
    let t = &totals[0];
    assert_eq!((t.path.as_str(), t.severity.as_str()), ("app", "loss"));
    let faults = crate::audio_faults::model::occurrences(&t.kind, t.rows, t.amount);
    assert_eq!(faults, 2);
}

#[tokio::test]
async fn a_start_tells_what_the_keeper_left() {
    let pool = pool().await;
    let dir = tempfile::tempdir().unwrap();
    tell(&pool, dir.path()).await;
    assert!(stored(&pool).await.is_empty());
    let at = utc_now_ms() - 3_000;
    let file = sp_keeper::record::path_in(dir.path());
    sp_keeper::record::append(&file, end(at, Some(1))).unwrap();
    tell(&pool, dir.path()).await;
    assert_eq!(stored(&pool).await, [(at, 1)]);
}

#[test]
fn the_answer_holds_the_last_day() {
    let dir = tempfile::tempdir().unwrap();
    let file = sp_keeper::record::path_in(dir.path());
    sp_keeper::record::append(&file, end(NOW - SHOWN_MS, Some(1))).unwrap();
    let recent = end(NOW - SHOWN_MS + 1, Some(2));
    sp_keeper::record::append(&file, recent.clone()).unwrap();
    assert_eq!(
        answer(dir.path(), Some(true), false, NOW),
        CrashRestarts {
            kept: Some(true),
            ends: vec![recent],
            now_ms: NOW,
            error: None,
        }
    );
    std::fs::write(&file, "{").unwrap();
    // #414 review: no crash is told, and that nothing was read.
    let unread = answer(dir.path(), None, false, NOW);
    assert!(unread.ends.is_empty());
    let error = unread.error.unwrap();
    assert!(error.contains("crash-restarts.json"), "{error}");
}

#[test]
fn a_crash_the_keeper_could_not_write_is_told() {
    let dir = tempfile::tempdir().unwrap();
    let error = answer(dir.path(), Some(true), true, NOW).error.unwrap();
    assert!(error.contains("sp-keeper.log"), "{error}");
}

#[tokio::test]
async fn the_route_reads_the_folder_above_the_cache() {
    use axum::body::{Body, to_bytes};
    use tower::ServiceExt;
    let dir = tempfile::tempdir().unwrap();
    let mut state = crate::api::routes::tests::test_state().await;
    state.cache_dir = dir.path().join("cache");
    let recent = end(utc_now_ms() - 1_000, Some(3));
    let file = sp_keeper::record::path_in(dir.path());
    sp_keeper::record::append(&file, recent.clone()).unwrap();
    let request = axum::http::Request::get("/api/v1/crash-restarts")
        .body(Body::empty())
        .unwrap();
    let response = crate::api::router(state, None)
        .oneshot(request)
        .await
        .unwrap();
    let body = to_bytes(response.into_body(), 65_536).await.unwrap();
    let got: CrashRestarts = serde_json::from_slice(&body).unwrap();
    assert_eq!(got.ends, [recent]);
}

#[test]
fn the_last_crash_s_time_is_read() {
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(last_ms(dir.path()), None);
    let file = sp_keeper::record::path_in(dir.path());
    for at_ms in [5, 9] {
        let end = CrashEnd {
            at_ms,
            ..CrashEnd::default()
        };
        sp_keeper::record::append(&file, end).unwrap();
    }
    assert_eq!(last_ms(dir.path()), Some(9));
}
