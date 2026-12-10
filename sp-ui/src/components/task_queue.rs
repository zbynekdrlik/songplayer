//! #376: a page's requests that must reach the server in the order they were
//! made, one at a time: a point saved, then the tap that plays from it.

use std::collections::VecDeque;
use std::future::Future;
use std::pin::Pin;

use leptos::prelude::*;

type Task = Pin<Box<dyn Future<Output = ()>>>;

/// The queue; it belongs to the component that makes it. The task that runs
/// when the page is left still ends, the ones after it are dropped.
#[derive(Clone, Copy)]
pub struct TaskQueue {
    waiting: StoredValue<VecDeque<Task>, LocalStorage>,
    running: StoredValue<bool>,
}

impl TaskQueue {
    pub fn new() -> Self {
        Self {
            waiting: StoredValue::new_local(VecDeque::new()),
            running: StoredValue::new(false),
        }
    }

    /// Run `task` after every task given before it (at once with none).
    pub fn run(self, task: impl Future<Output = ()> + 'static) {
        self.waiting.update_value(|w| w.push_back(Box::pin(task)));
        if self.running.get_value() {
            return;
        }
        self.running.set_value(true);
        leptos::task::spawn_local(async move {
            while let Some(Some(task)) = self.waiting.try_update_value(VecDeque::pop_front) {
                task.await;
            }
            let _ = self.running.try_set_value(false);
        });
    }
}
