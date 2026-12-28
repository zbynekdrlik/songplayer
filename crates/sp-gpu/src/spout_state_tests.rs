//! Tests for the Spout sender's registration state machine (#223 S1b).

use super::{
    ACCESS_HELD, ACCESS_TIMEOUT_US, AccessHeld, AfterSend, BeforeSend, FirstSendFacts, ListCheck,
    Listed, MAX_ACCESS_HELD, MAX_UNREADABLE, NOT_LISTED, REGISTRATION_FAILED, RELIST_EVERY,
    Registration, TAKEN, UNREADABLE, access_held, after_send, before_send, claim, list_check,
};
use crate::error::GpuError;

fn facts(initialized: bool, name_matches: bool, listed: Listed) -> FirstSendFacts {
    FirstSendFacts {
        initialized,
        name_matches,
        listed,
    }
}

/// A `listed` question that must not be asked.
fn never_listed() -> Listed {
    panic!("the names list must not be read here")
}

/// A `held` question that must not be asked.
fn never_held() -> bool {
    panic!("the list's holder must not be read here")
}

/// The first-send facts that must not be gathered.
fn never_facts() -> FirstSendFacts {
    panic!("the first-send facts must not be gathered here")
}

/// The two states a sender is checked in after a send.
const UNCHECKED: [Registration; 2] = [Registration::Fresh, Registration::Unconfirmed(0)];

#[test]
fn the_shim_s_list_answer_is_yes_no_or_unknown() {
    assert_eq!(Listed::from_code(1), Listed::Yes);
    assert_eq!(Listed::from_code(0), Listed::No);
    for code in [-1, 2, 4] {
        assert_eq!(Listed::from_code(code), Listed::Unknown, "{code}");
    }
}

#[test]
fn the_reasons_say_what_happened() {
    assert_eq!(TAKEN, "another sender took the name before its first send");
    assert_eq!(
        NOT_LISTED,
        "Spout did not list it (its list was full or locked, or another program's clean-up dropped it)"
    );
    assert_eq!(REGISTRATION_FAILED, "Spout could not register it");
    assert_eq!(
        UNREADABLE,
        "Spout's list stayed unreadable, so its listing was never confirmed"
    );
    // Up to 30 sends, each list read waiting up to 67 ms: about 2 s.
    assert_eq!(MAX_UNREADABLE, 30);
}

#[test]
fn a_listed_name_is_taken_at_create_and_never_claimed() {
    let taken = Err(GpuError::SpoutNameTaken {
        name: "SP-program-MAX".to_owned(),
    });
    assert_eq!(
        claim(Listed::Yes, || panic!("never claimed"), "SP-program-MAX"),
        taken
    );
    // Spout renamed it while claiming: another sender listed it meanwhile.
    assert_eq!(claim(Listed::No, || 1, "SP-program-MAX"), taken);
}

#[test]
fn a_free_or_unreadable_list_lets_the_name_be_claimed() {
    // Unknown: Spout's own FindSenderName reads an unreadable list as free.
    for listed in [Listed::No, Listed::Unknown] {
        let mut claimed = false;
        let verdict = claim(
            listed,
            || {
                claimed = true;
                0
            },
            "SP-program-MAX",
        );
        assert_eq!(verdict, Ok(()), "{listed:?}");
        assert!(claimed, "{listed:?}: the name is given to spoutDX");
    }
    assert_eq!(
        claim(Listed::No, || 4, "n"),
        Err(GpuError::Spout {
            call: "spout_sender_claim_name",
            code: 4
        })
    );
}

#[test]
fn a_fresh_sender_whose_name_was_listed_since_is_refused_before_it_sends() {
    assert_eq!(
        before_send(Registration::Fresh, || Listed::Yes),
        BeforeSend::Refuse(TAKEN)
    );
    for listed in [Listed::No, Listed::Unknown] {
        assert_eq!(
            before_send(Registration::Fresh, || listed),
            BeforeSend::Send,
            "{listed:?}"
        );
    }
}

#[test]
fn a_registered_sender_sends_without_reading_the_list() {
    for state in [
        Registration::Unconfirmed(0),
        Registration::Unconfirmed(MAX_UNREADABLE - 1),
        Registration::Confirmed,
    ] {
        assert_eq!(
            before_send(state, never_listed),
            BeforeSend::Send,
            "{state:?}"
        );
    }
}

#[test]
fn a_refused_sender_stays_refused_and_sends_nothing() {
    for why in [TAKEN, NOT_LISTED, REGISTRATION_FAILED, UNREADABLE] {
        assert_eq!(
            before_send(Registration::Refused(why), never_listed),
            BeforeSend::Refused(why)
        );
        assert_eq!(
            after_send(Registration::Refused(why), 0, never_facts),
            AfterSend::Refuse(why)
        );
    }
}

