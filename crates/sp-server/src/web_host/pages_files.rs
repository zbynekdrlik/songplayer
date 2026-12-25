//! A page's question for files (#415): each file has a number in its
//! question, and the answer names numbers. Only paths SongPlayer made go to
//! the host.

use std::path::Path;
use std::sync::Arc;

use sp_web::ask::{Answer, MAX_FILES, Question};

use super::Pages;
use super::asks::Ask;
use crate::web_host::files::{Folder, Slot};

/// The files that came for one question.
#[derive(Default)]
pub(super) struct Given {
    folder: Option<Arc<Folder>>,
    /// By number, from 1; `None`: it did not come whole.
    files: Vec<Option<String>>,
}

/// Why there is no place for a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoSlot {
    /// The question is over, or is none for a file.
    NotAsked,
    TooMany,
}

impl Pages {
    fn for_files(&mut self, id: i64, number: u64) -> Option<&mut Ask> {
        let asks = &mut self.entries.get_mut(&id)?.asks;
        asks.iter_mut()
            .find(|a| a.asked.number == number && matches!(a.asked.question, Question::File { .. }))
    }

    /// A place in `dir` for a file named `name` that answers question
    /// `number` of page `id`.
    pub fn file_slot(
        &mut self,
        id: i64,
        number: u64,
        dir: &Path,
        name: &str,
    ) -> Result<Slot, NoSlot> {
        let ask = self.for_files(id, number).ok_or(NoSlot::NotAsked)?;
        if ask.given.files.len() >= MAX_FILES {
            return Err(NoSlot::TooMany);
        }
        let make = || Folder::new(dir.join(number.to_string()));
        let folder = ask.given.folder.get_or_insert_with(make).clone();
        ask.given.files.push(None);
        Ok(Slot::new(folder, ask.given.files.len() as u32, name))
    }

    /// The file is there. `false`: its question is over.
    pub fn file_came(&mut self, id: i64, number: u64, slot: &Slot) -> bool {
        let Some(ask) = self.for_files(id, number) else {
            return false;
        };
        let file = ask.given.files.get_mut(slot.number as usize - 1);
        let Some(file) = file else { return false };
        *file = Some(slot.path.to_string_lossy().into_owned());
        true
    }

    /// Give the page the files `numbers` that came for its question.
    pub fn answer_files(&mut self, id: i64, number: u64, numbers: &[u32]) -> bool {
        let Some(ask) = self.for_files(id, number) else {
            return false;
        };
        let file = |n: &u32| ask.given.files.get((*n as usize).checked_sub(1)?)?.clone();
        let Some(paths) = numbers.iter().map(file).collect::<Option<Vec<_>>>() else {
            return false;
        };
        let folder = ask.given.folder.clone();
        let given = self.answer(id, number, Answer::Files { paths });
        if given && let Some(e) = self.entries.get_mut(&id) {
            // The page reads them when it likes.
            e.files.extend(folder);
        }
        given
    }
}

#[cfg(test)]
#[path = "pages_files_tests.rs"]
mod tests;
