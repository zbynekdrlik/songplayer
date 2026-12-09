//! #165: the single work area — one `PlaylistCard` for the selected playlist.
//! #194: the old "Práve hrá" now-playing strip is gone; now-playing lives in the
//! card's shared `Player` (one playback surface), and the dashboard's auto-follow
//! Effect already preselects the playing playlist on a fresh load.

use leptos::prelude::*;

use crate::components::{playlist_card, video_list};
use crate::store::DashboardStore;

#[component]
pub fn PlaylistWorkspace() -> impl IntoView {
    let store = use_context::<DashboardStore>().expect("DashboardStore in context");

    view! {
        <div class="playlist-workspace" data-testid="playlist-workspace">
            // #248: `display: contents` — the two columns below are the
            // Prehľad grid's own items.
            // The single work area for the selected playlist. Reuses PlaylistCard
            // (no duplication); badge off — the #164 badge lives in the selector
            // rows + header summary, not here.
            {move || {
                let pls = store.playlists.get();
                let selected = store.selected_playlist.get();
                match selected.and_then(|id| pls.into_iter().find(|p| p.id == id)) {
                    Some(pl) => {
                        // #248 (mockup v2): the card (now playing, transport,
                        // mixer, volume) is the middle column, the song list
                        // with its search the right one.
                        let pid = pl.id;
                        let name = pl.name.clone();
                        view! {
                            <div class="ov-now" data-testid="ov-now">
                                <playlist_card::PlaylistCard
                                    playlist=pl
                                    show_badge=false
                                    show_songs=false
                                />
                            </div>
                            <section class="ov-songs" data-testid="ov-songs">
                                <video_list::VideoList playlist_id=pid playlist_name=name />
                            </section>
                        }
                            .into_any()
                    }
                    None => {
                        view! {
                            <crate::components::state_block::StateBlock
                                kind=crate::components::state_block::StateKind::Empty
                                empty_label="Žiadne playlisty".to_string()
                            />
                        }
                            .into_any()
                    }
                }
            }}
        </div>
    }
}
