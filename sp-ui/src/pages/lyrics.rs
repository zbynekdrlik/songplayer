//! Lyrics management page (#248 mockup v2, approved 8.12.2026): the queue
//! card, three counts, then ONE table of every playlist's songs with a search
//! (the Prehľad rule, `sp_core::shell::song_matches`), a state filter
//! (Všetky / ★ overené / základné / chýba, `sp_core::lyrics_view`) and a
//! playlist filter — instead of one section per playlist under each other.

use std::collections::HashMap;

use leptos::prelude::*;
use leptos::task::spawn_local;
use sp_core::lyrics_view::{LyricsFilter, LyricsState, counts};

use crate::api;
use crate::components::lyrics_queue_card::LyricsQueueCard;
use crate::components::lyrics_song_detail::LyricsSongDetailModal;
use crate::components::lyrics_song_row::LyricsSongRow;
use crate::store::{DashboardStore, LyricsSongEntry, ReprocessOutcome};

/// One table row: a playlist's song.
#[derive(Clone, PartialEq)]
struct Row {
    playlist_id: i64,
    playlist: String,
    entry: LyricsSongEntry,
}

impl Row {
    fn state(&self) -> LyricsState {
        LyricsState::of(self.entry.has_lyrics, self.entry.lyrics_reference)
    }
}

