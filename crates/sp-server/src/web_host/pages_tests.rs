//! Tests of the loaded pages (#415).

use super::*;
use sp_web::protocol::Key;

pub(super) fn page(n: i64) -> WebPage {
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

pub(super) fn started() -> Pages {
    let mut p = Pages::default();
    p.host_started(0);
    p
}

/// Do what a client does with a good network; the commands that were sent.
pub(super) fn work(p: &mut Pages, now: i64) -> Vec<Command> {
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

pub(super) fn run_of(p: &Pages, id: i64) -> Page {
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

/// The page's document and its end.
pub(super) fn came(p: &mut Pages, at: Page, status: i32, now: i64) {
    p.committed(at, now);
    p.loaded(at, status, now);
}

/// Load page `n` and let it get ready.
pub(super) fn ready(p: &mut Pages, n: i64, why: Why, now: i64) {
    p.load(n, &page(n), why, now).unwrap();
    work(p, now);
    let at = run_of(p, n);
    came(p, at, 200, now);
}

#[test]
fn a_page_goes_from_loading_to_ready() {
    let mut p = started();
    assert!(!p.wants_host());
    let dressed = WebPage {
        css: "a {}".into(),
        ..page(1)
    };
    p.load(1, &dressed, Why::Live(9), 5).unwrap();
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
        css: "a {}".into(),
    };
    assert_eq!(sent, [open]);
    came(&mut p, at, 404, 9);
    assert_eq!(state(&p, 1), Some(State::Ready { http_status: 404 }));
    p.loading(at, 10);
    assert_eq!(state(&p, 1), Some(State::Loading));
    // Asked for again: nothing to do.
    came(&mut p, at, 200, 11);
    p.load(1, &dressed, Why::Live(9), 12).unwrap();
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
        ready(&mut p, n, Why::Live(9), n);
    }
    // 1 left the program at 2, 2 at 3; 3 is live. 1 is used again.
    p.load(1, &page(1), Why::Clicked, 10).unwrap();
    p.input(1, Input::Reload, 10).unwrap();
    work(&mut p, 10);
    let last = 10 + CLICKED_MS;
    assert!(p.is_clicked(1, last - 1) && !p.is_clicked(1, last));
    let two = run_of(&p, 2);
    p.load(4, &page(4), Why::Live(9), 10 + CLICKED_MS).unwrap();
    assert_eq!(ids(&p), [1, 3, 4]);
    let sent = work(&mut p, 10 + CLICKED_MS);
    assert_eq!(sent[0], Command::Close { page: two });
    assert_eq!(sent.len(), 2);
}

#[test]
fn the_time_on_the_program_counts_as_use() {
    let mut p = started();
    ready(&mut p, 1, Why::Live(9), 1);
    ready(&mut p, 2, Why::Ahead, 2);
    ready(&mut p, 3, Why::Ahead, 3);
    p.leave_program(9, 100);
    p.load(4, &page(4), Why::Live(9), 101).unwrap();
    assert_eq!(ids(&p), [1, 3, 4], "2 was unused longest, not 1");
}

#[test]
fn the_live_the_clicked_and_the_kept_page_stay() {
    let mut p = started();
    ready(&mut p, 1, Why::Live(9), 1);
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
    p.load(4, &page(4), Why::Live(9), 5).unwrap();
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
    ready(&mut p, 1, Why::Live(9), 1);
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
    ready(&mut p, 2, Why::Live(9), 2);
    ready(&mut p, 3, Why::Live(9), 3);
    p.load(4, &page(4), Why::Live(9), 4).unwrap();
    assert_eq!(ids(&p), [1, 3, 4]);
}

#[test]
fn a_closed_page_is_nobodys_any_more() {
    let mut p = started();
    ready(&mut p, 1, Why::Live(9), 1);
    p.load(1, &page(1), Why::Clicked, 1).unwrap();
    p.load(1, &page(1), Why::Ahead, 1).unwrap();
    p.close(1);
    p.close(1);
    assert_eq!(work(&mut p, 2).len(), 1);
    assert!(p.live.is_empty());
    assert_eq!((p.clicked, p.ahead), (None, None));
    assert!(!p.wants_host());
}

#[test]
fn a_refused_address_is_not_opened_and_the_reason_stays() {
    let mut p = started();
    p.load(1, &page(1), Why::Live(9), 1).unwrap();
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
    ready(&mut p, 1, Why::Live(9), 1);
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
    new.css = "b {}".into();
    p.edit(1, &new, 3);
    let css = new.css.clone();
    assert_eq!(work(&mut p, 3), [Command::SetCss { page: at, css }]);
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
    p.load(1, &page(1), Why::Live(9), 1).unwrap();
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
    ready(&mut p, 1, Why::Live(9), 1);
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
    ready(&mut p, 1, Why::Live(9), 1);
    ready(&mut p, 2, Why::Ahead, 2);
    let two = run_of(&p, 2);
    let read = p.read_begins();
    p.stored(&BTreeMap::from([(1, page(1)), (7, page(7))]), read, 3);
    assert_eq!(work(&mut p, 3), [Command::Close { page: two }]);
    assert_eq!(ids(&p), [1]);
}

#[test]
fn a_read_of_the_store_that_began_before_a_load_changes_nothing_of_it() {
    let mut p = started();
    ready(&mut p, 1, Why::Live(9), 1);
    ready(&mut p, 3, Why::Live(8), 1);
    let read = p.read_begins();
    // Edited and opened again, and a new one added, while the store is read.
    p.load(1, &page(5), Why::Clicked, 2).unwrap();
    p.load(2, &page(2), Why::Ahead, 2).unwrap();
    work(&mut p, 2);
    p.stored(&BTreeMap::from([(1, page(1))]), read, 3);
    assert!(
        matches!(work(&mut p, 3)[..], [Command::Close { page }] if page.id == 3),
        "only what it could know"
    );
    assert_eq!(ids(&p), [1, 2]);
    assert_eq!(p.entries[&1].page.url, page(5).url);
    let read = p.read_begins();
    p.stored(&BTreeMap::from([(1, page(1))]), read, 4);
    assert_eq!(ids(&p), [1]);
    assert_eq!(p.entries[&1].page.url, page(1).url);
}

#[test]
fn a_crashed_page_is_loaded_again_with_a_growing_wait() {
    let mut p = started();
    ready(&mut p, 1, Why::Live(9), 0);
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
        came(&mut p, at, 200, now);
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
    p.load(1, &page(1), Why::Live(9), 7).unwrap();
    work(&mut p, 7);
    p.tick(6 + LOAD_LIMIT_MS);
    assert_eq!(state(&p, 1), Some(State::Loading));
    p.tick(7 + LOAD_LIMIT_MS);
    assert_eq!(state(&p, 1), Some(State::Failed(Failure::TimedOut)));
    let at = run_of(&p, 1);
    came(&mut p, at, 200, 9);
    assert_eq!(state(&p, 1), Some(READY));
    p.tick(9 + LOAD_LIMIT_MS);
    assert_eq!(state(&p, 1), Some(READY));
}

#[test]
fn a_new_host_opens_every_page_and_the_old_ones_words_are_dropped() {
    let mut p = Pages::default();
    p.load(1, &page(1), Why::Live(9), 0).unwrap();
    assert!(p.take_todo().is_empty(), "no host yet");
    p.tick(LOAD_LIMIT_MS);
    assert_eq!(state(&p, 1), Some(State::Loading), "it waits for the host");
    let told = |p: &Pages| {
        let page = p.status(1).remove(0);
        (page.state, page.reason)
    };
    p.host_ended(Some("no CEF".into()), 1);
    assert_eq!(state(&p, 1), Some(State::Loading), "the host did not start");
    let why = Some("Prehliadač stránok nebeží. (no CEF)".to_string());
    let down = (State::Failed(Failure::Browser), why);
    assert_eq!(told(&p), down);
    p.load(1, &page(1), Why::Clicked, 1).unwrap();
    assert_eq!(told(&p), down, "asked for again, it is no more there");
    p.host_started(2);
    assert_eq!(told(&p), (State::Loading, None));
    assert_eq!(work(&mut p, 2).len(), 1);
    let old = run_of(&p, 1);
    came(&mut p, old, 200, 3);
    p.host_ended(None, 4);
    assert_eq!(told(&p), (State::Crashed, None));
    p.host_ended(Some("no CEF".into()), 4);
    assert_eq!(told(&p), down);
    p.host_started(5);
    assert!(matches!(work(&mut p, 5)[..], [Command::Open { .. }]));
    came(&mut p, old, 200, 6);
    p.crashed(old, false, 6);
    p.failed(old, Failure::TimedOut, 6);
    p.not_opened(old, 6);
    assert!(p.feed_of(old).is_none());
    assert_eq!(state(&p, 1), Some(State::Loading));
    let new = run_of(&p, 1);
    p.not_opened(new, 7);
    let failed = State::Failed(Failure::NotOpened);
    assert_eq!(told(&p), (failed, Some(Failure::NotOpened.text())));
    p.load(1, &page(1), Why::Live(9), 8).unwrap();
    assert!(matches!(work(&mut p, 8)[..], [Command::Open { .. }]));
}

#[test]
fn an_input_goes_only_to_a_page_that_can_take_it() {
    let mut p = started();
    let click = Input::Click {
        x: 1,
        y: 2,
        count: 1,
    };
    let off = Input::Click {
        x: 1920,
        y: 2,
        count: 1,
    };
    let key = Input::Key { key: Key::Enter };
    assert_eq!(p.input(1, click.clone(), 0), Err(Refused::NotLoaded));
    p.load(1, &page(1), Why::Ahead, 0).unwrap();
    assert_eq!(p.input(1, click.clone(), 0), Err(Refused::NotOpen));
    p.load(1, &page(1), Why::Clicked, 0).unwrap();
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
    came(&mut p, at, 200, 3);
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
    assert_eq!(NoHand::Full.text(), Full.text());
    assert_eq!(NoHand::Taken.text(), "Otvorená je iná stránka.");
    let this_pc = Failure::Address(WebPageError::ThisPc);
    assert_eq!(this_pc.text(), WebPageError::ThisPc.text());
    assert!(Full.text().contains(&MAX_LOADED.to_string()));
}

#[test]
fn each_presentation_has_its_own_live_page() {
    let mut p = started();
    p.load(1, &page(1), Why::Live(9), 1).unwrap();
    p.load(2, &page(2), Why::Live(8), 2).unwrap();
    p.load(3, &page(3), Why::Live(8), 3).unwrap();
    let live = |p: &Pages| p.status(4).iter().map(|s| s.live).collect::<Vec<_>>();
    assert_eq!(live(&p), [true, false, true]);
    p.load(4, &page(4), Why::Ahead, 4).unwrap();
    assert_eq!(ids(&p), [1, 3, 4], "both live ones stay");
    p.leave_program(8, 5);
    assert_eq!(live(&p), [true, false, false]);
    p.leave_program(7, 5);
    assert_eq!(live(&p), [true, false, false]);
}

#[test]
fn only_the_page_opened_last_takes_the_hand() {
    let mut p = started();
    ready(&mut p, 1, Why::Live(9), 1);
    ready(&mut p, 2, Why::Clicked, 2);
    let back = Input::Back;
    assert_eq!(p.input(1, back.clone(), 3), Err(Refused::NotOpen));
    assert!(!p.still_open(1) && p.still_open(2));
    assert_eq!(p.input(2, back.clone(), 3), Ok(()));
    p.load(1, &page(1), Why::Clicked, 4).unwrap();
    assert_eq!(p.input(2, back.clone(), 5), Err(Refused::NotOpen));
    assert_eq!(p.input(1, back.clone(), 5), Ok(()));
    // Nobody has a view of it: each input keeps it for a minute.
    assert!(p.is_clicked(1, 4 + CLICKED_MS) && !p.is_clicked(1, 5 + CLICKED_MS));
    assert_eq!(p.input(1, back, 900_000), Ok(()));
    assert!(p.is_clicked(1, 900_001));
}

#[test]
fn a_page_that_did_not_load_is_tried_again() {
    let mut p = started();
    p.load(1, &page(1), Why::Ahead, 0).unwrap();
    work(&mut p, 0);
    let at = run_of(&p, 1);
    let mut now = 1;
    for wait in [2_000, 10_000, 30_000, 60_000, 60_000] {
        p.failed(at, Failure::Network(-106), now);
        p.tick(now + wait - 1);
        assert_eq!(work(&mut p, now), []);
        now += wait;
        p.tick(now);
        assert!(matches!(work(&mut p, now)[..], [Command::Navigate { .. }]));
    }
    came(&mut p, at, 200, now);
    p.failed(at, Failure::Network(-106), now);
    p.tick(now + 2_000);
    assert_eq!(work(&mut p, now).len(), 1, "from the shortest wait again");
    // One that is only slow gets its time.
    now += 2_000 + LOAD_LIMIT_MS;
    p.tick(now);
    assert_eq!(state(&p, 1), Some(State::Failed(Failure::TimedOut)));
    p.tick(now + 59_999);
    assert_eq!(work(&mut p, now), []);
    p.tick(now + 60_000);
    assert_eq!(work(&mut p, now).len(), 1);
    // A refused address too: a name may come back.
    p.load(2, &page(2), Why::Ahead, now).unwrap();
    p.take_todo();
    let two = run_of(&p, 2);
    let gone = Failure::Address(WebPageError::NotFound);
    p.checked(two, "https://p2.sk/", Err(gone), now);
    p.tick(now + 2_000);
    assert_eq!(p.take_todo().len(), 1);
}

#[test]
fn the_program_gets_a_page_only_when_it_is_there() {
    let mut p = started();
    let is_open = |p: &Pages| p.entries[&1].feed.is_open();
    p.load(1, &page(1), Why::Live(9), 0).unwrap();
    work(&mut p, 0);
    let at = run_of(&p, 1);
    p.tick(SHOW_LOADING_MS - 1);
    assert!(!is_open(&p));
    came(&mut p, at, 200, 100);
    assert!(is_open(&p));
    p.loading(at, 200);
    assert!(is_open(&p), "a link is followed on the wall");
    p.failed(at, Failure::Network(-105), 300);
    assert!(!is_open(&p));
    p.tick(300 + 2_000);
    work(&mut p, 2_300);
    p.loading(at, 2_300);
    p.tick(2_300 + 4 * SHOW_LOADING_MS);
    assert!(!is_open(&p), "nothing has come of it: an empty page");
    p.committed(at, 30_000);
    p.tick(29_999 + SHOW_LOADING_MS);
    assert!(!is_open(&p));
    // Another part of it, or a link in it: the document still stands.
    p.loading(at, 30_000);
    p.tick(30_000 + SHOW_LOADING_MS);
    assert!(is_open(&p), "one that never ends loading");
    p.crashed(at, false, 40_000);
    assert!(!is_open(&p));
    p.tick(41_000);
    p.tick(41_000 + SHOW_LOADING_MS);
    assert!(!is_open(&p), "the document before the crash is gone");
    came(&mut p, at, 200, 50_000);
    p.edit(1, &page(5), 50_001);
    assert!(!is_open(&p), "the old address stays till the new is there");
}

#[test]
fn a_page_on_the_wall_is_never_taken_away_for_slowness() {
    let mut p = started();
    let is_open = |p: &Pages| p.entries[&1].feed.is_open();
    p.load(1, &page(1), Why::Live(9), 0).unwrap();
    work(&mut p, 0);
    let at = run_of(&p, 1);
    p.loading(at, 1);
    p.committed(at, 2);
    // Its end never comes.
    for s in 1..=600 {
        p.tick(s * 1_000);
        assert_eq!(work(&mut p, 0), [], "not loaded again at {s} s");
    }
    assert!(is_open(&p));
    assert_eq!(state(&p, 1), Some(State::Loading));
    // Nor does the end of a link that was followed in it.
    came(&mut p, at, 200, 600_000);
    p.loading(at, 700_000);
    for s in 700..=900 {
        p.tick(s * 1_000);
    }
    p.committed(at, 900_000);
    for s in 900..=1_100 {
        p.tick(s * 1_000);
    }
    assert!(is_open(&p));
    assert_eq!(work(&mut p, 0), []);
    // One that says it is there although it was not awaited.
    came(&mut p, at, 200, 1_100_000);
    p.committed(at, 1_100_001);
    assert_eq!(state(&p, 1), Some(State::Loading));
}

#[test]
fn a_slow_page_that_comes_after_its_time_is_not_loaded_again() {
    let mut p = started();
    p.load(1, &page(1), Why::Live(9), 0).unwrap();
    work(&mut p, 0);
    let at = run_of(&p, 1);
    p.tick(LOAD_LIMIT_MS);
    assert_eq!(state(&p, 1), Some(State::Failed(Failure::TimedOut)));
    p.committed(at, LOAD_LIMIT_MS + 50_000);
    assert_eq!(state(&p, 1), Some(State::Loading));
    p.tick(LOAD_LIMIT_MS + 60_000);
    assert_eq!(work(&mut p, 0), [], "it is coming");
    assert!(p.entries[&1].feed.is_open());
}

#[test]
fn only_a_click_takes_the_hand_from_another_page() {
    let mut p = started();
    p.take(1, &page(1), true, 0).unwrap();
    // The view of what plays, and one that joins again.
    let hour = 3_600_000;
    assert_eq!(p.take(2, &page(2), false, hour), Err(NoHand::Taken));
    assert_eq!(ids(&p), [1], "nothing is loaded for it");
    assert_eq!(p.take(1, &page(1), false, hour), Ok(()), "its own page");
    assert_eq!(p.take(2, &page(2), true, hour), Ok(()));
    // The views of page 1 end now; that is no matter of page 2's.
    p.view_closed(1, false, hour);
    p.view_closed(1, true, hour);
    assert!(p.is_clicked(2, 2 * hour) && !p.may_take(1, 2 * hour));
    for n in [3, 4] {
        p.load(n, &kept(n), Why::Ahead, 3).unwrap();
    }
    p.load(2, &kept(2), Why::Ahead, 3).unwrap();
    assert_eq!(p.take(5, &page(5), true, 4), Err(NoHand::Full));
    p.view_closed(5, true, 4);
    assert!(p.is_clicked(2, 5), "a refused view changes nothing");
    p.view_closed(2, false, hour + 1);
    assert!(
        p.may_take(1, hour + 1),
        "no other page's broken view holds it"
    );
}

/// One operator goes from page to page.
#[test]
fn the_hand_is_free_when_the_last_view_is_closed() {
    let mut p = started();
    p.take(1, &page(1), true, 0).unwrap();
    p.take(1, &page(1), false, 10).unwrap();
    p.input(1, Input::Reload, 20).unwrap();
    p.view_closed(1, false, 30);
    assert_eq!(p.take(2, &page(2), false, 31), Err(NoHand::Taken));
    p.view_closed(1, false, 40);
    assert!(p.may_take(2, 40) && !p.is_clicked(1, 40));
    assert_eq!(p.take(2, &page(2), false, 40), Ok(()));
    // A broken line has the time to join again.
    p.view_closed(2, true, 100);
    let last = 99 + REJOIN_MS;
    assert_eq!(p.take(1, &page(1), false, last), Err(NoHand::Taken));
    assert_eq!(p.take(2, &page(2), false, last), Ok(()));
    p.view_closed(2, true, 200);
    assert_eq!(p.take(1, &page(1), false, 200 + REJOIN_MS), Ok(()));
    p.view_closed(1, false, 9_000);
    // Opened by the API, it stays for its minute whatever view comes and goes.
    p.load(1, &page(1), Why::Clicked, 10_000).unwrap();
    p.take(1, &page(1), false, 11_000).unwrap();
    p.view_closed(1, true, 12_000);
    let last = 9_999 + CLICKED_MS;
    assert!(p.is_clicked(1, last) && !p.is_clicked(1, last + 1));
}

#[test]
fn a_closed_view_counts_as_use() {
    let mut p = started();
    p.take(1, &page(1), true, 0).unwrap();
    ready(&mut p, 2, Why::Ahead, 50);
    ready(&mut p, 3, Why::Live(9), 60);
    p.view_closed(1, false, 100);
    p.leave_program(9, 70);
    p.load(3, &page(3), Why::Ahead, 80).unwrap();
    p.load(4, &page(4), Why::Live(9), 101).unwrap();
    assert_eq!(ids(&p), [1, 3, 4]);
}

/// A download, an answer without content, a navigation given up: the browser
/// leaves the page before it.
#[test]
fn an_address_that_brings_no_page_is_said_and_the_old_page_is_not_shown() {
    let mut p = started();
    ready(&mut p, 1, Why::Live(9), 0);
    let at = run_of(&p, 1);
    p.edit(1, &page(5), 10);
    work(&mut p, 10);
    p.loading(at, 20);
    p.loaded(at, 200, 30);
    let none = Some(State::Failed(Failure::NotAPage));
    assert_eq!(state(&p, 1), none);
    assert!(!p.entries[&1].feed.is_open());
    // Not a hundred downloads an hour.
    p.tick(29 + 60_000);
    assert_eq!(work(&mut p, 0), []);
    p.tick(30 + 60_000);
    assert_eq!(work(&mut p, 0).len(), 1);
    // The first address of a page.
    p.load(2, &page(2), Why::Ahead, 0).unwrap();
    work(&mut p, 0);
    let two = run_of(&p, 2);
    p.loading(two, 1);
    p.given_up(two, 2);
    assert_eq!(state(&p, 2), none);
    // One that replaced it still comes.
    came(&mut p, two, 200, 3);
    assert_eq!(state(&p, 2), Some(READY));
    // A link to a file: the page it is on stays.
    p.loading(two, 4);
    p.loaded(two, 200, 5);
    assert_eq!(state(&p, 2), Some(READY));
    assert!(p.entries[&2].feed.is_open());
    // The document stands and goes on by itself to a file.
    p.edit(2, &page(6), 6);
    p.committed(two, 7);
    p.given_up(two, 8);
    assert_eq!(state(&p, 2), Some(State::Loading));
    // What follows another failure is its effect.
    p.edit(2, &page(7), 9);
    p.failed(two, Failure::Network(-102), 10);
    p.loaded(two, 200, 11);
    assert_eq!(state(&p, 2), Some(State::Failed(Failure::Network(-102))));
    assert_eq!(Failure::NotAPage.text(), "Adresa nie je stránka.");
}

#[test]
fn the_volume_reaches_the_feed() {
    let mut p = started();
    let loud = |gain_db| WebPage { gain_db, ..page(1) };
    p.load(1, &loud(-6.0), Why::Ahead, 0).unwrap();
    assert_eq!(p.entries[&1].feed.gain_db(), -6.0);
    p.edit(1, &loud(3.5), 1);
    assert_eq!(p.entries[&1].feed.gain_db(), 3.5);
}
