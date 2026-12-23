use std::collections::VecDeque;

use super::*;

/// A PC in seconds: each app's end is scripted, a sleep moves the clock.
#[derive(Default)]
struct Fake {
    now_s: u32,
    /// Ends of the apps, the first one's first.
    ends: VecDeque<(Option<u32>, bool, u64)>,
    starts: Vec<(u32, u32)>,
    start_errors: VecDeque<String>,
    /// From this second on.
    logging_off_at: Option<u32>,
    app_runs_at: Option<u32>,
    /// Helpers run until this second, or until they are ended this often.
    helpers_until: u32,
    helper_kills_needed: usize,
    helper_kills: Vec<u32>,
    /// The helpers cannot be listed.
    blind: bool,
    records: Vec<CrashEnd>,
    /// Whether each record can be written, the first one's first; then yes.
    writable: VecDeque<bool>,
    /// What each start was told about them.
    unrecorded: Vec<bool>,
    log: Vec<String>,
}

impl System for Fake {
    type App = ();

    fn wait_end(&mut self, (): ()) -> Ended {
        let (exit_code, planned, ran_s) = self.ends.pop_front().expect("one app too many");
        Ended {
            exit_code,
            planned,
            at_ms: self.now_ms(),
            ran_s,
        }
    }

    fn logging_off(&mut self) -> bool {
        self.logging_off_at.is_some_and(|at| self.now_s >= at)
    }

    fn app_runs(&mut self) -> bool {
        self.app_runs_at.is_some_and(|at| self.now_s >= at)
    }

    fn helpers(&mut self) -> Result<Vec<String>, String> {
        if self.blind {
            return Err("the process list: refused".to_string());
        }
        let gone =
            self.now_s >= self.helpers_until && self.helper_kills.len() >= self.helper_kills_needed;
        Ok(if gone {
            Vec::new()
        } else {
            vec!["sp-audio-host.exe".to_string()]
        })
    }

    fn end_helpers(&mut self) {
        self.helper_kills.push(self.now_s);
    }

    fn start(&mut self, streak: u32, unrecorded: bool) -> Result<(), String> {
        self.unrecorded.push(unrecorded);
        self.starts.push((self.now_s, streak));
        self.start_errors.pop_front().map_or(Ok(()), Err)
    }

    fn sleep_1s(&mut self) {
        self.now_s += 1;
        assert!(self.now_s < 5_000, "waits for ever");
    }

    fn now_ms(&mut self) -> i64 {
        i64::from(self.now_s) * 1000
    }

    fn record(&mut self, end: CrashEnd) -> bool {
        self.records.push(end);
        self.writable.pop_front().unwrap_or(true)
    }

    fn log(&mut self, line: &str) {
        self.log.push(line.to_string());
    }
}

const CRASH: Option<u32> = Some(0xC000_0005);

fn kept(mut fake: Fake) -> Fake {
    keep(&mut fake, ());
    fake
}

fn ends(ends: &[(Option<u32>, bool, u64)]) -> Fake {
    Fake {
        ends: ends.iter().copied().collect(),
        ..Fake::default()
    }
}

#[test]
fn a_planned_end_is_left_alone() {
    for end in [(Some(0), false, 50), (CRASH, true, 50)] {
        let fake = kept(ends(&[end]));
        assert!(fake.starts.is_empty());
        assert!(fake.records.is_empty());
        assert_eq!(fake.log.len(), 1);
    }
}

#[test]
fn a_crash_is_recorded_and_the_app_is_back_in_two_seconds() {
    let fake = kept(ends(&[(CRASH, false, 1234), (Some(0), false, 9)]));
    assert_eq!(fake.starts, [(2, 1)]);
    assert_eq!(
        fake.records,
        [CrashEnd {
            at_ms: 0,
            exit_code: CRASH,
            ran_s: 1234,
            streak: 1,
            restart_in_s: Some(2),
        }]
    );
    assert!(fake.log[0].contains("0xC0000005"), "{:?}", fake.log);
}

#[test]
fn a_row_of_crashes_waits_longer_and_ends() {
    let fake = kept(ends(&[(Some(1), false, 3); 6]));
    let starts = [2, 7, 22, 82, 382];
    let started: Vec<u32> = fake.starts.iter().map(|s| s.0).collect();
    assert_eq!(started, starts);
    let streaks: Vec<u32> = fake.starts.iter().map(|s| s.1).collect();
    assert_eq!(streaks, [1, 2, 3, 4, 5]);
    let last = fake.records.last().unwrap();
    assert_eq!((last.streak, last.restart_in_s), (6, None));
    assert!(fake.log.last().unwrap().contains("not started again"));
}

