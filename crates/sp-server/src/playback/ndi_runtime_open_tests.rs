//! #423: the library the setting names, and the closed one when nstack fails.

use super::*;

fn missing(what: &'static str) -> Result<&'static str, NdiError> {
    Err(NdiError::LibraryNotFound(what.into()))
}

fn version(lib: &&'static str) -> Option<String> {
    Some(format!("{lib} 1"))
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
        version: Some("closed 1".into()),
        nstack_error: None,
    };
    assert_eq!(status, expected);
}

#[test]
fn nstack_is_opened_alone_when_named() {
    let (lib, status) = choose(
        NdiLibrary::Nstack,
        || Ok("ours"),
        || panic!("the closed one is not touched"),
        version,
    )
    .unwrap();
    assert_eq!(lib, "ours");
    let expected = LibraryStatus {
        name: "nstack",
        version: Some("ours 1".into()),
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
