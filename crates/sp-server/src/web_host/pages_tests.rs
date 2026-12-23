//! Tests of the loaded pages (#415).

use super::*;
use sp_web::protocol::Key;

fn page(n: i64) -> WebPage {
    WebPage {
        url: format!("https://p{n}.sk/"),
        ..WebPage::default()
    }
}

fn kept(n: i64) -> WebPage {
    WebPage {
        keep_loaded: true,
        ..page(n)
    }
}

fn started() -> Pages {
    let mut p = Pages::default();
    p.host_started(0);
    p
}

/// Do what a client does with a good network; the commands that were sent.
fn work(p: &mut Pages, now: i64) -> Vec<Command> {
    let mut sent = Vec::new();
    loop {
        let todo = p.take_todo();
        if todo.is_empty() {
            return sent;
        }
        for one in todo {
            match one {
                Do::Check { page, url } => p.checked(page, &url, Ok(url.clone()), now),
                Do::Send(c) => sent.push(c),
            }
        }
    }
}

fn run_of(p: &Pages, id: i64) -> Page {
    Page {
        id,
        run: p.entries[&id].run,
    }
}

fn state(p: &Pages, id: i64) -> Option<State> {
    p.entries.get(&id).map(|e| e.state)
}

fn ids(p: &Pages) -> Vec<i64> {
    p.entries.keys().copied().collect()
}

const READY: State = State::Ready { http_status: 200 };

/// Load page `n` and let it get ready.
fn ready(p: &mut Pages, n: i64, why: Why, now: i64) {
    p.load(n, &page(n), why, now).unwrap();
    work(p, now);
    p.loaded(run_of(p, n), 200, now);
}

#[test]
fn a_page_goes_from_loading_to_ready() {
    let mut p = started();
    assert!(!p.wants_host());
    p.load(1, &page(1), Why::Live, 5).unwrap();
    assert!(p.wants_host());
    assert_eq!(state(&p, 1), Some(State::Loading));
    let sent = work(&mut p, 5);
    let at = run_of(&p, 1);
    let open = Command::Open {
        page: at,
        url: "https://p1.sk/".into(),
        view: View {
            width: 1920,
            height: 1080,
            zoom_percent: 100,
        },
    };
    assert_eq!(sent, [open]);
    p.loaded(at, 404, 9);
    assert_eq!(state(&p, 1), Some(State::Ready { http_status: 404 }));
    p.loading(at, 10);
    assert_eq!(state(&p, 1), Some(State::Loading));
    // Asked for again: nothing to do.
    p.loaded(at, 200, 11);
    p.load(1, &page(1), Why::Live, 12).unwrap();
    assert_eq!(work(&mut p, 12), []);
    let status = p.status(12);
    assert_eq!(
        (status[0].id, status[0].live, status[0].clicked),
        (1, true, false)
    );
}

#[test]
fn the_page_unused_longest_makes_room() {
    let mut p = started();
    for n in 1..=3 {
        ready(&mut p, n, Why::Live, n);
    }
    // 1 left the program at 2, 2 at 3; 3 is live. 1 is used again.
    p.input(1, Input::Reload, 10).unwrap();
    work(&mut p, 10);
    let last = 10 + CLICKED_MS;
    assert!(p.is_clicked(1, last - 1) && !p.is_clicked(1, last));
    let two = run_of(&p, 2);
    p.load(4, &page(4), Why::Live, 10 + CLICKED_MS).unwrap();
    assert_eq!(ids(&p), [1, 3, 4]);
    let sent = work(&mut p, 10 + CLICKED_MS);
    assert_eq!(sent[0], Command::Close { page: two });
    assert_eq!(sent.len(), 2);
}

#[test]
fn the_time_on_the_program_counts_as_use() {
    let mut p = started();
    ready(&mut p, 1, Why::Live, 1);
    ready(&mut p, 2, Why::Ahead, 2);
    ready(&mut p, 3, Why::Ahead, 3);
    p.leave_program(100);
    p.load(4, &page(4), Why::Live, 101).unwrap();
    assert_eq!(ids(&p), [1, 3, 4], "2 was unused longest, not 1");
}