#[component]
pub fn LyricsPage() -> impl IntoView {
    let store = expect_context::<DashboardStore>();
    let selected = RwSignal::new(None::<i64>);
    let on_details: Callback<i64> = Callback::new(move |id| selected.set(Some(id)));
    let on_close: Callback<()> = Callback::new(move |_| selected.set(None));

    // Every playlist's songs, by playlist id; fetched once per playlist the
    // store lists (a cold deep link fills the store first).
    let songs: RwSignal<HashMap<i64, Vec<LyricsSongEntry>>> = RwSignal::new(HashMap::new());
    let asked: StoredValue<Vec<i64>> = StoredValue::new(Vec::new());
    Effect::new(move |_| {
        for p in store.playlists.get() {
            if asked.with_value(|a| a.contains(&p.id)) {
                continue;
            }
            asked.update_value(|a| a.push(p.id));
            let pid = p.id;
            spawn_local(async move {
                if let Ok(items) = api::get_lyrics_songs(Some(pid)).await {
                    let parsed: Vec<LyricsSongEntry> = items
                        .into_iter()
                        .filter_map(|v| serde_json::from_value(v).ok())
                        .collect();
                    songs.update(|m| {
                        m.insert(pid, parsed);
                    });
                }
            });
        }
    });

    let query = RwSignal::new(String::new());
    let filter = RwSignal::new(LyricsFilter::All);
    // 0 = every playlist.
    let playlist_filter = RwSignal::new(0_i64);

    // Every row in the playlists' order, then the table's order inside one.
    let all_rows = Memo::new(move |_| {
        let map = songs.get();
        store
            .playlists
            .get()
            .into_iter()
            .flat_map(|p| {
                map.get(&p.id)
                    .cloned()
                    .unwrap_or_default()
                    .into_iter()
                    .map(move |entry| Row {
                        playlist_id: p.id,
                        playlist: p.name.clone(),
                        entry,
                    })
            })
            .collect::<Vec<Row>>()
    });
    let in_playlist = move || {
        let pid = playlist_filter.get();
        all_rows
            .get()
            .into_iter()
            .filter(move |r| pid == 0 || r.playlist_id == pid)
    };
    let tally = Memo::new(move |_| counts(in_playlist().map(|r| r.state())));
    let shown = Memo::new(move |_| {
        let q = query.get();
        let f = filter.get();
        in_playlist()
            .filter(|r| f.admits(r.state()))
            .filter(|r| {
                let title = r
                    .entry
                    .song
                    .clone()
                    .unwrap_or_else(|| r.entry.youtube_id.clone());
                sp_core::shell::song_matches(&q, &title, r.entry.artist.as_deref().unwrap_or(""))
            })
            .collect::<Vec<Row>>()
    });

    let last_reprocess = store.last_reprocess;
    let on_reprocess_playlist = move |_| {
        let pid = playlist_filter.get_untracked();
        if pid == 0 {
            return;
        }
        spawn_local(async move {
            if let Ok(v) = api::post_reprocess_playlist(pid).await {
                let queued = v.get("queued").and_then(|x| x.as_i64()).unwrap_or(0);
                let blocked = v
                    .get("blocked_by_asr_gap")
                    .and_then(|x| x.as_i64())
                    .unwrap_or(0);
                last_reprocess.set(Some(ReprocessOutcome {
                    queued,
                    blocked_by_asr_gap: blocked,
                }));
            }
        });
    };

    view! {
        <div class="lyrics-page">
            <LyricsQueueCard />
            <div class="lyrics-stats" data-testid="lyrics-stats">
                <div class="lyrics-stat" data-testid="lyrics-stat-text">
                    <b>{move || tally.get().with_text}</b>
                    <span>"skladieb s textom"</span>
                </div>
                <div class="lyrics-stat lyrics-stat-star" data-testid="lyrics-stat-star">
                    <b>{move || tally.get().star}</b>
                    <span>"★ overený text"</span>
                </div>
                <div class="lyrics-stat" data-testid="lyrics-stat-missing">
                    <b>{move || tally.get().missing}</b>
                    <span>"bez textu"</span>
                </div>
            </div>
            <section class="lyrics-table" data-testid="lyrics-table">
                <div class="lyrics-filters">
                    <input
                        type="search"
                        class="video-list-search lyrics-search"
                        data-testid="lyrics-search"
                        placeholder="Hľadať skladbu…"
                        prop:value=move || query.get()
                        on:input=move |ev| query.set(event_target_value(&ev))
                    />
                    <span class="lyrics-seg" role="group">
                        {LyricsFilter::ALL
                            .into_iter()
                            .map(|f| {
                                view! {
                                    <button
                                        type="button"
                                        class="lyrics-seg-btn"
                                        class:on=move || filter.get() == f
                                        data-testid=format!("lyrics-filter-{}", f.key())
                                        on:click=move |_| filter.set(f)
                                    >
                                        {f.label()}
                                    </button>
                                }
                            })
                            .collect_view()}
                    </span>
                    <select
                        class="lyrics-playlist-filter"
                        data-testid="lyrics-playlist-filter"
                        on:change=move |ev| {
                            playlist_filter.set(event_target_value(&ev).parse().unwrap_or(0))
                        }
                    >
                        <option value="0" selected=move || playlist_filter.get() == 0>
                            "Všetky playlisty"
                        </option>
                        <For
                            each=move || store.playlists.get()
                            key=|p| p.id
                            let:p
                        >
                            <option
                                value=p.id.to_string()
                                selected=move || playlist_filter.get() == p.id
                            >
                                {p.name.clone()}
                            </option>
                        </For>
                    </select>
                    <Show when=move || playlist_filter.get() != 0>
                        <button
                            type="button"
                            class="lyrics-reprocess-playlist"
                            data-testid="lyrics-reprocess-playlist"
                            on:click=on_reprocess_playlist
                        >
                            "Znova spracovať celý zoznam"
                        </button>
                    </Show>
                </div>
                <div class="lyrics-count" data-testid="lyrics-count">
                    {move || format!("{} z {} skladieb", shown.get().len(), in_playlist().count())}
                </div>
                <div class="lyrics-songs">
                    <For
                        each=move || shown.get()
                        key=|r: &Row| (r.playlist_id, r.entry.video_id)
                        let:row
                    >
                        <LyricsSongRow
                            entry=row.entry.clone()
                            playlist=row.playlist.clone()
                            on_details=on_details
                        />
                    </For>
                </div>
            </section>
            {move || {
                selected
                    .get()
                    .map(|id| {
                        view! { <LyricsSongDetailModal video_id=id on_close=on_close /> }
                    })
            }}
        </div>
    }
}
