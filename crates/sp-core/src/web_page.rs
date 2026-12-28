//! #415: a web page as an item of a presentation, WASM-safe: its settings,
//! their limits and the Slovak reasons one is refused, shared by the server
//! and the page editor.
//!
//! [`WebPage::checked`] judges the text of the address only. Where the
//! address leads (a number written another way, a name that resolves to this
//! PC) is the server's check, `presentation::web_address` in `sp-server`.

use serde::{Deserialize, Serialize};

use crate::audio_fx::{GAIN_MAX_DB, GAIN_MIN_DB};

/// The longest address.
pub const MAX_URL_CHARS: usize = 2_048;
/// The longest CSS.
pub const MAX_CSS_CHARS: usize = 8_000;
/// The smallest page.
pub const MIN_WIDTH: u32 = 320;
pub const MIN_HEIGHT: u32 = 180;
/// The largest page: more points than Arena's compositions have across (2580
/// at SNV, 1792 at PP) nobody would see.
pub const MAX_WIDTH: u32 = 2_560;
pub const MAX_HEIGHT: u32 = 1_440;
/// The zoom a browser offers.
pub const MIN_ZOOM_PERCENT: u32 = 25;
pub const MAX_ZOOM_PERCENT: u32 = 500;

/// A page's settings (V55 `web_pages`); only the address has no default.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WebPage {
    pub url: String,
    #[serde(default = "default_width")]
    pub width: u32,
    #[serde(default = "default_height")]
    pub height: u32,
    #[serde(default = "default_zoom")]
    pub zoom_percent: u32,
    #[serde(default)]
    pub gain_db: f64,
    /// Never closed to make room for another page.
    #[serde(default)]
    pub keep_loaded: bool,
    /// Rules over the page's own.
    #[serde(default)]
    pub css: String,
}

fn default_width() -> u32 {
    1_920
}

fn default_height() -> u32 {
    1_080
}

fn default_zoom() -> u32 {
    100
}

impl Default for WebPage {
    /// No address yet, 1920×1080, 100 %, 0 dB.
    fn default() -> Self {
        Self {
            url: String::new(),
            width: default_width(),
            height: default_height(),
            zoom_percent: default_zoom(),
            gain_db: 0.0,
            keep_loaded: false,
            css: String::new(),
        }
    }
}

/// Why a page's settings are refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WebPageError {
    /// Not `http://` or `https://`.
    Scheme,
    /// Not readable as an address.
    Address,
    /// Longer than [`MAX_URL_CHARS`].
    TooLong,
    /// It leads to this PC (or to a link-local address), and does not name a
    /// program there outright.
    ThisPc,
    /// Its name has no address in the network.
    NotFound,
    Size,
    Zoom,
    Gain,
    Css,
}

impl WebPageError {
    /// The API's and the page's text.
    pub fn text(self) -> &'static str {
        match self {
            Self::Scheme => "Adresa musí začínať http:// alebo https://.",
            Self::Address => "Adresa sa nedá prečítať.",
            Self::TooLong => "Adresa je dlhšia ako 2048 znakov.",
            Self::ThisPc => {
                "Adresa vedie na tento počítač. Program, ktorý na ňom beží, sa otvára len ako http://127.0.0.1:port (port od 1024, nie 8920)."
            }
            Self::NotFound => "Adresa sa v sieti nenašla.",
            Self::Size => "Šírka je 320 až 2560 a výška 180 až 1440 bodov, obe párne.",
            Self::Zoom => "Zväčšenie je 25 až 500 %.",
            Self::Gain => "Hlasitosť je −30 až +12 dB.",
            Self::Css => "CSS má najviac 8000 znakov a nesmie obsahovať @import.",
        }
    }
}

