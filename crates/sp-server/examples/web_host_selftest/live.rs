//! A page on the program: the producer that feeds a presentation's pipeline,
//! emptied as the program empties it.

use std::sync::Arc;
use std::time::{Duration, Instant};

use sp_core::presentation_trim::{Part, Trim};
use sp_server::playback::pacer_queue::SharedQueue;
use sp_server::playback::page_pictures::Pictures;
use sp_server::playback::page_producer::{
    FIRST_WAIT, PAGE_QUEUE_BOUND, PageInput, PageProducer, run,
};
use sp_server::playback::picture::Picture;
use sp_server::playback::playlist_fx::FxRegister;
use sp_server::playback::preview::PreviewTap;
use sp_server::playback::preview::preview_stream::{DecodeTaps, StreamTap};
use sp_server::presentation::convert::STILL_MS;
use sp_server::web_host::feed::Feed;
use sp_server::web_host::picture::Reader;

/// One slot of the program: its light (16 to 235), and its loudest sample.
#[derive(Debug, Clone, Copy)]
pub struct Slot {
    pub light: u8,
    pub peak: f32,
    /// How many pictures the page had painted when the slot was taken.
    pub painted: u64,
}

/// Play `feed` for `slots` slots of 1/30 s. Blocking. The slots, and how many
/// found nothing ready.
pub fn play(feed: Arc<Feed>, slots: u32) -> Result<(Vec<Slot>, u32), String> {
    let queue = Arc::new(SharedQueue::new(PAGE_QUEUE_BOUND));
    let (open_tx, open_rx) = crossbeam_channel::bounded(1);
    let page = PageInput {
        feed: feed.clone(),
        start_ms: 0,
        part: Part {
            trim: Trim {
                start_ms: None,
                end_ms: Some(STILL_MS),
            },
            still: true,
            item: Some(1),
            ..Part::default()
        },
        from_black_ms: 0,
        kept: None,
    };
    let taps = DecodeTaps {
        preview: PreviewTap::new(Default::default(), "selftest".into()),
        stream: StreamTap::new("selftest".into(), 0),
    };
    let producer = {
        let queue = queue.clone();
        std::thread::spawn(move || {
            let slot = FxRegister::default().slot(1);
            let pictures = Pictures::of(page.feed.clone(), page.part.place, Reader::default);
            let page = PageProducer::new(page, pictures, slot, taps);
            run(page, &queue, &open_tx, FIRST_WAIT, |_| {});
        })
    };
    let opened = open_rx.recv_timeout(Duration::from_secs(5));
    opened.map_err(|e| format!("the page did not open: {e}"))??;
    while !queue.is_primed() {
        std::thread::sleep(Duration::from_millis(5));
    }
    let start = Instant::now();
    let mut seen = Vec::new();
    let mut late = 0;
    for n in 0..slots {
        let at = start + Duration::from_secs(1) * n / 30;
        std::thread::sleep(at.saturating_duration_since(Instant::now()));
        let Some((frame, ..)) = queue.consumer_pop() else {
            late += 1;
            continue;
        };
        let Picture::Cpu(nv12) = &frame.video else {
            return Err("a picture on the graphics card".into());
        };
        let samples = frame.audio.iter().flat_map(|a| &a.data);
        seen.push(Slot {
            light: nv12[nv12.len() / 3],
            painted: feed.counts().pictures,
            peak: samples.fold(0.0f32, |max, s| max.max(s.abs())),
        });
    }
    queue.stop();
    producer.join().map_err(|_| "the producer panicked")?;
    Ok((seen, late))
}
