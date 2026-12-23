//! What a page asks the network for, held until SongPlayer has said that the
//! name does not lead to this PC.
//!
//! The browser's resolver rules know this PC's addresses and `localhost`, but
//! a foreign name that resolves to this PC passes them. So every request of
//! every page (the page itself, its parts, each redirect) goes through here:
//! an answer is kept for [`KEPT`] per origin, requests to an origin that is
//! being asked about wait for the one answer.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use url::Url;

/// How long an answer counts: a name can lead elsewhere later.
const KEPT: Duration = Duration::from_secs(10);
/// Answers kept and requests waiting. Beyond it a request is refused.
const MOST: usize = 2_000;

/// What happens with a request now.
#[derive(Debug, PartialEq, Eq)]
pub enum Step {
    Go,
    /// `origin` is empty when it is no web address.
    Refuse {
        origin: String,
    },
    /// The request waits; `ask` is there when SongPlayer has to be asked.
    Wait {
        ask: Option<(u64, String)>,
    },
}

/// Requests that waited for one answer.
pub struct Answered<T> {
    pub origin: String,
    pub waiting: Vec<T>,
}

struct Asked<T> {
    ask: u64,
    waiting: Vec<T>,
}

/// `T` is what lets one request go on.
pub struct Gate<T> {
    next: u64,
    known: HashMap<String, (bool, Instant)>,
    asked: HashMap<String, Asked<T>>,
}

impl<T> Default for Gate<T> {
    fn default() -> Self {
        Self {
            next: 0,
            known: HashMap::new(),
            asked: HashMap::new(),
        }
    }
}

/// What an address says about itself.
enum Kind {
    /// Made by the page or the browser, from no network.
    Inside,
    Web(String),
    Other,
}

fn kind(address: &str) -> Kind {
    let Ok(url) = Url::parse(address) else {
        return Kind::Other;
    };
    match url.scheme() {
        "about" | "blob" | "data" => Kind::Inside,
        "http" | "https" => Kind::Web(url.origin().ascii_serialization()),
        // A WebSocket is judged like the page's own requests to that server.
        "ws" | "wss" => {
            let origin = url.origin().ascii_serialization();
            Kind::Web(origin.replacen("ws", "http", 1))
        }
        _ => Kind::Other,
    }
}

impl<T> Gate<T> {
    /// A request for `address`. `hold` is called only when it has to wait.
    pub fn request(&mut self, address: &str, now: Instant, hold: impl FnOnce() -> T) -> Step {
        let origin = match kind(address) {
            Kind::Inside => return Step::Go,
            Kind::Web(origin) => origin,
            Kind::Other => {
                return Step::Refuse {
                    origin: String::new(),
                };
            }
        };
        match self.known.get(&origin) {
            Some((allowed, at)) if now.saturating_duration_since(*at) < KEPT => {
                return if *allowed {
                    Step::Go
                } else {
                    Step::Refuse { origin }
                };
            }
            _ => {}
        }
        if self.asked.values().map(|a| a.waiting.len()).sum::<usize>() >= MOST {
            return Step::Refuse { origin };
        }
        if let Some(asked) = self.asked.get_mut(&origin) {
            asked.waiting.push(hold());
            return Step::Wait { ask: None };
        }
        self.next += 1;
        let ask = self.next;
        let waiting = vec![hold()];
        self.asked.insert(origin.clone(), Asked { ask, waiting });
        Step::Wait {
            ask: Some((ask, origin)),
        }
    }

    /// SongPlayer's answer: who waited for it.
    pub fn answer(&mut self, ask: u64, allowed: bool, now: Instant) -> Option<Answered<T>> {
        let origin = self
            .asked
            .iter()
            .find_map(|(origin, a)| (a.ask == ask).then(|| origin.clone()))?;
        let asked = self.asked.remove(&origin)?;
        if self.known.len() >= MOST {
            self.known.clear();
        }
        self.known.insert(origin.clone(), (allowed, now));
        Some(Answered {
            origin,
            waiting: asked.waiting,
        })
    }

    /// Everything that still waits: the host ends.
    pub fn end(&mut self) -> Vec<T> {
        self.asked.drain().flat_map(|(_, a)| a.waiting).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: &str = "https://a.sk";

    fn ask(step: Step) -> u64 {
        match step {
            Step::Wait {
                ask: Some((ask, _)),
            } => ask,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_new_origin_is_asked_about_once_and_everybody_waits() {
        let now = Instant::now();
        let mut g = Gate::default();
        assert_eq!(
            g.request("https://a.sk/x?pw=1", now, || "x"),
            Step::Wait {
                ask: Some((1, A.to_string()))
            }
        );
        assert_eq!(
            g.request("https://A.sk:443/y", now, || "y"),
            Step::Wait { ask: None }
        );
        assert_eq!(
            g.request("wss://a.sk/socket", now, || "s"),
            Step::Wait { ask: None }
        );
        // Another port and another scheme are other origins.
        assert_eq!(ask(g.request("https://a.sk:8920/", now, || "p")), 2);
        assert_eq!(ask(g.request("ws://a.sk/", now, || "h")), 3);
        let answered = g.answer(1, true, now).unwrap();
        assert_eq!(
            (answered.origin.as_str(), answered.waiting),
            (A, vec!["x", "y", "s"])
        );
        assert_eq!(g.request("https://a.sk/z", now, || "z"), Step::Go);
        assert!(g.answer(1, true, now).is_none(), "answered already");
        let mut left = g.end();
        left.sort_unstable();
        assert_eq!(left, ["h", "p"]);
        assert!(g.end().is_empty());
    }

    #[test]
    fn an_answer_counts_only_for_a_while() {
        let start = Instant::now();
        let mut g = Gate::default();
        let first = ask(g.request(A, start, || ()));
        g.answer(first, false, start);
        let refused = Step::Refuse {
            origin: A.to_string(),
        };
        let last = start + KEPT - Duration::from_millis(1);
        assert_eq!(g.request(A, last, || ()), refused);
        assert_eq!(ask(g.request(A, start + KEPT, || ())), 2);
    }

    #[test]
    fn only_web_addresses_are_asked_about() {
        let now = Instant::now();
        let mut g = Gate::default();
        for inside in ["about:blank", "data:text/html,a", "blob:https://a.sk/1"] {
            assert_eq!(g.request(inside, now, || ()), Step::Go, "{inside}");
        }
        for other in ["file:///c:/x", "chrome://gpu", "ftp://a.sk/", "nonsense"] {
            let origin = String::new();
            assert_eq!(
                g.request(other, now, || ()),
                Step::Refuse { origin },
                "{other}"
            );
        }
    }

    #[test]
    fn a_page_cannot_pile_up_requests() {
        let now = Instant::now();
        let mut g = Gate::default();
        for _ in 0..MOST {
            assert!(matches!(g.request(A, now, || ()), Step::Wait { .. }));
        }
        assert!(matches!(g.request(A, now, || ()), Step::Refuse { .. }));
        g.answer(1, true, now);
        assert_eq!(g.request(A, now, || ()), Step::Go);
        for i in 0..MOST {
            let ask = ask(g.request(&format!("http://n{i}/"), now, || ()));
            g.answer(ask, true, now);
        }
        assert!(g.known.len() <= MOST);
    }
}