impl WebPage {
    /// These settings with the address trimmed, or why they cannot be
    /// stored.
    pub fn checked(self) -> Result<Self, WebPageError> {
        let url = checked_url(&self.url)?.to_string();
        // Even: the picture is NV12, one colour sample for two points.
        let size = |v: u32, min: u32, max: u32| (min..=max).contains(&v) && v.is_multiple_of(2);
        if !size(self.width, MIN_WIDTH, MAX_WIDTH) || !size(self.height, MIN_HEIGHT, MAX_HEIGHT) {
            return Err(WebPageError::Size);
        }
        if !(MIN_ZOOM_PERCENT..=MAX_ZOOM_PERCENT).contains(&self.zoom_percent) {
            return Err(WebPageError::Zoom);
        }
        if !(GAIN_MIN_DB..=GAIN_MAX_DB).contains(&self.gain_db) {
            return Err(WebPageError::Gain);
        }
        let css = self.css.trim().to_string();
        let typed = |c: char| !c.is_control() || c.is_whitespace();
        // A sheet that is made by a script leaves an import out without a word.
        let imports = css.to_ascii_lowercase().contains("@import");
        if css.chars().count() > MAX_CSS_CHARS || !css.chars().all(typed) || imports {
            return Err(WebPageError::Css);
        }
        Ok(Self { url, css, ..self })
    }
}

/// The address trimmed, when its text can be one of a web page.
fn checked_url(url: &str) -> Result<&str, WebPageError> {
    let url = url.trim();
    if url.chars().count() > MAX_URL_CHARS {
        return Err(WebPageError::TooLong);
    }
    let Some((scheme, rest)) = url.split_once("://") else {
        return Err(WebPageError::Scheme);
    };
    if !["http", "https"]
        .iter()
        .any(|s| scheme.eq_ignore_ascii_case(s))
    {
        return Err(WebPageError::Scheme);
    }
    if rest.is_empty()
        || rest.starts_with(['/', '?', '#'])
        || url.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        return Err(WebPageError::Address);
    }
    Ok(url)
}

/// The editor's fields as typed.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Typed {
    pub url: String,
    pub width: String,
    pub height: String,
    pub zoom: String,
    pub gain: String,
    pub keep_loaded: bool,
    pub css: String,
}

impl From<&WebPage> for Typed {
    fn from(page: &WebPage) -> Self {
        Self {
            url: page.url.clone(),
            width: page.width.to_string(),
            height: page.height.to_string(),
            zoom: page.zoom_percent.to_string(),
            gain: page.gain_db.to_string(),
            keep_loaded: page.keep_loaded,
            css: page.css.clone(),
        }
    }
}

impl Typed {
    /// The page typed (a decimal comma is read too), or the Slovak reason it
    /// is not saved.
    pub fn page(&self) -> Result<WebPage, &'static str> {
        let whole = |text: &str, why: WebPageError| text.trim().parse::<u32>().map_err(|_| why);
        let page = || {
            WebPage {
                url: self.url.clone(),
                width: whole(&self.width, WebPageError::Size)?,
                height: whole(&self.height, WebPageError::Size)?,
                zoom_percent: whole(&self.zoom, WebPageError::Zoom)?,
                gain_db: self
                    .gain
                    .trim()
                    .replace(',', ".")
                    .replace('−', "-")
                    .parse()
                    .map_err(|_| WebPageError::Gain)?,
                keep_loaded: self.keep_loaded,
                css: self.css.clone(),
            }
            .checked()
        };
        page().map_err(WebPageError::text)
    }
}

/// #415: the page a presentation plays, on its row of `GET
/// /api/v1/ndi/health` (`state`, `reason`: as on `GET /api/v1/web-pages`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlayingPage {
    pub item_id: i64,
    pub state: String,
    #[serde(default)]
    pub reason: Option<String>,
}

/// What the dashboard says of a page that is not there; `None` once it is.
/// `closed`, `waiting` and `lost` are the operator's view: its server closed it,
/// another page is in the hand, or the line broke.
pub fn page_note(state: &str, reason: Option<&str>) -> Option<String> {
    match state {
        "loading" => Some(reason.unwrap_or("Stránka sa načítava…").to_string()),
        "failed" => Some(format!(
            "{} Skúsi sa znova.",
            reason.unwrap_or("Stránka sa nenačítala.")
        )),
        "crashed" => Some("Stránka spadla, načíta sa znova.".to_string()),
        "closed" | "waiting" => reason.map(str::to_string),
        "lost" => Some("Spojenie sa prerušilo, skúša sa znova…".to_string()),
        _ => None,
    }
}

/// The refusal of a play while this server has no page host.
pub const NO_HOST_SK: &str = "Webové stránky sa zatiaľ nedajú prehrať.";

#[cfg(test)]
#[path = "web_page_tests.rs"]
mod tests;
