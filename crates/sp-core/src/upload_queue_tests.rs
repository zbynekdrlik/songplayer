//! #377: the app's upload queue.

use super::*;

fn three() -> UploadQueue {
    let mut q = UploadQueue::default();
    q.add(7, "a.png");
    q.add(7, "b.mp4");
    q.add(9, "c.mp3");
    q
}

#[test]
fn files_go_one_after_another_in_the_order_they_were_added() {
    let mut q = three();
    assert_eq!(q.take_next(), Some((0, 7)));
    assert_eq!(q.take_next(), None, "one at a time");
    q.done(0);
    assert_eq!(q.take_next(), Some((1, 7)));
    q.failed(1, "časť 1 → 500");
    assert_eq!(q.take_next(), Some((2, 9)), "a failed file holds nobody");
    q.done(2);
    assert_eq!(q.take_next(), None, "nothing waits");
    // A file added later goes to the back, with a new key.
    assert_eq!(q.add(7, "d.png"), 3);
    assert_eq!(q.take_next(), Some((3, 7)));
}

#[test]
fn busy_while_anything_is_to_be_sent_or_sending() {
    let mut q = UploadQueue::default();
    assert!(!q.busy());
    q.add(1, "a");
    assert!(q.busy(), "waiting");
    q.take_next();
    assert!(q.busy(), "sending");
    q.failed(0, "x");
    assert!(!q.busy(), "only a failed one left");
    q.add(1, "b");
    q.take_next();
    q.done(1);
    assert!(!q.busy());
}

#[test]
fn progress_and_done_touch_only_their_file() {
    let mut q = three();
    q.take_next();
    q.progress(0, 45);
    q.progress(1, 10);
    q.progress(99, 10);
    let p: Vec<u32> = q.entries().iter().map(|e| e.percent).collect();
    assert_eq!(p, vec![45, 10, 0]);
    q.progress(0, 250);
    assert_eq!(q.entries()[0].percent, 100, "capped");
    q.done(0);
    let keys: Vec<u64> = q.entries().iter().map(|e| e.key).collect();
    assert_eq!(keys, vec![1, 2]);
}

#[test]
fn only_a_failed_file_is_dismissed() {
    let mut q = three();
    q.take_next();
    q.dismiss(0);
    q.dismiss(1);
    assert_eq!(q.entries().len(), 3, "sending and waiting stay");
    q.failed(0, "x");
    q.dismiss(0);
    let keys: Vec<u64> = q.entries().iter().map(|e| e.key).collect();
    assert_eq!(keys, vec![1, 2]);
}

#[test]
fn a_presentation_sees_only_its_own_files() {
    let q = three();
    let names: Vec<String> = q.of(7).into_iter().map(|e| e.name).collect();
    assert_eq!(names, vec!["a.png", "b.mp4"]);
    assert_eq!(q.of(9).len(), 1);
    assert!(q.of(8).is_empty());
}

#[test]
fn the_tile_says_what_happens_to_its_file() {
    let mut q = three();
    q.take_next();
    q.progress(0, 45);
    q.failed(2, "časť 1 → 500");
    let t: Vec<String> = q.entries().iter().map(|e| e.tile_text()).collect();
    assert_eq!(
        t,
        vec![
            "nahrávam 45 %",
            "čaká na odoslanie",
            "nahrávanie zlyhalo: časť 1 → 500"
        ]
    );
    assert!(q.entries()[1].waiting());
    assert!(!q.entries()[0].waiting());
    assert!(!q.entries()[2].waiting());
}

#[test]
fn the_summary_names_the_file_sending_and_counts_the_rest() {
    let mut q = UploadQueue::default();
    assert_eq!(q.summary(), None, "idle and clean");
    q.add(7, "a.png");
    assert_eq!(q.summary().as_deref(), Some("Nahrávam · čaká 1"));
    q.take_next();
    q.progress(0, 45);
    assert_eq!(q.summary().as_deref(), Some("Nahrávam „a.png“ 45 %"));
    q.add(7, "b.mp4");
    q.add(7, "c.mp3");
    assert_eq!(
        q.summary().as_deref(),
        Some("Nahrávam „a.png“ 45 % · čaká 2")
    );
    q.failed(0, "x");
    assert_eq!(
        q.summary().as_deref(),
        Some("Nahrávam · čaká 2 · zlyhalo 1")
    );
    q.take_next();
    assert_eq!(
        q.summary().as_deref(),
        Some("Nahrávam „b.mp4“ 0 % · čaká 1 · zlyhalo 1")
    );
    q.done(1);
    q.take_next();
    q.done(2);
    assert_eq!(q.summary().as_deref(), Some("Nahrávanie zlyhalo: 1"));
    q.dismiss(0);
    assert_eq!(q.summary(), None);
}

#[test]
fn a_deleted_presentation_takes_all_its_files_with_it() {
    let mut q = three();
    q.add(9, "d.png");
    assert_eq!(q.take_next(), Some((0, 7)));
    q.failed(0, "x");
    assert_eq!(q.take_next(), Some((1, 7)));
    assert_eq!(q.forget_presentation(7), vec![0, 1]);
    let keys: Vec<u64> = q.entries().iter().map(|e| e.key).collect();
    assert_eq!(keys, vec![2, 3], "the other presentation's files stay");
    // The end of the one that was being sent finds nothing.
    q.done(1);
    q.failed(1, "404");
    assert_eq!(q.entries().len(), 2);
    assert_eq!(q.take_next(), Some((2, 9)), "the next one goes");
    assert_eq!(q.forget_presentation(5), Vec::<u64>::new());
}

#[test]
fn the_line_leads_to_a_failure_first_then_the_file_being_sent() {
    let mut q = UploadQueue::default();
    assert_eq!(q.focus(), None);
    q.add(3, "a");
    q.add(4, "b");
    q.add(5, "c");
    assert_eq!(q.focus(), Some(3), "the first waiting one");
    q.take_next();
    q.failed(0, "x");
    q.take_next();
    assert_eq!(q.focus(), Some(3), "a failure before the file being sent");
    q.dismiss(0);
    assert_eq!(
        q.focus(),
        Some(4),
        "the file being sent before a waiting one"
    );
    q.done(1);
    assert_eq!(q.focus(), Some(5));
}

#[test]
fn a_file_is_found_by_its_key() {
    let q = three();
    assert_eq!(q.entry(1).map(|e| e.name.as_str()), Some("b.mp4"));
    assert_eq!(q.entry(3), None);
}
