//! The run on the real NDI runtime. The decisions are pure ([`step`], and the
//! modules it uses); the rest calls the SDK and Windows, and runs on the box.

use std::fs::File;
use std::io::{BufWriter, Write as _};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use sp_ndi::receive::{FRAME_FORMAT_TYPE_INTERLEAVED, FRAME_FORMAT_TYPE_PROGRESSIVE};
use sp_ndi::{Captured, NdiCapture, NdiLib, NdiRuntime, RawVideo};

use crate::args::Args;
use crate::report::{Receiver, Report};
use crate::take::Take;
use crate::worker::{QUEUED_PICTURES, Worker};
use crate::{mkv, net, picture};

/// Both sides must flow this soon after the connect.
pub const FLOW_WITHIN: Duration = Duration::from_secs(15);
/// The take must be whole this long after its own length: the second thrown
/// away at its start, and room for a late end. Past it, what is missing is
/// counted as missing.
pub const GRACE: Duration = Duration::from_secs(6);
/// How often the process's own endpoints are read.
const ENDPOINTS_EVERY: Duration = Duration::from_secs(1);
const CAPTURE_WAIT_MS: u32 = 100;

/// What the run does next.
#[derive(Debug, PartialEq, Eq)]
pub enum Step {
    Go,
    /// Place what came.
    Finish,
    Fail(String),
}

/// `elapsed` since the connect; `flowing` since both sides came, `None`
/// before; `seen` = a picture came, a sound block came.
pub fn step(
    elapsed: Duration,
    flowing: Option<Duration>,
    seen: (bool, bool),
    connected: bool,
    complete: bool,
    seconds: u32,
) -> Step {
    if complete {
        return Step::Finish;
    }
    match flowing {
        Some(since) if since >= Duration::from_secs(seconds.into()) + GRACE => Step::Finish,
        Some(_) => Step::Go,
        None if elapsed < FLOW_WITHIN => Step::Go,
        None => {
            let what = match seen {
                _ if !connected => "the source did not connect",
                (false, false) => "connected, but neither picture nor sound came",
                (false, true) => "connected, but no picture came",
                _ => "connected, but no sound came",
            };
            Step::Fail(format!("{what} within {} s", FLOW_WITHIN.as_secs()))
        }
    }
}

/// The picture `raw` as the take keeps it.
pub fn small(raw: &RawVideo<'_>) -> Result<Vec<u8>, String> {
    if raw.uyvy.is_empty() {
        return Err(format!("the picture format {:#010x}", raw.four_cc));
    }
    // Both are whole frames; any other value is a single field.
    if ![FRAME_FORMAT_TYPE_PROGRESSIVE, FRAME_FORMAT_TYPE_INTERLEAVED].contains(&raw.format_type) {
        return Err(format!("a single field (type {})", raw.format_type));
    }
    let side = |n: i32| usize::try_from(n).unwrap_or(0);
    picture::downscale(
        raw.uyvy,
        side(raw.stride),
        side(raw.width),
        side(raw.height),
    )
}

/// UTC now, 100 ns since the Unix epoch: the unit of the stamps.
#[cfg_attr(test, mutants::skip)] // a clock read
fn utc_100ns() -> i64 {
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    now.map_or(0, |d| (d.as_nanos() / 100) as i64)
}

/// A picture on its way to the downscale: a copy of its plane.
struct Job {
    head: RawVideo<'static>,
    arrived: i64,
    plane: Vec<u8>,
}

/// A picture back from it, and its plane's buffer for the next one.
struct Done {
    stamp: i64,
    arrived: i64,
    small: Result<Vec<u8>, String>,
    plane: Vec<u8>,
}

fn downscale(job: Job) -> Done {
    let raw = RawVideo {
        uyvy: &job.plane,
        ..job.head
    };
    Done {
        stamp: raw.timecode,
        arrived: job.arrived,
        small: small(&raw),
        plane: job.plane,
    }
}

/// This process never competes with the app it measures.
#[cfg(windows)]
#[cfg_attr(test, mutants::skip)] // Windows only
pub fn below_normal() -> Result<(), String> {
    use windows::Win32::System::Threading::{
        BELOW_NORMAL_PRIORITY_CLASS, GetCurrentProcess, SetPriorityClass,
    };
    // SAFETY: the pseudo handle of this process is always valid.
    unsafe { SetPriorityClass(GetCurrentProcess(), BELOW_NORMAL_PRIORITY_CLASS) }
        .map_err(|e| format!("setting BELOW_NORMAL priority: {e}"))
}