#[test]
fn the_live_the_clicked_and_the_kept_page_stay() {
    let mut p = started();
    ready(&mut p, 1, Why::Live, 1);
    ready(&mut p, 2, Why::Clicked, 2);
    p.load(3, &kept(3), Why::Ahead, 3).unwrap();
    work(&mut p, 3);
    let before = p.status(4).iter().map(|s| s.live).collect::<Vec<_>>();
    assert_eq!(p.load(4, &page(4), Why::Ahead, 4), Err(Full));
    assert_eq!(ids(&p), [1, 2, 3]);
    assert_eq!(
        p.status(4).iter().map(|s| s.live).collect::<Vec<_>>(),
        before
    );
    assert!(p.status(4)[1].clicked, "still the clicked one");
    // A new live page: the one before it may go.
    p.load(4, &page(4), Why::Live, 5).unwrap();
    assert_eq!(ids(&p), [2, 3, 4]);
    // A page is clicked only for a while.
    let last = 2 + CLICKED_MS;
    assert!(p.is_clicked(2, last - 1) && !p.is_clicked(2, last));
    p.load(5, &page(5), Why::Ahead, last).unwrap();
    assert_eq!(ids(&p), [3, 4, 5]);
}

#[test]
fn a_clicked_page_takes_the_place_of_the_one_clicked_before() {
    let mut p = started();
    ready(&mut p, 1, Why::Live, 1);
    p.load(2, &kept(2), Why::Ahead, 2).unwrap();
    ready(&mut p, 3, Why::Clicked, 3);
    p.load(4, &page(4), Why::Clicked, 4).unwrap();
    assert_eq!(ids(&p), [1, 2, 4]);
    p.edit(4, &kept(4), 5);
    assert_eq!(p.load(5, &page(5), Why::Clicked, 6), Err(Full));
    assert_eq!(ids(&p), [1, 2, 4]);
    assert!(p.is_clicked(4, 7), "a refused load changes nothing");
}

#[test]
fn the_page_loaded_ahead_goes_last() {
    let mut p = started();
    ready(&mut p, 1, Why::Ahead, 1);
    ready(&mut p, 2, Why::Live, 2);
    ready(&mut p, 3, Why::Live, 3);
    p.load(4, &page(4), Why::Live, 4).unwrap();
    assert_eq!(ids(&p), [1, 3, 4]);
}

#[test]
fn a_closed_page_is_nobodys_any_more() {
    let mut p = started();
    ready(&mut p, 1, Why::Live, 1);
    p.load(1, &page(1), Why::Clicked, 1).unwrap();
    p.load(1, &page(1), Why::Ahead, 1).unwrap();
    p.close(1);
    p.close(1);
    assert_eq!(work(&mut p, 2).len(), 1);
    assert_eq!((p.live, p.clicked, p.ahead), (None, None, None));
    assert!(!p.wants_host());
}

#[test]
fn a_refused_address_is_not_opened_and_the_reason_stays() {
    let mut p = started();
    p.load(1, &page(1), Why::Live, 1).unwrap();
    p.take_todo();
    let at = run_of(&p, 1);
    let why = Failure::Address(WebPageError::ThisPc);
    p.checked(at, "https://p1.sk/", Err(why), 2);
    assert_eq!(state(&p, 1), Some(State::Failed(why)));
    assert!(p.take_todo().is_empty(), "nothing was open");
    p.failed(at, Failure::Network(-20), 3);
    assert_eq!(state(&p, 1), Some(State::Failed(why)));
    // Loading it ahead leaves it; wanting it tries again.
    p.load(1, &page(1), Why::Ahead, 4).unwrap();
    assert!(p.take_todo().is_empty());
    p.load(1, &page(1), Why::Clicked, 5).unwrap();
    assert_eq!(p.take_todo().len(), 1);
    assert_eq!(state(&p, 1), Some(State::Loading));
}

#[test]
fn an_edit_reaches_the_loaded_page() {
    let mut p = started();
    ready(&mut p, 1, Why::Live, 1);
    let at = run_of(&p, 1);
    let mut new = page(1);
    new.gain_db = -6.0;
    new.keep_loaded = true;
    p.edit(1, &new, 2);
    assert_eq!(work(&mut p, 2), [], "no matter for the host");
    assert!(p.status(2)[0].keep_loaded);
    new.zoom_percent = 150;
    new.width = 1280;
    p.edit(1, &new, 3);
    let view = View {
        width: 1280,
        height: 1080,
        zoom_percent: 150,
    };
    assert_eq!(work(&mut p, 3), [Command::SetView { page: at, view }]);
    assert_eq!(state(&p, 1), Some(READY), "the page stays as it is");
    new.url = "https://other.sk/".into();
    p.edit(1, &new, 4);
    assert_eq!(state(&p, 1), Some(State::Loading));
    let url = new.url.clone();
    assert_eq!(work(&mut p, 4), [Command::Navigate { page: at, url }]);
    p.edit(2, &new, 5);
    assert_eq!(ids(&p), [1], "not loaded, nothing to edit");
}

