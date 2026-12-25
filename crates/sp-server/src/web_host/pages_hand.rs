//! What the operator's hand does with a page beyond one input (#415): the
//! mouse button it holds.

use sp_web::protocol::{Command, Input, Page};

use super::{Do, Entry, Pages};

impl Entry {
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
