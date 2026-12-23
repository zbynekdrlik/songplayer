//! The local test pages and the small server that shows them on 127.0.0.1.

use std::sync::Arc;
use std::thread::JoinHandle;

/// Put into every page: reports the media it plays.
pub const PROBE_JS: &str = include_str!("../pages/probe.js");

/// The colours of `colour.html`, before and after a click.
pub const COLOUR: crate::report::Rgb = [0x20, 0x60, 0xc0];
pub const COLOUR_CLICKED: crate::report::Rgb = [0xc0, 0x60, 0x20];
/// The colour of `clip.mp4` outside its moving square.
pub const CLIP_COLOUR: crate::report::Rgb = [0x20, 0xa0, 0x40];

/// A page that is asked for and never answered, until the server ends.
pub const SILENT: &str = "/silent";

type Page = (&'static str, &'static [u8]);

fn page(path: &str) -> Option<Page> {
    const HTML: &str = "text/html; charset=utf-8";
    Some(match path {
        "/colour" => (HTML, include_bytes!("../pages/colour.html")),
        "/tone" => (HTML, include_bytes!("../pages/tone.html")),
        "/video" => (HTML, include_bytes!("../pages/video.html")),
        "/numbered" => (HTML, include_bytes!("../pages/numbered.html")),
        "/asks" => (HTML, include_bytes!("../pages/asks.html")),
        "/reach" => (HTML, include_bytes!("../pages/reach.html")),
        "/webrtc" => (HTML, include_bytes!("../pages/webrtc.html")),
        "/clip.mp4" => ("video/mp4", include_bytes!("../pages/clip.mp4")),
        "/clip-1080.mp4" => ("video/mp4", include_bytes!("../pages/clip-1080.mp4")),
        "/clip-2160.mp4" => ("video/mp4", include_bytes!("../pages/clip-2160.mp4")),
        "/favicon.ico" => ("image/x-icon", b""),
        _ => return None,
    })
}

/// Serves the pages until it is dropped.
pub struct PageServer {
    server: Arc<tiny_http::Server>,
    port: u16,
    thread: Option<JoinHandle<()>>,
}

impl PageServer {
    pub fn start() -> Result<Self, String> {
        let server = tiny_http::Server::http(("127.0.0.1", 0))
            .map_err(|e| format!("the test pages' server: {e}"))?;
        let port = server
            .server_addr()
            .to_ip()
            .ok_or("the test pages' server has no IP address")?
            .port();
        let server = Arc::new(server);
        let serving = server.clone();
        let thread = std::thread::Builder::new()
            .name("test-pages".into())
            .spawn(move || {
                let mut silent = Vec::new();
                for request in serving.incoming_requests() {
                    let url = request.url().to_string();
                    if url == SILENT {
                        silent.push(request);
                        continue;
                    }
                    // The browser may drop a connection it no longer needs.
                    if let Err(e) = answer(request) {
                        eprintln!("test page {url}: the browser left: {e}");
                    }
                }
            })
            .map_err(|e| format!("the test pages' thread: {e}"))?;
        Ok(Self {
            server,
            port,
            thread: Some(thread),
        })
    }

    pub fn url(&self, path: &str) -> String {
        format!("http://127.0.0.1:{}{path}", self.port)
    }

    pub fn port(&self) -> u16 {
        self.port
    }
}

impl Drop for PageServer {
    fn drop(&mut self) {
        self.server.unblock();
        if let Some(thread) = self.thread.take()
            && thread.join().is_err()
        {
            eprintln!("the test pages' thread panicked");
        }
    }
}

fn answer(request: tiny_http::Request) -> std::io::Result<()> {
    let path = request.url().split('?').next().unwrap_or_default();
    match page(path) {
        Some((kind, body)) => {
            let header = tiny_http::Header::from_bytes("Content-Type", kind)
                .map_err(|()| std::io::Error::other("a bad header"))?;
            request.respond(tiny_http::Response::from_data(body).with_header(header))
        }
        None => request.respond(tiny_http::Response::empty(404)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::judge::BuiltIn;

    fn get(server: &PageServer, path: &str) -> (u16, Vec<u8>) {
        let r = reqwest::blocking::get(server.url(path)).unwrap();
        (r.status().as_u16(), r.bytes().unwrap().to_vec())
    }

    #[test]
    fn the_pages_are_served_and_nothing_else() {
        let server = PageServer::start().unwrap();
        let (status, body) = get(&server, "/colour?set=a");
        assert_eq!(status, 200);
        let text = String::from_utf8(body).unwrap();
        assert!(text.contains("#2060c0") && text.contains("#c06020"));
        for page in [BuiltIn::Clip, BuiltIn::Clip1080, BuiltIn::Clip2160] {
            let (_, clip) = page.path().split_once('?').unwrap();
            assert_eq!(&get(&server, &format!("/{clip}")).1[4..8], b"ftyp");
        }
        assert_eq!(get(&server, "/../Cargo.toml").0, 404);
    }

    #[test]
    fn the_silent_page_never_answers() {
        let server = PageServer::start().unwrap();
        let client = reqwest::blocking::Client::builder()
            .timeout(std::time::Duration::from_millis(300))
            .build()
            .unwrap();
        let asked = client.get(server.url(SILENT)).send();
        assert!(asked.unwrap_err().is_timeout());
        // The others are still served.
        assert_eq!(get(&server, "/tone").0, 200);
    }

    #[test]
    fn the_numbered_page_draws_what_is_read() {
        let html = include_str!("../pages/numbered.html");
        let cell = crate::frames::CODE_CELL;
        assert!(html.contains(&format!("CELL = {cell}, TOP = 40")));
        assert_eq!(crate::frames::CODE_ROW, 40 + cell / 2);
    }
}