#[cfg(not(windows))]
#[cfg_attr(test, mutants::skip)] // nothing to set on the Linux dev box
pub fn below_normal() -> Result<(), String> {
    Ok(())
}

/// End the process at `max`, also when an SDK call hangs: its own thread
/// prints the named failure and exits.
#[cfg_attr(test, mutants::skip)] // ends the process
pub fn bound(args: &Args) {
    let max = Duration::from_secs(args.max_seconds.into());
    let report = Report::new(&args.source, &args.url, args.seconds).failed(format!(
        "the recorder did not end within {} s",
        args.max_seconds
    ));
    std::thread::spawn(move || {
        std::thread::sleep(max);
        println!("{}", report.json());
        let _ = std::io::stdout().flush();
        std::process::exit(report.exit_code().into());
    });
}

/// Record one take and write its file.
#[cfg_attr(test, mutants::skip)] // needs an NDI runtime and a source
pub fn run(args: &Args) -> Report {
    let mut report = Report::new(&args.source, &args.url, args.seconds);
    match record(args, &mut report) {
        Ok(take) => {
            let placed = match take.place() {
                Ok(placed) => placed,
                Err(e) => return report.failed(e),
            };
            let written = File::create(&args.out)
                .and_then(|file| mkv::write(&mut BufWriter::new(file), &placed));
            match written {
                Ok(()) => report.placed(&placed),
                Err(e) => report.failed(format!("writing {}: {e}", args.out.display())),
            }
        }
        Err(e) => report.failed(e),
    }
}

#[cfg_attr(test, mutants::skip)] // needs an NDI runtime and a source
fn endpoints_clear(args: &Args, report: &mut Report) -> Result<(), String> {
    let Some(subnet) = args.off_subnet else {
        return Ok(());
    };
    report.endpoint_reads += 1;
    match net::in_subnet(&net::own_endpoints()?, subnet) {
        Some(hit) => Err(hit),
        None => Ok(()),
    }
}

