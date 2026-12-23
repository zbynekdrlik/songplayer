//! #415: the page host, the browser that shows a presentation's web pages.
//! It does not exist yet: pages can be prepared through the API, the
//! dashboard offers none, and playing one is refused.

/// Whether this server can show a web page. The dashboard offers "Webová
/// stránka" only when it can, and a page's item is `ready` then.
pub fn available() -> bool {
    false
}
