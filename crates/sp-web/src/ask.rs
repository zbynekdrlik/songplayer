//! What a page asks the person who looks at it, and the answer (#415).
//!
//! The host asks only while SongPlayer says that somebody looks
//! (`Command::Watch`), and answers by itself else: a page on the program never
//! stands still for a question nobody sees. A question's text is the page's
//! own and is never logged.

use serde::{Deserialize, Serialize};

use crate::protocol::MAX_TEXT;
use crate::short::shorten;

/// What the parts of a question may take of one message, in JSON.
const MOST_TEXT: usize = 32_768;
const MOST_NAME: usize = 1_024;
const MOST_ACCEPT: usize = 1_024;
/// The most files for one question, and the longest path of one: together
/// they fit one message.
pub const MAX_FILES: usize = 100;
const MAX_PATH: usize = 260;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Question {
    /// Something to read.
    Alert { text: String },
    /// Yes or no.
    Confirm { text: String },
    /// A text to write.
    Prompt { text: String, default: String },
    /// A file, or with `many` one or more. `accept`: the kinds the page
    /// wants, as in an `<input type="file" accept>`, empty = any.
    File { many: bool, accept: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "say", rename_all = "snake_case")]
pub enum Answer {
    /// Closed, or no.
    Cancel,
    /// Read, or yes; `text` is what was written for a prompt.
    Ok { text: Option<String> },
    /// Files on this PC, by paths SongPlayer made.
    Files { paths: Vec<String> },
}

fn part(text: &str, room: usize) -> String {
    match shorten(text, room) {
        (all, false) => all.to_string(),
        (start, true) => format!("{start}…"),
    }
}

/// The name of who asks, short enough for a message.
pub fn name(server: &str) -> String {
    part(server, MOST_NAME)
}

impl Question {
    pub fn alert(text: &str) -> Self {
        let text = part(text, MOST_TEXT);
        Self::Alert { text }
    }

    pub fn confirm(text: &str) -> Self {
        let text = part(text, MOST_TEXT);
        Self::Confirm { text }
    }

    pub fn prompt(text: &str, default: &str) -> Self {
        Self::Prompt {
            text: part(text, MOST_TEXT),
            // It can be sent back as it is, so it is an answer.
            default: default.chars().take(MAX_TEXT).collect(),
        }
    }

    /// `kinds`: extensions and media types.
    pub fn file<S: AsRef<str>>(many: bool, kinds: impl IntoIterator<Item = S>) -> Self {
        let mut accept = String::new();
        for kind in kinds {
            let comma = if accept.is_empty() { "" } else { "," };
            let more = format!("{accept}{comma}{}", kind.as_ref());
            // With a kind left out a wanted file could not be chosen.
            if shorten(&more, MOST_ACCEPT).1 {
                accept.clear();
                break;
            }
            accept = more;
        }
        Self::File { many, accept }
    }

