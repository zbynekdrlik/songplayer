//! The contained start of the page host on Windows (#415; out of the mutation
//! gate, `.cargo/mutants.toml`: process, job and pipe calls no Linux runner
//! can make; the decisions are in `client.rs`, `launch.rs` and `sp-web`).
//!
//! One start: CEF's files (downloaded by a thread of its own when they are
//! missing), our DLL copied beside them, a new pipe that only this user may
//! open, and the process: no window, no admin rights, inside a Job object that
//! ends it and its children with SongPlayer, holds them below normal priority
//! and under one memory limit. Then its connect, and the check that it is it.

use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use sp_web::bundle;
use sp_web::win::job::{self, Contained, Limits};
use sp_web::win::{background_thread, pipe, sockets, token};
use tokio::io::{ReadHalf, WriteHalf};
use tokio::net::windows::named_pipe::{NamedPipeServer, ServerOptions};
use tokio::time::{Instant, sleep, timeout};
use tracing::{info, warn};

use super::client::{Launch, Process, Started};
use super::feed::SharedTexture;
use super::launch::{
    BUNDLE_AGAIN, Files, HOST_LOG, MEMORY_MB, PROCESSOR_PERCENT, Setup, argument, pipe_name,
};
use super::proxy::Guests;
use crate::audio_host::launch::pipe_client_is_host;

/// How long an ended host's processes may take to be gone.
const END_WAIT: Duration = Duration::from_secs(5);
const CONNECT_WAIT: Duration = Duration::from_secs(20);

pub struct Launcher {
    files: Files,
    starts: u64,
    /// Why there is no CEF, and when it is tried again.
    no_bundle: Option<(String, Instant)>,
}

impl Launcher {
    pub fn new(files: Files) -> Self {
        Self {
            files,
            starts: 0,
            no_bundle: None,
        }
    }

    /// CEF's folder. The download has a thread of its own: SongPlayer's end
    /// never waits for it, and unpacking 430 MB takes nothing from the pictures
    /// and the sound (SongPlayer's own priority is high).
    async fn bundle(&mut self) -> Result<PathBuf, String> {
        if let Some((why, again)) = &self.no_bundle
            && Instant::now() < *again
        {
            return Err(why.clone());
        }
        let tools = self.files.tools.clone();
        if bundle::installed(&tools).is_none() {
            info!(url = bundle::CEF_URL, "web host: getting CEF");
        }
        let (tell, told) = tokio::sync::oneshot::channel();
        std::thread::Builder::new()
            .name("web-host-cef".into())
            .spawn(move || {
                if let Err(e) = background_thread() {
                    warn!(e, "web host: getting CEF");
                }
                let _ = tell.send(bundle::ensure(&tools));
            })
            .map_err(|e| format!("the thread that gets CEF: {e}"))?;
        let got = told
            .await
            .unwrap_or_else(|_| Err("getting CEF ended without a word".to_string()));
        self.no_bundle = got
            .as_ref()
            .err()
            .map(|why| (why.clone(), Instant::now() + BUNDLE_AGAIN));
        got
    }
}

/// Start the process. It copies files and Windows writes the rights into every
/// file of the profile, so it runs on a thread that may block. Dropped before
/// it is waited for, the process ends.
fn process(files: &Files, cef: &Path, pipe: &str) -> Result<Contained, String> {
    if !files.dll.is_file() {
        return Err(format!("{} is missing", files.dll.display()));
    }
    let exe = bundle::assemble(cef, &files.dll)?;
    let plain = token::plain()?;
    for folder in [&files.profile, &files.logs] {
        std::fs::create_dir_all(folder).map_err(|e| format!("making {}: {e}", folder.display()))?;
        if let Some(plain) = &plain {
            plain.allow(folder)?;
        }
    }
    let limits = Limits {
        below_normal: true,
        memory_mb: MEMORY_MB,
        processor_percent: Some(PROCESSOR_PERCENT),
    };
    let log = files.logs.join(HOST_LOG);
    job::start(&exe, &argument(pipe), &limits, plain.as_ref(), &log)
}

fn server(name: &str) -> Result<NamedPipeServer, String> {
    let mut rights = pipe::Rights::new()?;
    let mut options = ServerOptions::new();
    options
        .first_pipe_instance(true)
        .reject_remote_clients(true)
        .max_instances(1);
    // SAFETY: a whole SECURITY_ATTRIBUTES that outlives the call.
    unsafe { options.create_with_security_attributes_raw(name, rights.as_ptr()) }
        .map_err(|e| format!("making the pipe {name}: {e}"))
}

#[async_trait::async_trait]
impl Process for Contained {
    async fn ended(self) {
        if let Err(e) = self.kill_all() {
            warn!(e, "web host: the old host");
        }
        let until = Instant::now() + END_WAIT;
        loop {
            match self.processes() {
                Ok(left) if left.is_empty() => return,
                Ok(left) if Instant::now() >= until => {
                    warn!(?left, "web host: processes of the old host do not end");
                    return;
                }
                Ok(_) => sleep(Duration::from_millis(20)).await,
                Err(e) => return warn!(e, "web host: the old host"),
            }
        }
    }

    fn guests(&self) -> Guests {
        let members = self.members();
        Arc::new(move |from, to| match sockets::owner(from, to)? {
            Some(pid) => members.has(pid),
            None => Ok(false),
        })
    }

    fn texture(&self, theirs: u64) -> Result<SharedTexture, String> {
        self.open_handle(theirs)
    }
}

#[async_trait::async_trait]
impl Launch for Launcher {
    type Reader = ReadHalf<NamedPipeServer>;
    type Writer = WriteHalf<NamedPipeServer>;
    type Process = Contained;

    fn setup(&self) -> Setup {
        Setup {
            profile: self.files.profile.clone(),
            logs: self.files.logs.clone(),
            gpu: self.files.gpu,
        }
    }

    async fn prepare(&mut self) -> Result<(), String> {
        self.bundle().await.map(drop)
    }

    async fn start(
        &mut self,
    ) -> Result<Started<Self::Reader, Self::Writer, Self::Process>, String> {
        let cef = self.bundle().await?;
        self.starts += 1;
        let name = pipe_name(std::process::id(), self.starts);
        let server = server(&name)?;
        let files = self.files.clone();
        let process = tokio::task::spawn_blocking(move || process(&files, &cef, &name))
            .await
            .map_err(|e| format!("starting the host: {e}"))??;
        info!(pid = process.pid, "web host: started");
        match timeout(CONNECT_WAIT, server.connect()).await {
            Ok(Ok(())) => {}
            Ok(Err(e)) => return Err(format!("the host's pipe: {e}")),
            Err(_) => return Err("the host did not open its pipe".to_string()),
        }
        pipe_client_is_host(process.pid, client_pid(&server))?;
        let (reader, writer) = tokio::io::split(server);
        Ok(Started {
            reader,
            writer,
            process,
        })
    }
}

/// The process at the other end, `None` when Windows cannot tell.
fn client_pid(server: &NamedPipeServer) -> Option<u32> {
    use windows_sys::Win32::System::Pipes::GetNamedPipeClientProcessId;
    let mut pid = 0u32;
    // SAFETY: the pipe's handle is open while `server` lives, and the call
    // writes one u32.
    let ok = unsafe { GetNamedPipeClientProcessId(server.as_raw_handle().cast(), &mut pid) };
    (ok != 0).then_some(pid)
}
