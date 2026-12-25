//! What the operator's hand does with a page beyond one input (#415): the
//! mouse button it holds, and the text it marked.

use std::sync::Arc;

use sp_web::protocol::{Command, Input, Page};

use super::{Do, Entry, Pages};

/// The text marked in a page, for its open view only. Never logged.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Marked {
    /// Counts the changes; 0: nothing was marked yet.
    pub number: u64,
    pub text: Arc<str>,
    /// It is only the start of what is marked.
    pub cut: bool,
}

impl Entry {
    pub(super) fn mark(&mut self, text: &str, cut: bool) {
        if *self.marked.text != *text || self.marked.cut != cut {
            self.marked = Marked {
                number: self.marked.number + 1,
                text: text.into(),
                cut,
            };
        }
    }

    /// Keep where the held button is; `false`: `input` lets go of a button
    /// that is not held, so there is nothing to do.
    pub(super) fn holds(&mut self, input: &Input) -> bool {
        match *input {
            Input::Press { x, y, .. } => self.held = Some((x, y)),
            Input::Move { x, y } if self.held.is_some() => self.held = Some((x, y)),
            Input::Release { .. } => return self.held.take().is_some(),
            _ => {}
        }
        true
    }
}

impl Pages {
    pub fn marked(&mut self, page: Page, text: &str, cut: bool) {
        if let Some(e) = self.current(page) {
            e.mark(text, cut);
        }
    }

    /// The marked text of page `id`, when it changed since `number`.
    pub fn mark_since(&self, id: i64, number: u64) -> Option<Marked> {
        let e = self.entries.get(&id)?;
        (e.marked.number != number).then(|| e.marked.clone())
    }

    /// The view that held the button on page `id` is gone: it goes up where
    /// the mouse was.
    pub fn let_go(&mut self, id: i64) {
        if let Some(e) = self.entries.get_mut(&id)
            && let Some((x, y)) = e.held.take()
            && e.opened
        {
            let page = Page { id, run: e.run };
            let input = Input::Release { x, y };
            self.todo
                .push_back(Do::Send(Command::Input { page, input }));
        }
    }

    /// The same for every page that is in nobody's hand any more.
    pub(super) fn let_go_left(&mut self, now_ms: i64) {
        let hand = self.in_hand(now_ms);
        let held = self.entries.iter().filter(|(_, e)| e.held.is_some());
        let left: Vec<i64> = held.map(|(id, _)| *id).collect();
        for id in left {
            if hand != Some(id) {
                self.let_go(id);
            }
        }
    }
}

#[cfg(test)]
#[path = "pages_hand_tests.rs"]
mod tests;
