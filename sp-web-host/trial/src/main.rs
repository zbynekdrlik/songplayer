//! `sp-web-trial`: runs the web page host off the program and measures it
//! (#415 phase 0). `--help` lists the commands.

use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Parser, Subcommand};

#[derive(Parser)]
#[command(
    version,
    about = "Trial of the off-screen web page host (songplayer#415)"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Download OBS's pinned CEF build, check it, unpack it; print its folder.
    Bundle {
        /// The CEF build goes to `<tools>/cef/<checksum>`.
        #[arg(long)]
        tools: PathBuf,
    },
    /// Put the host next to the CEF files; print the program to start.
    Assemble {
        #[arg(long)]
        cef: PathBuf,
        /// Our built `sp_web_host.dll`.
        #[arg(long)]
        dll: PathBuf,
    },
    /// Show one page off-screen and measure it.
    #[cfg(windows)]
    Run(windows_only::RunArgs),
    /// Check the host against the local test pages.
    #[cfg(windows)]
    Selftest {
        /// `sp-web-host.exe` in the CEF folder.
        #[arg(long)]
        host: PathBuf,
        #[arg(long)]
        out: PathBuf,
    },
}

fn main() -> ExitCode {
    let result = match Cli::parse().command {
        Command::Bundle { tools } => {
            sp_web_trial::bundle::ensure(&tools).map(|dir| println!("{}", dir.display()))
        }
        Command::Assemble { cef, dll } => {
            sp_web_trial::bundle::assemble(&cef, &dll).map(|exe| println!("{}", exe.display()))
        }
        #[cfg(windows)]
        Command::Run(args) => windows_only::run(&args),
        #[cfg(windows)]
        Command::Selftest { host, out } => std::path::absolute(&out)
            .map_err(|e| format!("{}: {e}", out.display()))
            .and_then(|out| sp_web_trial::selftest::run(&host, &out)),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(windows)]
mod windows_only {
    use std::path::{Path, PathBuf};

    use clap::Args;
    use sp_web_trial::config::{Clock, Gpu, Picture, TrialConfig, parse_size};
    use sp_web_trial::report::{End, REPORT, read_json};
    use sp_web_trial::run::Options;

    #[derive(Args)]
    pub struct RunArgs {
        /// `sp-web-host.exe` in the CEF folder.
        #[arg(long)]
        host: PathBuf,
        /// The page: http or https.
        #[arg(long)]
        url: String,
        #[arg(long, default_value = "1920x1080", value_parser = parse_size)]
        size: (u32, u32),
        #[arg(long, default_value_t = 60)]
        fps: u32,
        /// Seconds, from the end of the page's first load.
        #[arg(long, default_value_t = 60)]
        seconds: u32,
        /// `timer` (CEF's own) or `external` (ours).
        #[arg(long, default_value = "timer", value_parser = clock)]
        clock: Clock,
        /// `memory` or `texture` (a shared Direct3D 11 texture).
        #[arg(long, default_value = "texture", value_parser = picture)]
        picture: Picture,
        /// `auto`, `warp` or `off`.
        #[arg(long, default_value = "auto", value_parser = gpu)]
        gpu: Gpu,
        /// A JSON list of steps, e.g. `[{"at_ms":2000,"do":"click","x":9,"y":9}]`.
        #[arg(long)]
        script: Option<PathBuf>,
        #[arg(long)]
        out: PathBuf,
        /// The browser's profile (logins); default: `<out>/profile`.
        #[arg(long)]
        profile: Option<PathBuf>,
        /// Let the processes keep normal priority.
        #[arg(long)]
        normal_priority: bool,
        /// The most memory the whole tree may commit.
        #[arg(long, default_value_t = 4096)]
        memory_mb: usize,
    }

    /// One of a serde enum's lower-case names.
    fn named<T: serde::de::DeserializeOwned>(text: &str) -> Result<T, String> {
        serde_json::from_value(serde_json::Value::String(text.to_string()))
            .map_err(|e| e.to_string())
    }

    fn clock(text: &str) -> Result<Clock, String> {
        named(text)
    }

    fn picture(text: &str) -> Result<Picture, String> {
        named(text)
    }

    fn gpu(text: &str) -> Result<Gpu, String> {
        named(text)
    }

    fn absolute(path: &Path) -> Result<PathBuf, String> {
        std::path::absolute(path).map_err(|e| format!("{}: {e}", path.display()))
    }

    pub fn run(args: &RunArgs) -> Result<(), String> {
        let out = absolute(&args.out)?;
        let profile = match &args.profile {
            Some(p) => absolute(p)?,
            None => out.join("profile"),
        };
        let mut cfg = TrialConfig::new(&args.url, u64::from(args.seconds) * 1000, &out, &profile);
        (cfg.width, cfg.height) = args.size;
        cfg.fps = args.fps;
        cfg.clock = args.clock;
        cfg.picture = args.picture;
        cfg.gpu = args.gpu;
        if let Some(script) = &args.script {
            cfg.steps = read_json(script)?;
        }
        let report = sp_web_trial::run::run(
            &cfg,
            &Options {
                host: absolute(&args.host)?,
                below_normal: !args.normal_priority,
                memory_mb: args.memory_mb,
                kill: None,
            },
        )?;
        println!("{}", out.join(REPORT).display());
        match (&report.end, &report.host) {
            (End::Exited(0), Some(host)) if host.problems.is_empty() => Ok(()),
            (End::Exited(0), Some(host)) => Err(format!("problems: {}", host.problems.join("; "))),
            (end, _) => Err(format!("the host ended badly: {end:?}")),
        }
    }
}
