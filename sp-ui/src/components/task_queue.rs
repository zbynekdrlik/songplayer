//! #376: a presentation item's changes reach the server in the order they
//! were made, and a tap plays with the ones made before it.
//!
//! One queue PER ITEM: a request that hangs never holds back another tile. A
//! tap waits only for its own item's changes, at most [`TAP_WAITS_MS`], and
//! one overtaken by a newer tap meanwhile plays no more.

use std::collections::{HashMap, VecDeque};
use std::future::Future;
use std::pin::Pin;

use futures::channel::oneshot;
use futures::future::select;
use gloo_timers::future::TimeoutFuture;
use leptos::prelude::*;

/// The longest a tap waits for its item's changes.
pub const TAP_WAITS_MS: u32 = 3_000;

type Task = Pin<Box<dyn Future<Output = ()>>>;

/// The queues; they belong to the component that makes them. The tasks that
/// run when the page is left still end, the ones after them are dropped.
#[derive(Clone, Copy)]
pub struct ItemQueues {
    /// What waits per item; an item with an entry has a task running.
    waiting: StoredValue<HashMap<i64, VecDeque<Task>>, LocalStorage>,
    /// The newest tap.
    tap: StoredValue<u32>,
}

impl ItemQueues {
    pub fn new() -> Self {
        Self {
            waiting: StoredValue::new_local(HashMap::new()),
            tap: StoredValue::new(0),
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

    /// Run `play` after the tasks given for `item` so far.
    pub fn tap(self, item: i64, play: impl Future<Output = ()> + 'static) {
        self.tap.update_value(|t| *t = t.wrapping_add(1));
        let this = self.tap.get_value();
        let (saved, all_saved) = oneshot::channel();
        self.run(item, async move {
            let _ = saved.send(());
        });
        leptos::task::spawn_local(async move {
            select(all_saved, TimeoutFuture::new(TAP_WAITS_MS)).await;
            if self.tap.try_get_value() == Some(this) {
                play.await;
            }
        });
    }
}
