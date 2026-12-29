//! #429: the Miracast receiver's settings, output and status.

use super::*;
use crate::db::models::set_setting;

async fn pool() -> SqlitePool {
    let pool = crate::db::create_memory_pool().await.unwrap();
    crate::db::run_migrations(&pool).await.unwrap();
    pool
}

#[tokio::test]
async fn it_is_off_until_switched_on_and_bears_the_halls_one_name() {
    let pool = pool().await;
    let w = read_wanted(&pool).await.unwrap();
    assert!(!w.enabled);
    assert_eq!(w.name, "SongPlayer");
    set_setting(&pool, SETTING_CAST_ENABLED, "true")
        .await
        .unwrap();
    set_setting(&pool, sp_core::config::SETTING_NODE_NAME, "snv")
        .await
        .unwrap();
    let w = read_wanted(&pool).await.unwrap();
    assert!(w.enabled);
    assert_eq!(w.name, "SongPlayer SNV");
    set_setting(&pool, shared::SETTING_AIRPLAY_NAME, "Sála")
        .await
        .unwrap();
    let w = read_wanted(&pool).await.unwrap();
    assert_eq!((CAST.args)(&w), ["--name", "Sála"]);
}

#[test]
fn its_lines_say_when_it_listens_and_why_a_cast_ended() {
    let mut h = Heard::default();
    h.line("cast 1920x1080, sound Some(48000)");
    h.line("state connected: Notebook");
    assert_eq!(h, Heard::default());
    h.line("state listening");
    assert!(h.ready);
    h.line("state casting");
    assert_eq!(h.casts, 1);
    h.line("state ended: SongPlayer closed the session: už zdieľa: iPhone");
    h.line("state listening");
    assert_eq!(
        h.ended.as_deref(),
        Some("SongPlayer closed the session: už zdieľa: iPhone")
    );
    h.line("state casting");
    assert_eq!((h.casts, &h.ended), (2, &None));
    h.ended = Some("x".into());
    h.started();
    assert_eq!(
        h,
        Heard {
            ready: false,
            casts: 2,
            ended: None
        }
    );
}

#[test]
fn a_cast_makes_it_ready_even_when_the_first_line_was_missed() {
    let mut h = Heard::default();
    h.line("state casting");
    assert!(h.ready);
}

#[test]
fn the_status_is_ready_only_while_it_runs() {
    let wanted = Wanted {
        enabled: true,
        name: "Sála".into(),
        pin: String::new(),
    };
    let mut child = ChildStatus {
        state: "running",
        reason: None,
        pid: Some(7),
        starts: 3,
        exits: 2,
    };
    let heard = Heard {
        ready: true,
        casts: 5,
        ended: Some("the last end".into()),
    };
    let s = status_of(&wanted, &child, &heard);
    assert_eq!(
        s,
        CastStatus {
            enabled: true,
            state: "running".into(),
            ready: true,
            reason: Some("the last end".into()),
            name: "Sála".into(),
            pid: Some(7),
            starts: 3,
            exits: 2,
            casts: 5,
        }
    );
    child.state = "waiting";
    child.reason = Some("sp-cast exited: exit code: 1".into());
    let s = status_of(&wanted, &child, &heard);
    assert!(!s.ready);
    // The exit alone says nothing: what the receiver said last goes with it.
    assert_eq!(
        s.reason.as_deref(),
        Some("sp-cast exited: exit code: 1 (the last end)")
    );
    assert_eq!(
        status_of(&wanted, &child, &Heard::default())
            .reason
            .as_deref(),
        Some("sp-cast exited: exit code: 1")
    );
    assert!(
        !status_of(
            &wanted,
            &ChildStatus {
                state: "running",
                ..child
            },
            &Heard::default()
        )
        .ready
    );
}
