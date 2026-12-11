//! #376: a presentation item's changes reach the server in the order they
//! were made, and a tap plays with the ones made before it.
//!
//! One queue PER ITEM: a request that hangs never holds back another tile. A
//! tap waits only for its own item's changes, at most [`TAP_WAITS_MS`], and
//! one overtaken by a newer tap plays no more: not sent, or aborted on its way.

use std::collections::{HashMap, VecDeque};
use std::future::Future;
use std::pin::Pin;

use futures::channel::oneshot;
use futures::future::select;
use gloo_timers::future::TimeoutFuture;
use leptos::prelude::*;
use web_sys::{AbortController, AbortSignal};

/// The longest a tap waits for its item's changes.
pub const TAP_WAITS_MS: u32 = 3_000;

type Task = Pin<Box<dyn Future<Output = ()>>>;

/// The queues; they belong to the component that makes them. The tasks that
/// run when the page is left still end, the ones after them are dropped.
#[derive(Clone, Copy)]
pub struct ItemQueues {
    /// What waits per item; an item with an entry has a task running.
    waiting: StoredValue<HashMap<i64, VecDeque<Task>>, LocalStorage>,
    /// The newest tap's; aborted by the next one.
    tap: StoredValue<Option<AbortController>, LocalStorage>,
}

impl ItemQueues {
    pub fn new() -> Self {
        Self {
            waiting: StoredValue::new_local(HashMap::new()),
            tap: StoredValue::new_local(None),
        }
    }

    /// Run `task` after every task given before it for `item`.
    pub fn run(self, item: i64, task: impl Future<Output = ()> + 'static) {
        let task: Task = Box::pin(task);
        let idle = self.waiting.try_update_value(|w| {
            let idle = !w.contains_key(&item);
            w.entry(item).or_default().push_back(task);
            idle
        });
        if idle != Some(true) {
            return;
        }
        let next = move || {
            self.waiting.try_update_value(|w| {
                let task = w.get_mut(&item)?.pop_front();
                if task.is_none() {
                    w.remove(&item);
                }
                task
            })
        };
        leptos::task::spawn_local(async move {
            while let Some(Some(task)) = next() {
                task.await;
            }
        });
    }

    /// Run `play` after the tasks given for `item` so far; its signal is
    /// aborted by the next tap.
    pub fn tap<F: Future<Output = ()>>(
        self,
        item: i64,
        play: impl FnOnce(AbortSignal) -> F + 'static,
    ) {
        // Every browser the dashboard runs in has it.
        let Ok(abort) = AbortController::new() else {
            return;
        };
        let signal = abort.signal();
        let before = self.tap.try_update_value(|tap| tap.replace(abort));
        if let Some(before) = before.flatten() {
            before.abort();
        }
        let (saved, all_saved) = oneshot::channel();
        self.run(item, async move {
            let _ = saved.send(());
        });
        leptos::task::spawn_local(async move {
            select(all_saved, TimeoutFuture::new(TAP_WAITS_MS)).await;
            if !signal.aborted() {
                play(signal).await;
            }
        });
    }
}
