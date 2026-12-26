//! Tests of signing out of every page (#415).

use std::path::PathBuf;

use sp_web::protocol::{Command, Event};

use super::*;
use crate::web_host::client::HostState;
use crate::web_host::client::tests::{READY, Rig, rig};
use crate::web_host::pages::{State, Why};

/// A profile with a login, and what is beside it.
fn profile(rig: &Rig) -> (PathBuf, PathBuf) {
    let profile = rig.data.path().join("web-profile");
    let cookies = profile.join("Default").join("Cookies");
    std::fs::create_dir_all(cookies.parent().unwrap()).unwrap();
    std::fs::write(cookies, "x").unwrap();
    let beside = rig.data.path().join("songplayer.db");
    std::fs::write(&beside, "x").unwrap();
    (profile, beside)
}

#[tokio::test]
async fn a_running_host_is_ended_and_its_pages_come_back_without_logins() {
    let mut rig = rig(&["https://a.sk/"], &[]).await;
    let (profile, beside) = profile(&rig);
    rig.load(0, Why::Live(9));
    let mut host = rig.host().await;
    host.hello().await;
    let (page, ..) = host.opened().await;
    host.say(Event::Committed { page }).await;
    host.say(Event::Loaded { page, status: 200 }).await;
    rig.until(0, READY).await;
    let web = rig.web.clone();
    let asked = tokio::spawn(async move { web.sign_out().await });
    assert_eq!(host.next().await, Command::Quit);
    assert!(profile.exists(), "the host still writes there");
    drop(host);
    assert_eq!(asked.await.unwrap(), Ok(()));
    assert_eq!(rig.ended.load(std::sync::atomic::Ordering::Relaxed), 1);
    assert!(!profile.exists() && beside.exists());
    // Without the wait after a failure, and no crash is told.
    let mut host = rig.host().await;
    assert_eq!(rig.web.status().host, HostState::Starting);
    let status = &rig.web.status().pages[0];
    assert_eq!((status.state, status.crashes), (State::Loading, 0));
    host.hello().await;
    assert_eq!(host.opened().await.1, "https://a.sk/");
    assert!(!rig.web.wants_sign_out(), "once");
}

#[tokio::test]
async fn with_no_page_loaded_the_logins_are_deleted_at_once() {
    let rig = rig(&[], &[]).await;
    let (profile, beside) = profile(&rig);
    assert_eq!(rig.web.sign_out().await, Ok(()));
    assert!(!profile.exists() && beside.exists());
    // Nobody was ever signed in.
    assert_eq!(rig.web.sign_out().await, Ok(()));
    assert_eq!(rig.web.status().starts, 0);
}

#[tokio::test]
async fn a_host_that_waits_after_failures_does_not_hold_it_up() {
    let mut rig = rig(&["https://a.sk/"], &["no", "no", "no", "no"]).await;
    let (profile, _) = profile(&rig);
    rig.load(0, Why::Live(9));
    let waits = || matches!(rig.web.status().host, HostState::Waiting { .. });
    for _ in 0..4 {
        rig.until_that("waiting", waits).await;
        // Each one also ends the wait: 2, 10, 30 and 60 s.
        assert_eq!(rig.web.sign_out().await, Ok(()));
        assert!(!profile.exists());
    }
    rig.host().await.hello().await;
}

#[tokio::test]
async fn it_says_when_the_logins_could_not_be_deleted() {
    let rig = rig(&[], &[]).await;
    // No folder, so its deletion fails.
    std::fs::write(rig.data.path().join("web-profile"), "x").unwrap();
    assert_eq!(rig.web.sign_out().await, Err(NotOut::Disk));
}

#[tokio::test(start_paused = true)]
async fn it_says_when_it_takes_longer() {
    let web = WebHost::default();
    assert_eq!(web.sign_out().await, Err(NotOut::Later));
    assert!(web.wants_sign_out(), "it is done later");
    // Whoever waited is gone; it is done all the same.
    let dir = tempfile::tempdir().unwrap();
    let profile = dir.path().join("web-profile");
    std::fs::create_dir(&profile).unwrap();
    web.delete_logins(&profile).await;
    assert!(!profile.exists() && !web.wants_sign_out());
    std::fs::create_dir(&profile).unwrap();
    web.delete_logins(&profile).await;
    assert!(profile.exists(), "nobody asked");
}

#[tokio::test]
async fn nothing_but_the_profile_is_ever_deleted() {
    let web = WebHost::default();
    let dir = tempfile::tempdir().unwrap();
    let other = dir.path().join("cache");
    std::fs::create_dir(&other).unwrap();
    for path in [other.as_path(), dir.path(), Path::new("")] {
        let (tell, told) = oneshot::channel();
        web.signing_out().push(tell);
        web.delete_logins(path).await;
        assert_eq!(told.await, Ok(false));
    }
    assert!(other.exists());
}