#[test]
fn a_confirmed_sender_shares_or_loses_a_frame_without_any_check() {
    assert_eq!(
        after_send(Registration::Confirmed, 0, never_facts),
        AfterSend::Shared(Registration::Confirmed)
    );
    for code in [3, 4, 5] {
        assert_eq!(
            after_send(Registration::Confirmed, code, never_facts),
            AfterSend::Lost {
                code,
                next: Registration::Confirmed
            }
        );
    }
}

#[test]
fn a_first_send_under_its_name_is_confirmed_or_refused_by_the_list() {
    for state in UNCHECKED {
        let after = |listed| after_send(state, 0, || facts(true, true, listed));
        assert_eq!(
            after(Listed::Yes),
            AfterSend::Shared(Registration::Confirmed),
            "{state:?}"
        );
        assert_eq!(
            after(Listed::No),
            AfterSend::Refuse(NOT_LISTED),
            "{state:?}"
        );
    }
}

#[test]
fn an_unreadable_list_is_checked_again_up_to_its_bound() {
    let unknown = || facts(true, true, Listed::Unknown);
    assert_eq!(
        after_send(Registration::Fresh, 0, unknown),
        AfterSend::Shared(Registration::Unconfirmed(1))
    );
    assert_eq!(
        after_send(Registration::Unconfirmed(1), 0, unknown),
        AfterSend::Shared(Registration::Unconfirmed(2))
    );
    assert_eq!(
        after_send(Registration::Unconfirmed(MAX_UNREADABLE - 2), 0, unknown),
        AfterSend::Shared(Registration::Unconfirmed(MAX_UNREADABLE - 1))
    );
    // The MAX_UNREADABLE-th unreadable check in a row refuses it.
    assert_eq!(
        after_send(Registration::Unconfirmed(MAX_UNREADABLE - 1), 0, unknown),
        AfterSend::Refuse(UNREADABLE)
    );
    // A readable list confirms it at any count.
    assert_eq!(
        after_send(Registration::Unconfirmed(MAX_UNREADABLE - 1), 0, || {
            facts(true, true, Listed::Yes)
        }),
        AfterSend::Shared(Registration::Confirmed)
    );
}

#[test]
fn a_send_spout_registered_under_another_name_is_refused() {
    // Spout renamed it `<name>_1`, whatever the list holds and whether or
    // not the rest of the registration went through.
    for state in UNCHECKED {
        for code in [0, 3] {
            for initialized in [true, false] {
                for listed in [Listed::Yes, Listed::No, Listed::Unknown] {
                    assert_eq!(
                        after_send(state, code, || facts(initialized, false, listed)),
                        AfterSend::Refuse(TAKEN),
                        "{state:?} {code} {initialized} {listed:?}"
                    );
                }
            }
        }
    }
}

#[test]
fn a_send_that_registered_nothing_refuses_the_sender() {
    for code in [3, 4] {
        assert_eq!(
            after_send(Registration::Fresh, code, || facts(false, true, Listed::No)),
            AfterSend::Refuse(REGISTRATION_FAILED),
            "{code}"
        );
    }
}

#[test]
fn a_failed_send_after_the_registration_loses_only_the_frame() {
    for code in [3, 4] {
        // Registered by this send: unconfirmed, so the next send skips the
        // pre-send check (it would find its own name) and confirms it.
        let lost = after_send(Registration::Fresh, code, registered_facts);
        assert_eq!(
            lost,
            AfterSend::Lost {
                code,
                next: Registration::Unconfirmed(0)
            },
            "{code}"
        );
        assert_eq!(
            before_send(Registration::Unconfirmed(0), never_listed),
            BeforeSend::Send
        );
        assert_eq!(
            after_send(Registration::Unconfirmed(0), 0, || facts(
                true,
                true,
                Listed::Yes
            )),
            AfterSend::Shared(Registration::Confirmed)
        );
        // An unconfirmed sender keeps its count of unreadable checks.
        assert_eq!(
            after_send(Registration::Unconfirmed(7), code, registered_facts),
            AfterSend::Lost {
                code,
                next: Registration::Unconfirmed(7)
            }
        );
    }
}

/// Facts of a send that registered under its name; the list is not read for
/// a lost frame, so it says listed here.
fn registered_facts() -> FirstSendFacts {
    facts(true, true, Listed::Yes)
}