    /// Its kind, for the log.
    pub fn kind(&self) -> &'static str {
        match self {
            Self::Alert { .. } => "alert",
            Self::Confirm { .. } => "confirm",
            Self::Prompt { .. } => "prompt",
            Self::File { .. } => "file",
        }
    }

    /// Whether `answer` is one to this question.
    pub fn takes(&self, answer: &Answer) -> bool {
        match (self, answer) {
            (_, Answer::Cancel) => true,
            (Self::Alert { .. } | Self::Confirm { .. }, Answer::Ok { text }) => text.is_none(),
            (Self::Prompt { .. }, Answer::Ok { text }) => {
                text.as_ref().is_some_and(|t| t.chars().count() <= MAX_TEXT)
            }
            (Self::File { many, .. }, Answer::Files { paths }) => {
                let most = if *many { MAX_FILES } else { 1 };
                let short = |p: &String| p.chars().count() <= MAX_PATH;
                (1..=most).contains(&paths.len()) && paths.iter().all(short)
            }
            _ => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::{Command, Event, MAX_JSON, Page};

    const LONG_PAGE: Page = Page {
        id: i64::MIN,
        run: u64::MAX,
    };

    fn ok(text: Option<&str>) -> Answer {
        let text = text.map(str::to_string);
        Answer::Ok { text }
    }

    fn event_takes(event: &Event, answer: Answer) -> bool {
        matches!(event, Event::Asked { question, .. } if question.takes(&answer))
    }

    #[test]
    fn a_question_takes_only_an_answer_of_its_kind() {
        let long = "ľ".repeat(MAX_TEXT + 1);
        let most = &long[..long.len() - 'ľ'.len_utf8()];
        for (question, kind, takes) in [
            (Question::alert("a"), "alert", [true, true, false, false]),
            (
                Question::confirm("a"),
                "confirm",
                [true, true, false, false],
            ),
            (
                Question::prompt("a", "b"),
                "prompt",
                [true, false, true, false],
            ),
        ] {
            assert_eq!(question.kind(), kind);
            let answers = [Answer::Cancel, ok(None), ok(Some(most)), ok(Some(&long))];
            assert_eq!(answers.map(|a| question.takes(&a)), takes, "{kind}");
        }
    }

    #[test]
    fn a_question_for_files_takes_as_many_as_it_wants() {
        let one = Question::file(false, [".jpg", "image/png"]);
        let accept = ".jpg,image/png".to_string();
        assert_eq!(
            one,
            Question::File {
                many: false,
                accept
            }
        );
        assert_eq!(one.kind(), "file");
        let many = Question::file(true, Vec::<String>::new());
        let accept = String::new();
        assert_eq!(many, Question::File { many: true, accept });
        let files = |count, path: &str| Answer::Files {
            paths: vec![path.to_string(); count],
        };
        for (count, takes) in [
            (0, [false, false]),
            (1, [true, true]),
            (2, [false, true]),
            (MAX_FILES, [false, true]),
            (MAX_FILES + 1, [false, false]),
        ] {
            let answer = files(count, "a");
            assert_eq!([one.takes(&answer), many.takes(&answer)], takes, "{count}");
        }
        let longest = "\\".repeat(MAX_PATH);
        assert!(many.takes(&files(MAX_FILES, &longest)));
        assert!(!one.takes(&files(1, &format!("{longest}a"))));
        assert!(!one.takes(&ok(None)) && one.takes(&Answer::Cancel));
        assert!(!Question::alert("a").takes(&files(1, "a")));
        assert!(!Question::prompt("a", "").takes(&files(1, "a")));
        let command = Command::Answer {
            page: LONG_PAGE,
            ask: u64::MAX,
            answer: files(MAX_FILES, &longest),
        };
        assert!(command.frame().is_ok());
        // All kinds or none: with one left out its files could not be chosen.
        let kind = "a".repeat(MOST_ACCEPT);
        let accept = kind.clone();
        assert_eq!(
            Question::file(false, [&kind]),
            Question::File {
                many: false,
                accept
            }
        );
        let accept = String::new();
        assert_eq!(
            Question::file(false, [&kind, "b"]),
            Question::File {
                many: false,
                accept
            }
        );
    }

    #[test]
    fn the_longest_question_fits_one_message() {
        for letter in ["\u{1}", "a", "😀"] {
            let long = letter.repeat(MAX_JSON);
            let event = Event::Asked {
                page: LONG_PAGE,
                ask: u64::MAX,
                server: name(&long),
                question: Question::prompt(&long, &long),
            };
            assert!(event.frame().is_ok(), "{letter:?}");
            let Question::Prompt { text, default } = Question::prompt(&long, &long) else {
                panic!("no prompt");
            };
            assert!(text.ends_with('…'));
            let text = Some(default);
            assert!(event_takes(&event, Answer::Ok { text }), "{letter:?}");
        }
        let short = Question::confirm("Naozaj?");
        let text = "Naozaj?".to_string();
        assert_eq!(short, Question::Confirm { text });
        assert_eq!(name("a.sk"), "a.sk");
    }
}