#[test]
fn an_app_that_ran_ten_minutes_starts_a_new_row() {
    let fake = kept(ends(&[
        (Some(1), false, 3),
        (Some(1), false, 600),
        (Some(0), false, 1),
    ]));
    let streaks: Vec<u32> = fake.records.iter().map(|r| r.streak).collect();
    assert_eq!(streaks, [1, 1]);
}

#[test]
fn an_app_somebody_else_started_is_left_to_its_own_keeper() {
    // At once (a second start that found the first one running) ...
    let mut fake = ends(&[(Some(1), false, 1)]);
    fake.app_runs_at = Some(0);
    let fake = kept(fake);
    assert!(fake.starts.is_empty() && fake.records.is_empty());
    // ... or during the wait.
    let mut fake = ends(&[(Some(1), false, 1)]);
    fake.app_runs_at = Some(1);
    let fake = kept(fake);
    assert!(fake.starts.is_empty());
    assert_eq!((fake.records.len(), fake.now_s), (1, 1));
}

#[test]
fn a_log_off_is_never_undone() {
    for at in [0, 2] {
        let mut fake = ends(&[(Some(1), false, 1)]);
        fake.logging_off_at = Some(at);
        let fake = kept(fake);
        assert!(fake.starts.is_empty(), "{at}");
        assert_eq!(fake.now_s, at);
        assert!(fake.log.last().unwrap().contains("logs off"));
    }
}

#[test]
fn nothing_starts_while_a_helper_of_the_old_app_runs() {
    let mut fake = ends(&[(Some(1), false, 1), (Some(0), false, 1)]);
    fake.helpers_until = 10;
    let fake = kept(fake);
    assert_eq!(fake.starts, [(10, 1)]);
    assert!(fake.helper_kills.is_empty());
}

#[test]
fn a_helper_that_stays_is_ended_after_15_s_and_15_s_later_again() {
    let mut fake = ends(&[(Some(1), false, 1), (Some(0), false, 1)]);
    fake.helper_kills_needed = 2;
    let fake = kept(fake);
    assert_eq!(fake.helper_kills, [17, 32]);
    assert_eq!(fake.starts, [(32, 1)]);
}

#[test]
fn a_helper_that_never_goes_does_not_keep_the_app_down() {
    let mut fake = ends(&[(Some(1), false, 1), (Some(0), false, 1)]);
    fake.helpers_until = u32::MAX;
    let fake = kept(fake);
    // 2 s of the crash's own wait, 15 s, and 30 s after the first attempt.
    assert_eq!(fake.helper_kills, [17, 32, 47]);
    assert_eq!(fake.starts, [(47, 1)]);
    let told = |l: &&String| l.contains("started all the same") && l.contains("sp-audio-host.exe");
    assert_eq!(fake.log.iter().filter(told).count(), 1, "{:?}", fake.log);
}

#[test]
fn helpers_that_cannot_be_listed_do_not_keep_the_app_down() {
    let mut fake = ends(&[(Some(1), false, 1), (Some(0), false, 1)]);
    fake.blind = true;
    let fake = kept(fake);
    assert_eq!(fake.starts, [(47, 1)]);
    let told = |l: &&String| l.contains("started all the same") && l.contains("refused");
    assert_eq!(fake.log.iter().filter(told).count(), 1, "{:?}", fake.log);
}

#[test]
fn a_helper_wait_ends_when_somebody_starts_the_app() {
    let mut fake = ends(&[(Some(1), false, 1)]);
    fake.helpers_until = 100;
    fake.app_runs_at = Some(20);
    let fake = kept(fake);
    assert!(fake.starts.is_empty());
    assert_eq!(fake.now_s, 20);
}

#[test]
fn a_start_that_fails_counts_as_a_crash() {
    let mut fake = ends(&[(Some(1), false, 700), (Some(0), false, 1)]);
    fake.start_errors.push_back("no such file".to_string());
    let fake = kept(fake);
    assert_eq!(fake.starts, [(2, 1), (7, 2)]);
    let failed = &fake.records[1];
    assert_eq!((failed.at_ms, failed.exit_code), (2_000, None));
    assert_eq!((failed.ran_s, failed.streak), (0, 2));
}

/// #414 review: a crash the record lacks reaches the app, and stays told.
#[test]
fn the_app_is_told_that_the_record_lacks_a_crash() {
    let mut fake = ends(&[(Some(1), false, 3); 5]);
    fake.ends.push_back((Some(0), false, 3));
    fake.writable = [true, false, false, true].into();
    assert_eq!(kept(fake).unrecorded, [false, true, true, true, true]);
}