/// #243: a send whose texture lock was free starts the count again.
#[test]
fn a_free_texture_lock_resets_the_streak() {
    assert_eq!(access_held(0, false, 70_000), AccessHeld::Streak(0));
    assert_eq!(access_held(5, false, 70_000), AccessHeld::Streak(0));
    assert_eq!(access_held(29, false, 70_000), AccessHeld::Streak(0));
}

/// #243: each send another program held the lock after counts one more.
#[test]
fn a_texture_lock_held_elsewhere_counts_up() {
    assert_eq!(
        access_held(0, true, ACCESS_TIMEOUT_US),
        AccessHeld::Streak(1)
    );
    assert_eq!(
        access_held(1, true, ACCESS_TIMEOUT_US),
        AccessHeld::Streak(2)
    );
    assert_eq!(
        access_held(27, true, ACCESS_TIMEOUT_US),
        AccessHeld::Streak(28)
    );
}

/// #243: the 30th send in a row with the lock held elsewhere refuses the
/// sender; the 29th does not.
#[test]
fn a_texture_lock_held_elsewhere_for_thirty_sends_refuses_the_sender() {
    assert_eq!(MAX_ACCESS_HELD, 30);
    assert_eq!(
        access_held(28, true, ACCESS_TIMEOUT_US),
        AccessHeld::Streak(29)
    );
    assert_eq!(
        access_held(29, true, ACCESS_TIMEOUT_US),
        AccessHeld::Refuse(ACCESS_HELD)
    );
    // Walked from a free lock: refused exactly at the 30th held send.
    let mut streak = 0;
    for send in 1..=MAX_ACCESS_HELD {
        match access_held(streak, true, ACCESS_TIMEOUT_US) {
            AccessHeld::Streak(next) => {
                assert!(send < MAX_ACCESS_HELD, "send {send} must refuse");
                streak = next;
            }
            AccessHeld::Refuse(why) => {
                assert_eq!(send, MAX_ACCESS_HELD, "refused early at send {send}");
                assert_eq!(why, ACCESS_HELD);
            }
        }
    }
}

/// #243 review: a receiver that takes the texture lock right after a send
/// (Spout's `ReceiveImage` maps a staging copy under it) is seen holding it,
/// but the send never waited for it: such a send is not counted, and it
/// starts the count again.
#[test]
fn a_texture_lock_held_without_costing_the_send_its_wait_is_not_counted() {
    assert_eq!(ACCESS_TIMEOUT_US, 60_000);
    assert_eq!(
        access_held(0, true, ACCESS_TIMEOUT_US - 1),
        AccessHeld::Streak(0)
    );
    assert_eq!(access_held(29, true, 12_000), AccessHeld::Streak(0));
    assert_eq!(
        access_held(0, true, ACCESS_TIMEOUT_US),
        AccessHeld::Streak(1)
    );
    assert_eq!(
        access_held(29, true, 67_500),
        AccessHeld::Refuse(ACCESS_HELD)
    );
}

/// #243 (SNV 13.10.2026): another program's clean-up dropped the sender's
/// name from Spout's list; it kept sending, unseen, and Arena's layer went
/// black for 3 min. A confirmed sender looks at the list every 30th send
/// (1 s at 30 fps), and only then.
#[test]
fn a_confirmed_sender_checks_the_list_every_thirtieth_send() {
    assert_eq!(RELIST_EVERY, 30);
    for sends in [1, 29, 31, 59] {
        assert_eq!(
            list_check(sends, never_held, never_listed),
            ListCheck::Skip,
            "{sends}"
        );
    }
    for sends in [0, 30, 60, 300] {
        assert_eq!(
            list_check(sends, || false, || Listed::Yes),
            ListCheck::Fine,
            "{sends}"
        );
    }
}

/// The check that finds the name gone puts it back.
#[test]
fn a_name_dropped_from_the_list_is_listed_again() {
    assert_eq!(list_check(30, || false, || Listed::No), ListCheck::Relist);
    assert_eq!(list_check(60, || false, || Listed::No), ListCheck::Relist);
}

/// #279 (resolume-pp, 28.12.2026): while another program keeps the list its
/// read would wait 67 ms on the thread that composes the wall's picture.
#[test]
fn a_list_another_program_holds_is_not_waited_for() {
    assert_eq!(list_check(30, || true, never_listed), ListCheck::Fine);
}

/// A list that cannot be read now (its 67 ms lock) is read again at the
/// next check, never taken for a lost name.
#[test]
fn an_unreadable_list_is_left_until_the_next_check() {
    assert_eq!(
        list_check(30, || false, || Listed::Unknown),
        ListCheck::Fine
    );
}