#[test]
fn an_edit_during_the_check_wins() {
    let mut p = started();
    p.load(1, &page(1), Why::Live, 1).unwrap();
    let old = p.take_todo();
    p.edit(1, &page(9), 2);
    let new = p.take_todo();
    let at = run_of(&p, 1);
    assert_eq!((old.len(), new.len()), (1, 1));
    p.checked(at, "https://p1.sk/", Ok("https://p1.sk/".into()), 3);
    assert!(p.take_todo().is_empty(), "the old address is not opened");
    p.checked(at, "https://p9.sk/", Ok("https://p9.sk/".into()), 3);
    assert!(matches!(&p.take_todo()[0],
        Do::Send(Command::Open { url, .. }) if url == "https://p9.sk/"));
}

#[test]
fn an_edit_to_a_bad_address_closes_the_old_page() {
    let mut p = started();
    ready(&mut p, 1, Why::Live, 1);
    let at = run_of(&p, 1);
    p.edit(1, &page(9), 2);
    p.take_todo();
    p.checked(at, "https://p9.sk/", Err(Failure::Unchecked), 3);
    assert_eq!(p.take_todo(), [Do::Send(Command::Close { page: at })]);
    // The host says that it is closed: that was no crash.
    p.crashed(at, true, 3);
    assert_eq!(state(&p, 1), Some(State::Failed(Failure::Unchecked)));
    // Corrected: it is opened again, under a number of its own.
    p.edit(1, &page(1), 4);
    assert!(matches!(work(&mut p, 4)[0], Command::Open { page, .. } if page.run > at.run));
    p.load(2, &page(2), Why::Ahead, 5).unwrap();
    assert!(run_of(&p, 2).run > run_of(&p, 1).run);
}

#[test]
fn the_store_edits_and_removes() {
    let mut p = started();
    ready(&mut p, 1, Why::Live, 1);
    ready(&mut p, 2, Why::Ahead, 2);
    let two = run_of(&p, 2);
    p.stored(&BTreeMap::from([(1, page(1)), (7, page(7))]), 3);
    assert_eq!(work(&mut p, 3), [Command::Close { page: two }]);
    assert_eq!(ids(&p), [1]);
}

#[test]
fn a_crashed_page_is_loaded_again_with_a_growing_wait() {
    let mut p = started();
    ready(&mut p, 1, Why::Live, 0);
    let at = run_of(&p, 1);
    let mut now = 10;
    for wait in [500, 2_000, 10_000, 30_000, 60_000, 60_000] {
        p.crashed(at, false, now);
        assert_eq!(state(&p, 1), Some(State::Crashed));
        p.tick(now + wait - 1);
        assert_eq!(work(&mut p, now), []);
        now += wait;
        p.tick(now);
        assert!(matches!(work(&mut p, now)[..], [Command::Navigate { .. }]));
        assert_eq!(state(&p, 1), Some(State::Loading));
        p.tick(now);
        assert_eq!(work(&mut p, now), [], "once");
        p.loaded(at, 200, now);
    }
    assert_eq!(p.status(now)[0].crashes, 6);
    now += STEADY_MS;
    p.crashed(at, true, now);
    assert_eq!(p.status(now)[0].crashes, 1);
    p.tick(now + 500);
    // It closed itself: it has to be opened.
    assert!(matches!(work(&mut p, now)[..], [Command::Open { .. }]));
}

#[test]
fn a_page_that_never_comes_fails_and_may_still_come() {
    let mut p = started();
    p.load(1, &page(1), Why::Live, 7).unwrap();
    work(&mut p, 7);
    p.tick(6 + LOAD_LIMIT_MS);
    assert_eq!(state(&p, 1), Some(State::Loading));
    p.tick(7 + LOAD_LIMIT_MS);
    assert_eq!(state(&p, 1), Some(State::Failed(Failure::TimedOut)));
    p.loaded(run_of(&p, 1), 200, 9);
    assert_eq!(state(&p, 1), Some(READY));
    p.tick(9 + LOAD_LIMIT_MS);
    assert_eq!(state(&p, 1), Some(READY));
}

