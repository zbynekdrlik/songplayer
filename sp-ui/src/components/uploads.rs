//! #377: the files sent to presentations belong to the APP, not to the page.
//!
//! `App` calls [`Uploads::install`] once (a context, like `Program`): the
//! queue, its one runner and the files live as long as the browser tab, so
//! an upload and every file still waiting go on when another page is
//! opened. `/prezentacie` shows its presentation's tiles from it and hands
//! it new files; [`UploadIndicator`] in the top bar shows the progress on
//! every page. Closing or reloading the tab while something is to be sent
//! asks first (`beforeunload`). The rules (order, state, texts) are
//! `sp_core::upload_queue`.

use std::collections::HashMap;

use leptos::prelude::*;
use sp_core::upload_queue::{UploadEntry, UploadQueue};

use crate::app::{Page, open_page};
use crate::components::presentation_upload::{Source, send_file};
use crate::components::selection;
use crate::store::DashboardStore;

/// The app's upload queue (a `Copy` handle).
#[derive(Clone, Copy)]
pub struct Uploads {
    queue: RwSignal<UploadQueue>,
    /// The files not yet sent, by key (a browser's `File` is no `Send` value).
    files: StoredValue<HashMap<u64, Source>, LocalStorage>,
    running: StoredValue<bool>,
    /// Counts the files sent whole, so the page reads its items again.
    landed: RwSignal<u64>,
}

impl Uploads {
    /// Make the queue and provide it; called once by `App`.
    pub fn install() -> Self {
        let this = Self {
            queue: RwSignal::new(UploadQueue::default()),
            files: StoredValue::new_local(HashMap::new()),
            running: StoredValue::new(false),
            landed: RwSignal::new(0),
        };
        provide_context(this);
        // A presentation deleted elsewhere (another browser, the API) takes
        // its files too: once the playlists are read, a queued presentation
        // that is no longer listed is forgotten (#377 review round 2: its
        // failures had no tile to close).
        let store = expect_context::<DashboardStore>();
        Effect::new(move |_| {
            let listed: Vec<i64> = store
                .playlists
                .with(|all| all.iter().map(|p| p.id).collect());
            if listed.is_empty() {
                return;
            }
            let gone: Vec<i64> = this.queue.with_untracked(|q| {
                let mut ids: Vec<i64> = q.entries().iter().map(|e| e.presentation).collect();
                ids.dedup();
                ids.retain(|id| !listed.contains(id));
                ids
            });
            for id in gone {
                this.forget(id);
            }
        });
        // Ask before the tab is closed or reloaded while a file waits or
        // goes: the browser shows its own question.
        let queue = this.queue;
        window_event_listener(leptos::ev::beforeunload, move |ev| {
            if queue.try_with_untracked(|q| q.busy()) == Some(true) {
                ev.prevent_default();
                ev.set_return_value("Nahrávanie prebieha");
            }
        });
        this
    }

    /// Put files at the back of the queue for presentation `id` and send
    /// them, one after another (#372).
    pub fn send(self, id: i64, files: Vec<Source>) {
        for file in files {
            let Some(key) = self.queue.try_update(|q| q.add(id, file.name())) else {
                return;
            };
            self.files.update_value(|m| {
                m.insert(key, file);
            });
        }
        if self.running.get_value() {
            return;
        }
        self.running.set_value(true);
        leptos::task::spawn_local(async move {
            while let Some(Some((key, id))) = self.queue.try_update(|q| q.take_next()) {
                let Some(Some(file)) = self.files.try_update_value(|m| m.remove(&key)) else {
                    let _ = self.queue.try_update(|q| q.failed(key, "súbor sa stratil"));
                    continue;
                };
                let queue = self.queue;
                let sent = send_file(id, file, move |p| {
                    let _ = queue.try_update(|q| q.progress(key, p));
                })
                .await;
                match sent {
                    Ok(()) => {
                        let _ = self.queue.try_update(|q| q.done(key));
                        let _ = self.landed.try_update(|n| *n += 1);
                    }
                    Err(e) => {
                        let _ = self.queue.try_update(|q| q.failed(key, e));
                    }
                }
            }
            let _ = self.running.try_set_value(false);
        });
    }

    /// The files of presentation `id`, in order (its tiles).
    pub fn of(self, id: i64) -> Vec<UploadEntry> {
        self.queue.with(|q| q.of(id))
    }

    /// The text and the percent of one file's tile, read reactively (its
    /// tile is keyed on its state, never rebuilt by a progress tick).
    pub fn tile(self, key: u64) -> Option<(String, u32)> {
        self.queue
            .with(|q| q.entry(key).map(|e| (e.tile_text(), e.percent)))
    }

    /// The presentation was deleted: its files leave the queue, and their
    /// tiles with them (#377 review: a failure there could never be closed).
    pub fn forget(self, id: i64) {
        let gone = self
            .queue
            .try_update(|q| q.forget_presentation(id))
            .unwrap_or_default();
        let _ = self.files.try_update_value(|m| {
            for key in gone {
                m.remove(&key);
            }
        });
    }

    /// Close a failed file's tile.
    pub fn dismiss(self, key: u64) {
        self.queue.update(|q| q.dismiss(key));
    }

    /// Changes each time a file was sent whole.
    pub fn landed(self) -> u64 {
        self.landed.get()
    }
}

/// The progress on every page, in the top bar; a click opens
/// `/prezentacie` on the presentation that needs the operator (a failure,
/// else the file being sent). Nothing while there is nothing to say. The
/// button is made once per appearance: a progress tick changes its text
/// only, so a click is never lost to a rebuilt node.
#[component]
pub fn UploadIndicator() -> impl IntoView {
    let uploads = expect_context::<Uploads>();
    let store = expect_context::<DashboardStore>();
    let page = expect_context::<RwSignal<Page>>();
    let summary = Memo::new(move |_| uploads.queue.with(|q| q.summary()));
    let shown = Memo::new(move |_| summary.with(Option::is_some));
    let busy = Memo::new(move |_| uploads.queue.with(|q| q.busy()));
    let open = move |_| {
        if let Some(id) = uploads.queue.with_untracked(|q| q.focus()) {
            selection::select(store, id);
        }
        open_page(page, Page::Presentations);
    };
    move || {
        shown.get().then(|| {
            view! {
                <button
                    class="upload-indicator"
                    class:failed=move || !busy.get()
                    data-testid="upload-indicator"
                    title=move || summary.get().unwrap_or_default()
                    on:click=open
                >
                    {move || summary.get().unwrap_or_default()}
                </button>
            }
        })
    }
}
