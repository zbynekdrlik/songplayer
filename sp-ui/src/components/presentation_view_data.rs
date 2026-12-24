//! What `GET /api/v1/presentations/{id}` answers, as the page "Prezentácie"
//! reads it.

use serde::Deserialize;
use sp_core::ndi_item::NdiItem;
use sp_core::presentation_trim::Trim;
use sp_core::presentation_view;
use sp_core::web_page::WebPage;

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Item {
    pub id: i64,
    pub video_id: i64,
    pub kind: String,
    pub title: String,
    pub duration_ms: Option<u64>,
    pub ready: bool,
    pub start_ms: Option<u64>,
    pub end_ms: Option<u64>,
    pub fade_ms: u64,
    /// #392 gap 2: its own transition into it (absent / null = the
    /// presentation's).
    #[serde(default)]
    pub xfade_ms: Option<u64>,
    /// #392 gap 5: a video's end holds its last picture.
    #[serde(default)]
    pub end_hold: bool,
    /// #392 gap 3: how its pictures are placed (`fit` | `fill` | `stretch`;
    /// absent = the whole picture).
    #[serde(default)]
    pub fit: String,
    /// #415: a web page's settings.
    #[serde(default)]
    pub web_page: Option<WebPage>,
    /// #415: an NDI input's settings.
    #[serde(default)]
    pub ndi_input: Option<NdiItem>,
}

impl Item {
    pub fn trim(&self) -> Trim {
        Trim {
            start_ms: self.start_ms,
            end_ms: self.end_ms,
        }
    }

    /// What its tile is built from. Its points, its fade and a page's
    /// settings are not in it: a tile rebuilt by a save would lose the tap
    /// that came right after it.
    pub fn tile(&self) -> (i64, i64, String, String, Option<u64>, bool) {
        let (kind, title) = (self.kind.clone(), self.title.clone());
        (
            self.id,
            self.video_id,
            kind,
            title,
            self.duration_ms,
            self.ready,
        )
    }

    /// Its length; 0 for a still, or not known yet.
    pub fn length_ms(&self) -> u64 {
        let ms = self
            .duration_ms
            .filter(|_| !presentation_view::stands(&self.kind));
        ms.unwrap_or(0)
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct ImportState {
    pub upload_id: String,
    pub name: String,
    pub state: String,
    #[serde(default)]
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct View {
    pub name: String,
    pub items: Vec<Item>,
    pub imports: Vec<ImportState>,
    /// #378: its slideshow (absent from an older server = off).
    #[serde(default)]
    pub slideshow: Option<sp_core::presentation_slideshow::Slideshow>,
    /// #415: the server can show web pages (absent from an older one): only
    /// then the page offers to add one.
    #[serde(default)]
    pub web_host: bool,
}