#[cfg_attr(test, mutants::skip)] // needs an NDI runtime and a source
fn record(args: &Args, report: &mut Report) -> Result<Take, String> {
    below_normal()?;
    net::check_url(&args.url, args.off_subnet)?;
    report.off_subnet = args.off_subnet.map(|s| s.to_string());

    // The same start as SongPlayer's `ndi-runtime`: this PC's NDI
    // configuration applies here as it does there.
    let lib = NdiLib::open().map_err(|e| format!("opening the NDI runtime: {e}"))?;
    let runtime = NdiRuntime::start(Arc::new(lib)).map_err(|e| format!("starting NDI: {e}"))?;
    let mut receiver = NdiCapture::connect(runtime, &args.source, &args.url, "SongPlayer A/V gate")
        .map_err(|e| format!("connecting to {} at {}: {e}", args.source, args.url))?;

    let worker = Worker::start(QUEUED_PICTURES, downscale)
        .map_err(|e| format!("starting the downscale thread: {e}"))?;
    let mut spare: Vec<Vec<u8>> = Vec::new();

    let started = Instant::now();
    // The arrivals run on the monotonic clock: a step of the PC's clock must
    // show in the stamps against them (`clock`).
    let started_utc = utc_100ns();
    let now = || started_utc + (started.elapsed().as_nanos() / 100) as i64;
    let mut flowing: Option<Instant> = None;
    let mut read_at: Option<Instant> = None;
    let mut take = Take::new(args.seconds);
    // What the receiver had dropped when both sides began to flow.
    let mut before = (0, 0);
    loop {
        if read_at.is_none_or(|at| at.elapsed() >= ENDPOINTS_EVERY) {
            read_at = Some(Instant::now());
            endpoints_clear(args, report)?;
        }
        let queued = receiver.next(CAPTURE_WAIT_MS, |frame| match frame {
            Captured::Video(raw) => {
                let mut plane = spare.pop().unwrap_or_default();
                plane.clear();
                plane.extend_from_slice(raw.uyvy);
                worker.push(Job {
                    head: raw.head(),
                    arrived: now(),
                    plane,
                })
            }
            Captured::Audio(raw) => take
                .sound(raw.timecode, now(), raw.sample_rate, &raw.planes)
                .map(|()| true),
            Captured::Refused(why) => Err(why),
            Captured::Nothing => Ok(true),
            Captured::Lost => Err("the NDI connection was lost".to_string()),
        })?;
        for done in worker.done() {
            take.picture(done.stamp, done.arrived, done.small?)?;
            spare.push(done.plane);
        }
        let (total, dropped) = receiver.performance();
        if flowing.is_none() {
            before = (dropped.video_frames, dropped.audio_frames);
            if take.seen() == (true, true) {
                flowing = Some(Instant::now());
            }
        } else if !queued {
            report.receiver.queue_dropped += 1;
        }
        report.receiver = Receiver {
            video_frames: total.video_frames,
            audio_frames: total.audio_frames,
            video_dropped: dropped.video_frames - before.0,
            audio_dropped: dropped.audio_frames - before.1,
            ..report.receiver
        };
        match step(
            started.elapsed(),
            flowing.map(|at| at.elapsed()),
            take.seen(),
            receiver.connected(),
            take.complete(),
            args.seconds,
        ) {
            Step::Go => {}
            Step::Finish => break,
            Step::Fail(reason) => return Err(reason),
        }
    }
    // Once more after the last frame, with the receiver still open.
    endpoints_clear(args, report)?;
    for done in worker.finish()? {
        take.picture(done.stamp, done.arrived, done.small?)?;
    }
    Ok(take)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::picture::{HEIGHT, WIDTH};
    use sp_ndi::receive::FOURCC_UYVY;

    const S: fn(u64) -> Duration = Duration::from_secs;

    #[test]
    fn a_whole_take_ends_the_run() {
        assert_eq!(
            step(S(22), Some(S(21)), (true, true), true, true, 20),
            Step::Finish
        );
        assert_eq!(
            step(S(22), Some(S(21)), (true, true), true, false, 20),
            Step::Go
        );
    }

    #[test]
    fn a_take_that_stays_incomplete_is_placed_as_it_is() {
        // 20 s, and the 6 s of grace.
        assert_eq!(
            step(S(60), Some(S(25)), (true, true), false, false, 20),
            Step::Go
        );
        assert_eq!(
            step(S(60), Some(S(26)), (true, true), false, false, 20),
            Step::Finish
        );
    }

    #[test]
    fn a_side_that_does_not_flow_is_named() {
        let at = |elapsed, seen, connected| step(elapsed, None, seen, connected, false, 20);
        assert_eq!(at(S(14), (false, false), false), Step::Go);
        for (seen, connected, reason) in [
            ((false, false), false, "the source did not connect"),
            (
                (false, false),
                true,
                "connected, but neither picture nor sound came",
            ),
            ((false, true), true, "connected, but no picture came"),
            ((true, false), true, "connected, but no sound came"),
        ] {
            assert_eq!(
                at(S(15), seen, connected),
                Step::Fail(format!("{reason} within 15 s"))
            );
        }
    }

    fn raw(uyvy: &[u8]) -> RawVideo<'_> {
        RawVideo {
            width: WIDTH as i32,
            height: HEIGHT as i32,
            four_cc: FOURCC_UYVY,
            format_type: 1,
            stride: WIDTH as i32 * 2,
            timecode: 0,
            uyvy,
        }
    }

    #[test]
    fn the_worker_s_downscale_keeps_stamp_arrival_and_buffer() {
        let head = RawVideo {
            timecode: 77,
            ..raw(&[])
        };
        let done = downscale(Job {
            head: head.head(),
            arrived: 99,
            plane: vec![90; WIDTH * HEIGHT * 2],
        });
        assert_eq!((done.stamp, done.arrived), (77, 99));
        assert_eq!(done.small.unwrap(), vec![90; WIDTH * HEIGHT]);
        assert_eq!(done.plane.len(), WIDTH * HEIGHT * 2);
    }

    #[test]
    fn only_a_whole_uyvy_frame_is_kept() {
        let data = vec![90; WIDTH * HEIGHT * 2];
        assert_eq!(small(&raw(&data)).unwrap(), vec![90; WIDTH * HEIGHT]);
        let mut frame = raw(&data);
        frame.format_type = 0;
        assert!(small(&frame).is_ok(), "interleaved, both fields");
        frame.format_type = 2;
        assert_eq!(small(&frame).unwrap_err(), "a single field (type 2)");
        let mut nv12 = raw(&[]);
        nv12.four_cc = 0x3231_564E;
        assert_eq!(small(&nv12).unwrap_err(), "the picture format 0x3231564e");
        let mut upside_down = raw(&data);
        upside_down.stride = -1;
        assert!(small(&upside_down).unwrap_err().contains("stride of 0"));
    }
}
