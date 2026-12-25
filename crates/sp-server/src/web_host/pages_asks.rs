//! What a page asks the person who looks at it (#415): a message box is a
//! question to the open view, and the page waits.
//!
//! - A page asks only while a view of it is open ([`Command::Watch`]). The end
//!   of the last one cancels what is open, and so does whatever takes the page
//!   away from its question: another document, a reload, a crash.
//! - The numbers a view sees are SongPlayer's own, counted over all pages and
//!   hosts: the answer to an older question does nothing.
//! - A file comes over HTTP before its answer: `pages_files.rs`.
//! - Views see the oldest question; the first answer counts.

use std::sync::Arc;

use sp_web::ask::{Answer, Question};
use sp_web::protocol::{Command, Page};

use super::{Do, Entry, Pages};

/// A question as a view sees it. Its text is never logged.
#[derive(PartialEq, Eq)]
pub struct Asked {
    pub number: u64,
    /// Whose it is.
    pub server: String,
    pub question: Question,
}

pub(super) struct Ask {
    /// The host's number of it.
    theirs: u64,
    pub(super) asked: Arc<Asked>,
    pub(super) given: super::files::Given,
}

impl Entry {
    fn page(&self, id: i64) -> Page {
        Page { id, run: self.run }
    }
}

impl Pages {
    /// The page asks. `false`: nobody looks, so it is cancelled.
    pub fn asked(&mut self, page: Page, theirs: u64, server: String, question: Question) -> bool {
        let number = self.questions + 1;
        let watched = self.views.contains_key(&page.id);
        let Some(e) = self.current(page) else {
            return false; // closed meanwhile, its questions with it
        };
        if !watched {
            let answer = Answer::Cancel;
            let ask = theirs;
            self.todo
                .push_back(Do::Send(Command::Answer { page, ask, answer }));
            return false;
        }
        e.asks.push_back(Ask {
            theirs,
            asked: Arc::new(Asked {
                number,
                server,
                question,
            }),
            given: Default::default(),
        });
        self.questions = number;
        true
    }

    /// The page took its question back.
    pub fn ask_over(&mut self, page: Page, theirs: u64) {
        if let Some(e) = self.current(page) {
            e.asks.retain(|a| a.theirs != theirs);
        }
    }

    /// What page `id` asks now.
    pub fn question(&self, id: i64) -> Option<Arc<Asked>> {
        let first = self.entries.get(&id)?.asks.front()?;
        Some(first.asked.clone())
    }

    /// Answer question `number` of page `id`. `false`: it is over, or this is
    /// no answer to it.
    pub fn answer(&mut self, id: i64, number: u64, answer: Answer) -> bool {
        let Some(e) = self.entries.get_mut(&id) else {
            return false;
        };
        let fits = |a: &Ask| a.asked.number == number && a.asked.question.takes(&answer);
        let Some(at) = e.asks.iter().position(fits) else {
            return false;
        };
        let page = e.page(id);
        if let Some(Ask { theirs: ask, .. }) = e.asks.remove(at) {
            self.todo
                .push_back(Do::Send(Command::Answer { page, ask, answer }));
        }
        true
    }

    /// Cancel what page `id` asks.
    pub(super) fn cancel_asks(&mut self, id: i64) {
        while let Some(asked) = self.question(id) {
            self.answer(id, asked.number, Answer::Cancel);
        }
    }

    /// Whether page `id` may ask; when not, the host cancels what it asked.
    pub(super) fn watch(&mut self, id: i64, on: bool) {
        if let Some(e) = self.entries.get_mut(&id) {
            if !on {
                e.asks.clear();
            }
            if e.opened {
                let page = e.page(id);
                self.todo.push_back(Do::Send(Command::Watch { page, on }));
            }
        }
    }
}

#[cfg(test)]
#[path = "pages_asks_tests.rs"]
mod tests;
