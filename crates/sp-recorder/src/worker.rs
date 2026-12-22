//! One worker thread behind a bounded queue: the downscale of a 1080p picture
//! must not hold up the thread that takes the frames from the SDK.

use std::sync::mpsc::{Receiver, SyncSender, TrySendError, channel, sync_channel};
use std::thread::JoinHandle;

/// Pictures that may wait: half a second, 62 MB of 1080p UYVY.
pub const QUEUED_PICTURES: usize = 15;

/// Does `work` on every job, in order.
#[derive(Debug)]
pub struct Worker<J, R> {
    jobs: Option<SyncSender<J>>,
    results: Receiver<R>,
    thread: Option<JoinHandle<()>>,
}

impl<J: Send + 'static, R: Send + 'static> Worker<J, R> {
    pub fn start(queued: usize, work: impl Fn(J) -> R + Send + 'static) -> std::io::Result<Self> {
        let (jobs, todo) = sync_channel::<J>(queued);
        let (done, results) = channel();
        let thread = std::thread::Builder::new()
            .name("downscale".into())
            .spawn(move || {
                for job in todo {
                    if done.send(work(job)).is_err() {
                        break;
                    }
                }
            })?;
        Ok(Self {
            jobs: Some(jobs),
            results,
            thread: Some(thread),
        })
    }

    /// Queue `job`. Never waits: `Ok(false)` = the queue is full and the job
    /// is lost.
    pub fn push(&self, job: J) -> Result<bool, String> {
        match self.jobs.as_ref().map(|jobs| jobs.try_send(job)) {
            Some(Ok(())) => Ok(true),
            Some(Err(TrySendError::Full(_))) => Ok(false),
            Some(Err(TrySendError::Disconnected(_))) | None => Err("the worker died".into()),
        }
    }

    /// What is done so far.
    pub fn done(&self) -> impl Iterator<Item = R> + '_ {
        self.results.try_iter()
    }

    /// Let the worker finish its queue and give the rest.
    pub fn finish(mut self) -> Result<Vec<R>, String> {
        self.jobs = None;
        let rest = self.results.iter().collect();
        match self.thread.take().map(JoinHandle::join) {
            Some(Err(_)) => Err("the worker died".into()),
            _ => Ok(rest),
        }
    }
}

#[cfg(test)]
#[path = "worker_tests.rs"]
mod tests;
