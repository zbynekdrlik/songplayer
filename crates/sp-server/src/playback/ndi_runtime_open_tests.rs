//! #423: the library the setting names, and the closed one when nstack fails.

use super::*;

fn missing(what: &'static str) -> Result<&'static str, NdiError> {
    Err(NdiError::LibraryNotFound(what.into()))
}

fn version(lib: &&'static str) -> Option<String> {
    Some(format!("{lib} 0.4.0"))
}

#[test]
fn the_closed_library_is_opened_alone_unless_nstack_is_named() {
    let (lib, status) = choose(
        NdiLibrary::Ndi,
        || panic!("nstack is not touched"),
        || Ok("closed"),
        version,
    )
    .unwrap();
    assert_eq!(lib, "closed");
    let expected = LibraryStatus {
        name: "ndi",
        version: Some("closed 0.4.0".into()),
        nstack_error: None,
    };
    assert_eq!(status, expected);
}

#[test]
fn nstack_is_opened_alone_when_named() {
    let (lib, status) = choose(
        NdiLibrary::Nstack,
        || Ok("nstack"),
        || panic!("the closed one is not touched"),
        version,
    )
    .unwrap();
    assert_eq!(lib, "nstack");
    let expected = LibraryStatus {
        name: "nstack",
        version: Some("nstack 0.4.0".into()),
        nstack_error: None,
    };
    assert_eq!(status, expected);
}

#[test]
fn a_missing_nstack_leaves_the_program_on_the_closed_library_and_says_so() {
    let (lib, status) = choose(
        NdiLibrary::Nstack,
        || missing("no file"),
        || Ok("closed"),
        version,
    )
    .unwrap();
    assert_eq!(lib, "closed");
    assert_eq!(status.name, "ndi");
    assert_eq!(
        status.nstack_error.as_deref(),
        Some("NDI library not found: no file")
    );
}

/// NDI must never appear on the Dante network: an nstack that does not keep
/// the allowed networks, or does not say what it is, is not used.
#[test]
fn an_nstack_that_may_announce_on_dante_is_not_used() {
    for said in [Some("nstack 0.3.0".to_string()), None] {
        let (lib, status) = choose(
            NdiLibrary::Nstack,
            || Ok("nstack"),
            || Ok("closed"),
            |_| said.clone(),
        )
        .unwrap();
        assert_eq!((lib, status.name), ("closed", "ndi"), "{said:?}");
        let e = status.nstack_error.unwrap();
        assert!(e.contains(&format!("{said:?}")), "{e}");
    }
}

#[test]
fn without_any_library_the_closed_ones_error_is_the_answer() {
    let e = choose(
        NdiLibrary::Nstack,
        || missing("nstack"),
        || missing("closed"),
        version,
    )
    .unwrap_err();
    assert_eq!(e.to_string(), "NDI library not found: closed");
}

#[test]
fn the_librarys_notes_are_logged_by_their_weight() {
    let cap = crate::test_log::Captured::default();
    tracing::subscriber::with_default(crate::test_log::capturing(&cap), || {
        note(false, "SP-program: a receiver came");
        note(true, "SP-program: a receiver is slow");
    });
    let log = cap.text();
    let line = |text: &str| log.lines().find(|l| l.contains(text)).unwrap().to_string();
    assert!(line("a receiver came").contains("INFO"));
    assert!(line("a receiver is slow").contains("WARN"));
}
