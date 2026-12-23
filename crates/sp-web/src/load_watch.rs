//! When a page is there, from what CEF tells about its main frame.
//!
//! CEF ends the load of Chromium's own error page like any other load, so a
//! failure counts until the next navigation begins. A navigation that is
//! given up (a link that is a download, one that another one replaced, one
//! that is no web address) leaves the page that was there.

/// Chromium's "aborted": a navigation that was given up.
const ABORTED: i32 = -3;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Load {
    Loading,
    /// The new document stands in the page's place; it goes on loading.
    Committed,
    Loaded {
        status: i32,
    },
    Failed {
        code: i32,
    },
    /// It was given up, and no page was there before it.
    GivenUp,
}

#[derive(Debug, Default)]
pub struct LoadWatch {
    failed: bool,
    /// The server's answer for the page that is there.
    there: Option<i32>,
}

impl LoadWatch {
    /// A navigation of the main frame begins.
    pub fn begin(&mut self) -> Load {
        self.failed = false;
        Load::Loading
    }

    /// A document took its place in the main frame. Chromium's own error page
    /// is none.
    pub fn committed(&mut self) -> Option<Load> {
        if self.failed {
            return None;
        }
        self.there = None;
        Some(Load::Committed)
    }

    /// The load of the main frame ended.
    pub fn end(&mut self, status: i32) -> Option<Load> {
        if self.failed {
            return None;
        }
        self.there = Some(status);
        Some(Load::Loaded { status })
    }

    /// The load of the main frame failed.
    pub fn error(&mut self, code: i32) -> Option<Load> {
        if code == ABORTED {
            let before = self.there.map(|status| Load::Loaded { status });
            return before.or((!self.failed).then_some(Load::GivenUp));
        }
        self.failed = true;
        self.there = None;
        Some(Load::Failed { code })
    }

    /// The page's process ended.
    pub fn crashed(&mut self) {
        self.there = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_error_page_is_no_loaded_page() {
        let mut w = LoadWatch::default();
        assert_eq!(w.begin(), Load::Loading);
        assert_eq!(w.error(-105), Some(Load::Failed { code: -105 }));
        assert_eq!(w.end(0), None);
        assert_eq!(w.begin(), Load::Loading);
        assert_eq!(w.end(200), Some(Load::Loaded { status: 200 }));
    }

    #[test]
    fn a_document_is_told_when_it_takes_its_place() {
        let mut w = LoadWatch::default();
        w.begin();
        assert_eq!(w.committed(), Some(Load::Committed));
        w.end(200);
        w.begin();
        w.committed();
        let gone = Some(Load::GivenUp);
        assert_eq!(w.error(ABORTED), gone, "the page before it is gone");
        w.begin();
        w.error(-102);
        assert_eq!(w.committed(), None, "the error page");
    }

    #[test]
    fn a_given_up_navigation_leaves_the_page_that_was_there() {
        let mut w = LoadWatch::default();
        w.begin();
        assert_eq!(w.error(ABORTED), Some(Load::GivenUp), "nothing was there");
        w.begin();
        w.end(404);
        w.begin();
        assert_eq!(w.error(ABORTED), Some(Load::Loaded { status: 404 }));
    }

    #[test]
    fn after_a_failure_or_a_crash_nothing_is_there() {
        let mut w = LoadWatch::default();
        w.end(200);
        w.error(-7);
        assert_eq!(w.error(ABORTED), None, "the reason was told");
        w.begin();
        assert_eq!(w.error(ABORTED), Some(Load::GivenUp));
        w.end(200);
        w.crashed();
        assert_eq!(w.error(ABORTED), Some(Load::GivenUp));
    }
}
