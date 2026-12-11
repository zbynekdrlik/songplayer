//! #377: the files sent to presentations, for the whole app.
//!
//! The dashboard keeps ONE queue (`sp-ui` `components/uploads.rs`), so an
//! upload and every file still waiting go on when another page is opened.
//! Files go one after another in the order they were added (#372: the items
//! land in that order). This is the queue's state and its texts; the files
//! themselves stay in the browser.

/// One file sent (or to be sent) to a presentation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UploadEntry {
    pub key: u64,
    /// The presentation (playlist id) it goes to.
    pub presentation: i64,
    pub name: String,
    /// 0..=100 of its parts sent.
    pub percent: u32,
    /// Its parts are being sent now.
    pub sending: bool,
    /// Why it failed; a failed file stays listed until dismissed.
    pub error: Option<String>,
}

impl UploadEntry {
    /// Neither sending nor failed: still to be sent.
    pub fn waiting(&self) -> bool {
        !self.sending && self.error.is_none()
    }

    /// The text of its tile on the presentations page.
    pub fn tile_text(&self) -> String {
        match &self.error {
            Some(e) => format!("nahrávanie zlyhalo: {e}"),
            None if self.sending => format!("nahrávam {} %", self.percent),
            None => "čaká na odoslanie".to_string(),
        }
    }
}

/// The app's upload queue, in the order the files were added.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UploadQueue {
    next_key: u64,
    entries: Vec<UploadEntry>,
}

impl UploadQueue {
    /// Put a file at the back of the queue; its key.
    pub fn add(&mut self, presentation: i64, name: impl Into<String>) -> u64 {
        let key = self.next_key;
        self.next_key += 1;
        self.entries.push(UploadEntry {
            key,
            presentation,
            name: name.into(),
            percent: 0,
            sending: false,
            error: None,
        });
        key
    }

    /// The oldest waiting file, now marked as sending: `(key, presentation)`.
    /// `None` while another one sends (one at a time) or nothing waits.
    pub fn take_next(&mut self) -> Option<(u64, i64)> {
        if self.entries.iter().any(|e| e.sending) {
            return None;
        }
        let e = self.entries.iter_mut().find(|e| e.waiting())?;
        e.sending = true;
        Some((e.key, e.presentation))
    }

    pub fn progress(&mut self, key: u64, percent: u32) {
        if let Some(e) = self.entry_mut(key) {
            e.percent = percent.min(100);
        }
    }

    /// Sent whole: it leaves the queue (the page lists it as an item).
    pub fn done(&mut self, key: u64) {
        self.entries.retain(|e| e.key != key);
    }

    /// It failed: it stays, with why, until dismissed; the next one goes on.
    pub fn failed(&mut self, key: u64, error: impl Into<String>) {
        if let Some(e) = self.entry_mut(key) {
            e.sending = false;
            e.error = Some(error.into());
        }
    }

    /// The operator closed a failed file's tile. A file still to be sent or
    /// being sent is never dismissed.
    pub fn dismiss(&mut self, key: u64) {
        self.entries.retain(|e| e.key != key || e.error.is_none());
    }

    /// The presentation was deleted: every file of it leaves the queue (one
    /// being sent ends unseen: its end finds no entry). The keys removed, so
    /// their files are let go too.
    pub fn forget_presentation(&mut self, presentation: i64) -> Vec<u64> {
        let gone = self
            .entries
            .iter()
            .filter(|e| e.presentation == presentation)
            .map(|e| e.key)
            .collect();
        self.entries.retain(|e| e.presentation != presentation);
        gone
    }

    /// The presentation the app-wide line leads to: the first failed file's
    /// (it waits for the operator), else the one being sent, else the first
    /// waiting one.
    pub fn focus(&self) -> Option<i64> {
        let first = |f: fn(&UploadEntry) -> bool| self.entries.iter().find(|e| f(e));
        first(|e| e.error.is_some())
            .or_else(|| first(|e| e.sending))
            .or_else(|| first(UploadEntry::waiting))
            .map(|e| e.presentation)
    }

    /// One file by its key.
    pub fn entry(&self, key: u64) -> Option<&UploadEntry> {
        self.entries.iter().find(|e| e.key == key)
    }

    /// Something is still to be sent or being sent: leaving the browser tab
    /// now would lose it.
    pub fn busy(&self) -> bool {
        self.entries.iter().any(|e| e.error.is_none())
    }

    /// Every file, in order.
    pub fn entries(&self) -> &[UploadEntry] {
        &self.entries
    }

    /// The files of one presentation, in order (its page's tiles).
    pub fn of(&self, presentation: i64) -> Vec<UploadEntry> {
        self.entries
            .iter()
            .filter(|e| e.presentation == presentation)
            .cloned()
            .collect()
    }

    /// The app-wide line (every page), `None` when there is nothing to say.
    pub fn summary(&self) -> Option<String> {
        let waiting = self.entries.iter().filter(|e| e.waiting()).count();
        let failed = self.entries.iter().filter(|e| e.error.is_some()).count();
        let mut text = match self.entries.iter().find(|e| e.sending) {
            Some(s) => format!("Nahrávam „{}“ {} %", s.name, s.percent),
            None if waiting > 0 => "Nahrávam".to_string(),
            None if failed > 0 => return Some(format!("Nahrávanie zlyhalo: {failed}")),
            None => return None,
        };
        if waiting > 0 {
            text.push_str(&format!(" · čaká {waiting}"));
        }
        if failed > 0 {
            text.push_str(&format!(" · zlyhalo {failed}"));
        }
        Some(text)
    }

    fn entry_mut(&mut self, key: u64) -> Option<&mut UploadEntry> {
        self.entries.iter_mut().find(|e| e.key == key)
    }
}

#[cfg(test)]
#[path = "upload_queue_tests.rs"]
mod tests;