#[test]
fn a_new_host_opens_every_page_and_the_old_ones_words_are_dropped() {
    let mut p = Pages::default();
    p.load(1, &page(1), Why::Live, 0).unwrap();
    assert!(p.take_todo().is_empty(), "no host yet");
    p.tick(LOAD_LIMIT_MS);
    assert_eq!(state(&p, 1), Some(State::Loading), "it waits for the host");
    p.host_ended(1);
    assert_eq!(state(&p, 1), Some(State::Loading), "the host did not start");
    p.host_started(2);
    assert_eq!(work(&mut p, 2).len(), 1);
    let old = run_of(&p, 1);
    p.loaded(old, 200, 3);
    p.host_ended(4);
    assert_eq!(state(&p, 1), Some(State::Crashed));
    p.host_started(5);
    assert!(matches!(work(&mut p, 5)[..], [Command::Open { .. }]));
    p.loaded(old, 200, 6);
    p.crashed(old, false, 6);
    p.failed(old, Failure::TimedOut, 6);
    p.not_opened(old, 6);
    assert!(p.feed_of(old).is_none());
    assert_eq!(state(&p, 1), Some(State::Loading));
    let new = run_of(&p, 1);
    p.not_opened(new, 7);
    assert_eq!(state(&p, 1), Some(State::Failed(Failure::NotOpened)));
    p.load(1, &page(1), Why::Live, 8).unwrap();
    assert!(matches!(work(&mut p, 8)[..], [Command::Open { .. }]));
}

#[test]
fn an_input_goes_only_to_a_page_that_can_take_it() {
    let mut p = started();
    let click = Input::Click { x: 1, y: 2 };
    let off = Input::Click { x: 1920, y: 2 };
    let key = Input::Key { key: Key::Enter };
    assert_eq!(p.input(1, click.clone(), 0), Err(Refused::NotLoaded));
    p.load(1, &page(1), Why::Ahead, 0).unwrap();
    assert_eq!(p.input(1, click.clone(), 0), Err(Refused::NotReady));
    work(&mut p, 0);
    let at = run_of(&p, 1);
    let outside = Err(Refused::Input(InputError::Outside));
    assert_eq!(p.input(1, off, 1), outside);
    assert_eq!(p.input(1, click.clone(), 1), Ok(()));
    let input = click.clone();
    assert_eq!(work(&mut p, 1), [Command::Input { page: at, input }]);
    assert!(p.status(1)[0].clicked);
    p.failed(at, Failure::Network(-105), 2);
    assert_eq!(p.input(1, key, 2), Err(Refused::NotReady));
    // Out of a failed page a person goes back, or loads it again.
    assert_eq!(p.input(1, Input::Back, 2), Ok(()));
    assert_eq!(work(&mut p, 2).len(), 1);
    assert_eq!(p.input(1, Input::Reload, 2), Ok(()));
    assert!(matches!(work(&mut p, 2)[..], [Command::Navigate { .. }]));
    p.loaded(at, 200, 3);
    assert_eq!(p.input(1, Input::Reload, 3), Ok(()));
    let input = Input::Reload;
    assert_eq!(work(&mut p, 3), [Command::Input { page: at, input }]);
}

#[test]
fn the_states_and_reasons_have_their_words() {
    let failed = State::Failed(Failure::TimedOut);
    let names = [State::Loading, READY, failed, State::Crashed].map(State::name);
    assert_eq!(names, ["loading", "ready", "failed", "crashed"]);
    let text = |code| Failure::Network(code).text();
    assert_eq!(text(-105), "Adresa sa v sieti nenašla.");
    assert_eq!(text(-106), "Počítač nie je pripojený na internet.");
    assert_eq!(text(-118), text(-7));
    assert_eq!(text(-102), "Server odmietol spojenie.");
    assert_eq!(text(-200), text(-299));
    assert_eq!(text(-300), "Stránku sa nepodarilo načítať (chyba -300).");
    let this_pc = Failure::Address(WebPageError::ThisPc);
    assert_eq!(this_pc.text(), WebPageError::ThisPc.text());
    assert!(Full.text().contains(&MAX_LOADED.to_string()));
}
