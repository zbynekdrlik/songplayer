//! Tests of a page's questions for files (#415).

use std::path::PathBuf;

use sp_web::ask::MAX_FILES;
use sp_web::protocol::{Command, Page};

use super::super::tests::{came, page, run_of, started, work};
use super::*;
use crate::web_host::files::tests::gone;

/// Page 1 in the hand of a view, asking for files as its first question.
fn asking(many: bool) -> (Pages, Page) {
    let mut p = started();
    p.take(1, &page(1), true, 0).unwrap();
    work(&mut p, 0);
    let at = run_of(&p, 1);
    came(&mut p, at, 200, 0);
    let any = Question::file(many, Vec::<String>::new());
    assert!(p.asked(at, 9, "a.sk".into(), any));
    (p, at)
}

fn write(slot: &Slot) {
    std::fs::create_dir_all(slot.path.parent().unwrap()).unwrap();
    std::fs::write(&slot.path, "x").unwrap();
}

#[test]
fn only_files_that_came_whole_are_given_to_the_page() {
    let (mut p, page) = asking(true);
    let dir = PathBuf::from("x");
    let slot = |p: &mut Pages, name| p.file_slot(1, 1, &dir, name).unwrap();
    let first = slot(&mut p, "a.PNG");
    let second = slot(&mut p, "b.txt");
    let third = slot(&mut p, "c");
    assert_eq!([first.number, second.number, third.number], [1, 2, 3]);
    assert_eq!(first.path, dir.join("1").join("subor-1.png"));
    assert!(p.file_came(1, 1, &first) && p.file_came(1, 1, &third));
    for wrong in [&[][..], &[0], &[2], &[1, 2], &[4], &[1, 4]] {
        assert!(!p.answer_files(1, 1, wrong), "{wrong:?}");
    }
    assert!(!p.answer_files(1, 2, &[1]));
    assert!(!p.answer_files(2, 1, &[1]));
    assert_eq!(work(&mut p, 1), []);
    assert!(p.answer_files(1, 1, &[3, 1]));
    let paths = [&third, &first].map(|s| s.path.to_str().unwrap().to_string());
    let answer = Answer::Files {
        paths: paths.to_vec(),
    };
    let sent = Command::Answer {
        page,
        ask: 9,
        answer,
    };
    assert_eq!(work(&mut p, 1), [sent]);
    // The question is over for a file that is still on its way.
    assert!(!p.file_came(1, 1, &second));
    let late = p.file_slot(1, 1, &dir, "d").err();
    assert_eq!(late, Some(NoSlot::NotAsked));
}

#[test]
fn a_question_for_one_file_takes_one() {
    let (mut p, _) = asking(false);
    let dir = PathBuf::from("x");
    for _ in 0..2 {
        let slot = p.file_slot(1, 1, &dir, "a").unwrap();
        assert!(p.file_came(1, 1, &slot));
    }
    assert!(!p.answer_files(1, 1, &[1, 2]));
    assert!(p.answer_files(1, 1, &[2]));
}

#[test]
fn there_is_a_place_only_for_a_question_for_files() {
    let (mut p, at) = asking(true);
    p.asked(at, 10, "a.sk".into(), Question::confirm("?"));
    let dir = PathBuf::from("x");
    let place = |p: &mut Pages, id, ask| p.file_slot(id, ask, &dir, "a").err();
    assert_eq!(place(&mut p, 1, 2), Some(NoSlot::NotAsked));
    assert_eq!(place(&mut p, 1, 3), Some(NoSlot::NotAsked));
    assert_eq!(place(&mut p, 2, 1), Some(NoSlot::NotAsked));
    // Those of a choice that did not arrive whole do not use the answer up.
    for n in 0..2 * MAX_FILES {
        assert_eq!(place(&mut p, 1, 1), None, "{n}");
    }
    let last = p.file_slot(1, 1, &dir, "a").unwrap();
    assert!(p.file_came(1, 1, &last) && p.answer_files(1, 1, &[last.number]));
}

#[test]
fn given_files_stay_until_the_page_is_closed_others_go_with_the_question() {
    let dir = tempfile::tempdir().unwrap();
    type Over = fn(&mut Pages);
    let overs: [Over; 3] = [
        |p| p.close(1),
        |p| p.host_ended(None, 5),
        |p| {
            let at = run_of(p, 1);
            p.crashed(at, true, 5)
        },
    ];
    for over in overs {
        let (mut p, at) = asking(true);
        let slot = p.file_slot(1, 1, dir.path(), "a").unwrap();
        write(&slot);
        p.file_came(1, 1, &slot);
        assert!(p.answer_files(1, 1, &[1]));
        let given = slot.path.clone();
        drop(slot);
        let any = Question::file(true, Vec::<String>::new());
        p.asked(at, 11, "a.sk".into(), any);
        let slot = p.file_slot(1, 2, dir.path(), "a").unwrap();
        write(&slot);
        p.file_came(1, 2, &slot);
        assert!(p.answer(1, 2, Answer::Cancel));
        let not_given = slot.path.clone();
        assert!(not_given.exists(), "an upload may still write");
        drop(slot);
        assert!(gone(not_given.parent().unwrap()));
        p.committed(at, 4);
        p.crashed(at, false, 4);
        assert!(given.exists());
        over(&mut p);
        assert!(gone(given.parent().unwrap()));
    }
}
