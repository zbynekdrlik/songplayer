//! The host's end of the pipe, on a thread of its own: tokio's pipe reads and
//! writes at the same time, which one plain handle cannot.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc;
use std::thread::JoinHandle;

use sp_web::protocol::{Command, Event, Sound, WireError, read_command, write};
use tokio::io::{ReadHalf, WriteHalf};
use tokio::net::windows::named_pipe::{ClientOptions, NamedPipeClient};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};

/// Frames that may wait for SongPlayer; beyond it pictures and sound are
/// left out. What a page's state depends on always goes.
const MOST_WAITING: usize = 200;

enum Out {
    Frame(Vec<u8>),
    End,
}

/// What the host says; from any thread, never waiting.
#[derive(Clone)]
pub struct Sender {
    to: UnboundedSender<Out>,
    waiting: Arc<AtomicUsize>,
}

impl Sender {
    fn send(&self, frame: Result<Vec<u8>, String>) {
        match frame {
            Ok(frame) => {
                self.waiting.fetch_add(1, Ordering::Relaxed);
                // Closed: SongPlayer is gone and the host is ending.
                let _ = self.to.send(Out::Frame(frame));
            }
            Err(e) => eprintln!("a message that cannot be sent: {e}"),
        }
    }

    pub fn event(&self, event: &Event) {
        self.send(event.frame());
    }

    fn has_room(&self) -> bool {
        self.waiting.load(Ordering::Relaxed) < MOST_WAITING
    }

    /// A picture: the next one replaces it, so it may be left out.
    pub fn picture(&self, event: &Event) {
        if self.has_room() {
            self.event(event);
        }
    }

    pub fn sound(&self, sound: &Sound) {
        if self.has_room() {
            self.send(sound.frame());
        }
    }
}

pub struct Link {
    pub out: Sender,
    /// Ends when SongPlayer closed the pipe.
    pub commands: mpsc::Receiver<Command>,
    thread: JoinHandle<()>,
}

pub fn open(name: &str) -> Result<Link, String> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_io()
        .build()
        .map_err(|e| format!("the pipe's runtime: {e}"))?;
    let pipe = {
        let _in = runtime.enter();
        ClientOptions::new()
            .open(name)
            .map_err(|e| format!("opening SongPlayer's pipe: {e}"))?
    };
    let (to, frames) = unbounded_channel();
    let (tell, commands) = mpsc::channel();
    let waiting = Arc::new(AtomicUsize::new(0));
    let out = Sender {
        to,
        waiting: waiting.clone(),
    };
    let thread = std::thread::Builder::new()
        .name("pipe".into())
        .spawn(move || {
            runtime.block_on(async move {
                let (reader, writer) = tokio::io::split(pipe);
                let write = write_all(writer, frames, &waiting);
                tokio::pin!(write);
                tokio::select! {
                    () = read(reader, tell) => {}
                    () = &mut write => return,
                }
                // What is still to be said has a reader only while SongPlayer
                // lives; a gone one ends this at the first write.
                write.await;
            });
        })
        .map_err(|e| format!("the pipe's thread: {e}"))?;
    Ok(Link {
        out,
        commands,
        thread,
    })
}

impl Link {
    /// Say the rest and close the pipe.
    pub fn end(self) {
        let _ = self.out.to.send(Out::End);
        if self.thread.join().is_err() {
            eprintln!("the pipe's thread panicked");
        }
    }
}

async fn read(mut from: ReadHalf<NamedPipeClient>, tell: mpsc::Sender<Command>) {
    loop {
        match read_command(&mut from).await {
            Ok(command) => {
                if tell.send(command).is_err() {
                    return;
                }
            }
            Err(WireError::End) => return,
            Err(e) => {
                eprintln!("SongPlayer's pipe: {e}");
                return;
            }
        }
    }
}

async fn write_all(
    mut to: WriteHalf<NamedPipeClient>,
    mut frames: UnboundedReceiver<Out>,
    waiting: &AtomicUsize,
) {
    while let Some(Out::Frame(frame)) = frames.recv().await {
        waiting.fetch_sub(1, Ordering::Relaxed);
        if let Err(e) = write(&mut to, &frame).await {
            eprintln!("SongPlayer's pipe: {e}");
            return;
        }
    }
}
