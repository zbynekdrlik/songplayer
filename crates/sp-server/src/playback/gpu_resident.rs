//! #279 P3a: GPU-resident decode in sp-server: each pipeline's producer
//! lease, and the process-wide table of the pipelines that decode on the
//! GPU. Design: #279 comments 6244390810 and 8142563232 (main session),
//! plan `docs/superpowers/plans/2026-10-16-gpu-video-path.md` §5.1-§5.3.
//!
//! - **The producer lease** ([`Lease`], [`PipelineGpu`]): one producer
//!   device and ring per pipeline (`sp_gpu::ProducerGpu`), made at the
//!   pipeline's first song, kept across its songs, let go
//!   [`PRODUCER_IDLE_RELEASE`] (10 min) after the pipeline went idle with no
//!   such open since (its idle fill's heartbeats measure it, so a long song
//!   never counts as idle), and when the pipeline ends (it lives in the
//!   pipeline's `PipelineOutput`). A producer whose ring died (its device
//!   was lost, or a slot's key abandoned) is dropped at the next open, which
//!   waits [`PRODUCER_REBUILD_BACKOFF`] (30 s) for a new producer (a failed
//!   build too); a song the card has no memory for lets the producer go
//!   ([`Leased::NoRoom`]). A song that gets no producer decodes in
//!   software; the song whose copy met the loss goes on in software by the
//!   reader's own fall back.
//! - **The table** ([`pipelines`]): per playlist, whether its pipeline
//!   decodes its song on the GPU (the decode producer reports each change of
//!   a frame's kind, [`note_song_path`]) and its producer's ring:
//!   `status.video_decode.pipelines` and the `/api/v1/ndi/health` rows'
//!   `gpu_decoded` (the Player's preview slot) read it.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use sp_decoder::DecodeMode;
use sp_gpu::probe::Vram;
use sp_gpu::{ProducerGpu, RingStats};
use tracing::{debug, info, warn};

/// A pipeline's producer is let go after this long idle (no song) with no
/// GPU-resident open.
pub const PRODUCER_IDLE_RELEASE: Duration = Duration::from_secs(600);

/// After a lost producer device or a failed build, no new producer before
/// this.
pub const PRODUCER_REBUILD_BACKOFF: Duration = Duration::from_secs(30);

/// What a 4K song takes of the card's memory, MiB: the whole ring (30 slots
/// of 11.9), and the surfaces of its decoder.
const SONG_VRAM_MB: u64 = 520;

/// What a pipeline's lease needs of its producer.
pub trait Producer: Send + Sync + 'static {
    /// Whether its ring is dead (its device was lost, or a slot's key
    /// abandoned). `ProducerGpu::ring_dead` also asks the device and kills
    /// the ring when it was removed.
    fn lost(&self) -> bool;
    /// Its ring's counters.
    fn ring(&self) -> RingStats;
    /// The card's memory now, when Windows says it.
    fn vram(&self) -> Option<Vram>;
}

impl Producer for ProducerGpu {
    /// Glue: `ProducerGpu`'s own (no producer exists off Windows).
    #[cfg_attr(test, mutants::skip)]
    fn lost(&self) -> bool {
        self.ring_dead()
    }

    /// Glue, as `lost`.
    #[cfg_attr(test, mutants::skip)]
    fn ring(&self) -> RingStats {
        self.stats()
    }

    /// Glue, as `lost`.
    #[cfg_attr(test, mutants::skip)]
    fn vram(&self) -> Option<Vram> {
        ProducerGpu::vram(self)
    }
}

/// What a song's open got of its pipeline's lease.
#[derive(Debug)]
pub enum Leased<T> {
    /// The producer kept from an earlier song.
    Kept(Arc<T>),
    /// A producer made now.
    Made(Arc<T>),
    /// No producer: the backoff after a lost device or a failed build runs.
    Waiting { retry_in: Duration },
    /// The producer's device was lost: dropped; a new one after the
    /// backoff.
    Lost,
    /// The build failed (why); tried again after the backoff.
    Failed(String),
    /// The card has no memory left for the song: the producer is let go,
    /// and the next open asks again.
    NoRoom(Vram),
}

impl<T> Leased<T> {
    /// The producer the song decodes on, if it got one.
    pub fn producer(&self) -> Option<&Arc<T>> {
        match self {
            Leased::Kept(producer) | Leased::Made(producer) => Some(producer),
            Leased::Waiting { .. } | Leased::Lost | Leased::Failed(_) | Leased::NoRoom(_) => None,
        }
    }
}

/// A pipeline's producer: held across its songs, let go when idle, made
/// again after a backoff when its device was lost or its build failed.
#[derive(Debug)]
pub struct Lease<T> {
    held: Option<Arc<T>>,
    /// When the pipeline was first seen idle since the held producer's last
    /// open ([`Lease::release_idle`]); an open clears it.
    idle_since: Option<Instant>,
    /// No build before this.
    retry_at: Option<Instant>,
}

impl<T> Default for Lease<T> {
    fn default() -> Self {
        Self {
            held: None,
            idle_since: None,
            retry_at: None,
        }
    }
}

impl<T: Producer> Lease<T> {
    /// The producer for a song's open at `now`: the held one while it lives.
    /// A dead one is dropped (`Lost`, the backoff starts). With none held,
    /// `make` builds one unless the backoff runs (`Waiting`); a failed build
    /// starts the backoff (`Failed`).
    pub fn take(&mut self, now: Instant, make: impl FnOnce() -> Result<T, String>) -> Leased<T> {
        if let Some(held) = &self.held {
            if held.lost() {
                self.held = None;
                self.retry_at = Some(now + PRODUCER_REBUILD_BACKOFF);
                return Leased::Lost;
            }
            self.idle_since = None;
            return Leased::Kept(Arc::clone(held));
        }
        if let Some(at) = self.retry_at
            && now < at
        {
            return Leased::Waiting {
                retry_in: at.saturating_duration_since(now),
            };
        }
        match make() {
            Ok(producer) => {
                let producer = Arc::new(producer);
                self.held = Some(Arc::clone(&producer));
                self.idle_since = None;
                self.retry_at = None;
                Leased::Made(producer)
            }
            Err(why) => {
                self.retry_at = Some(now + PRODUCER_REBUILD_BACKOFF);
                Leased::Failed(why)
            }
        }
    }

    /// The pipeline is idle at `now` (its idle fill asks at each
    /// heartbeat): the first such call since the held producer's last open
    /// starts the idle time, and the producer is let go once
    /// [`PRODUCER_IDLE_RELEASE`] passed since; whether it was. A song never
    /// calls it, so a song longer than 10 min keeps its producer for the
    /// next one.
    pub fn release_idle(&mut self, now: Instant) -> bool {
        if self.held.is_none() {
            return false;
        }
        let since = *self.idle_since.get_or_insert(now);
        if now.saturating_duration_since(since) >= PRODUCER_IDLE_RELEASE {
            self.held = None;
            self.idle_since = None;
            return true;
        }
        false
    }

    /// Let go of the held producer now. No backoff follows: the next song's
    /// open makes one at once.
    fn release(&mut self) {
        self.idle_since = None;
        self.held = None;
    }

    /// The producer held now.
    pub fn held(&self) -> Option<&Arc<T>> {
        self.held.as_ref()
    }
}

/// The card's memory, when a song on `producer` does not fit there. What its
/// ring holds from the songs before is in use already.
fn no_room<T: Producer>(producer: &T) -> Option<Vram> {
    let has = producer.ring().vram_bytes / (1024 * 1024);
    let vram = producer.vram()?;
    (!vram.has_room(SONG_VRAM_MB.saturating_sub(has))).then_some(vram)
}

/// The producer for playlist `playlist_id`'s song that opens at `now`:
/// [`Lease::take`], unless the card has no memory left for the song
/// (`NoRoom`: counted, the producer let go). The held producer is written
/// into `table`'s row.
pub fn take_for_open<T: Producer>(
    lease: &mut Lease<T>,
    table: &Pipelines,
    playlist_id: i64,
    now: Instant,
    make: impl FnOnce() -> Result<T, String>,
) -> Leased<T> {
    let mut leased = lease.take(now, make);
    if let Some(vram) = leased.producer().and_then(|producer| no_room(&**producer)) {
        lease.release();
        table.vram_refusals.fetch_add(1, Ordering::Relaxed);
        leased = Leased::NoRoom(vram);
    }
    table.set_producer(playlist_id, lease.held());
    leased
}

/// Playlist `playlist_id`'s pipeline is idle at `now` (review round 7):
/// [`Lease::release_idle`], and a producer let go leaves its row in
/// `table`; whether it was let go.
pub fn release_when_idle<T: Producer>(
    lease: &mut Lease<T>,
    table: &Pipelines,
    playlist_id: i64,
    now: Instant,
) -> bool {
    if !lease.release_idle(now) {
        return false;
    }
    table.set_producer::<T>(playlist_id, None);
    true
}

/// A pipeline's GPU-resident side: its lease, and its row in the table
/// (forgotten when the pipeline ends: this lives in its `PipelineOutput`).
#[derive(Debug)]
pub struct PipelineGpu {
    playlist_id: i64,
    lease: Lease<ProducerGpu>,
}

impl PipelineGpu {
    /// Playlist `playlist_id`'s, with no producer yet.
    pub fn new(playlist_id: i64) -> Self {
        Self {
            playlist_id,
            lease: Lease::default(),
        }
    }

    /// The mode the pipeline's next song opens in: GPU-resident on the
    /// lease's producer, else software. Glue: the production producer
    /// (`ProducerGpu::new`, which cannot be built off Windows) over
    /// [`song_mode_with`](Self::song_mode_with).
    #[cfg_attr(test, mutants::skip)]
    pub fn song_mode(&mut self) -> DecodeMode {
        self.song_mode_with(Instant::now(), || {
            ProducerGpu::new().map_err(|e| e.to_string())
        })
    }

    /// [`song_mode`](Self::song_mode) at `now`, the producer made by `make`.
    pub fn song_mode_with(
        &mut self,
        now: Instant,
        make: impl FnOnce() -> Result<ProducerGpu, String>,
    ) -> DecodeMode {
        let leased = take_for_open(&mut self.lease, pipelines(), self.playlist_id, now, make);
        log_leased(self.playlist_id, &leased);
        match leased.producer() {
            Some(producer) => DecodeMode::GpuResident(Arc::clone(producer)),
            None => DecodeMode::Software,
        }
    }

    /// The pipeline is idle at `now`: let go of the producer once it was
    /// idle long enough ([`release_when_idle`]); the idle fill asks at its
    /// heartbeats. Glue: off Windows no `ProducerGpu` can be made, so no
    /// Linux test can hold one here; the decision and the row are
    /// [`release_when_idle`]'s, tested over a fake producer.
    #[cfg_attr(test, mutants::skip)]
    pub fn release_idle(&mut self, now: Instant) {
        if release_when_idle(&mut self.lease, pipelines(), self.playlist_id, now) {
            info!(
                playlist_id = self.playlist_id,
                "gpu resident: the producer device let go - no GPU-resident song for 10 min \
                 (#279 P3a)"
            );
        }
    }
}

impl Drop for PipelineGpu {
    fn drop(&mut self) {
        pipelines().forget(self.playlist_id);
    }
}

/// Log what a song's open got of its lease. Glue: the decision is
/// [`Lease::take`]'s.
#[cfg_attr(test, mutants::skip)]
fn log_leased<T: std::fmt::Debug>(playlist_id: i64, leased: &Leased<T>) {
    match leased {
        Leased::Kept(_) => {}
        Leased::Made(producer) => info!(
            playlist_id,
            producer = ?producer,
            "gpu resident: the pipeline's producer device made (#279 P3a)"
        ),
        Leased::Waiting { retry_in } => debug!(
            playlist_id,
            retry_in_s = retry_in.as_secs(),
            "gpu resident: no producer device yet - this song decodes in software"
        ),
        Leased::Lost => warn!(
            playlist_id,
            "gpu resident: the producer device was lost - this song decodes in software, a \
             new device in 30 s (#279 P3a)"
        ),
        Leased::Failed(why) => warn!(
            playlist_id,
            %why,
            "gpu resident: the producer device could not be made - this song decodes in \
             software, tried again in 30 s (#279 P3a)"
        ),
        Leased::NoRoom(vram) => warn!(
            playlist_id,
            budget_mb = vram.budget_mb,
            used_mb = vram.used_mb,
            "gpu resident: the card has no memory left for this song - it decodes in \
             software (#279 P4)"
        ),
    }
}

/// A ring's counters on `status.video_decode.pipelines[].ring`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RingStatus {
    /// Slots that hold a texture.
    pub slots: usize,
    /// Slots a frame refers to.
    pub in_use: usize,
    /// Copies that found every slot in use and waited.
    pub waits: u64,
    /// Copies that waited the whole bound and failed.
    pub full: u64,
    /// The ring is dead (its pipeline's songs decode in software).
    pub dead: bool,
    /// The last copies' p99, µs.
    pub copy_us_p99: Option<u64>,
    /// The slots' VRAM, MB (10^6 bytes, rounded).
    pub vram_mb: u64,
}

impl RingStatus {
    /// The status of `stats`.
    pub fn of(stats: RingStats) -> Self {
        Self {
            slots: stats.slots,
            in_use: stats.in_use,
            waits: stats.waits,
            full: stats.full,
            dead: stats.dead,
            copy_us_p99: stats.copy_us_p99,
            vram_mb: (stats.vram_bytes + 500_000) / 1_000_000,
        }
    }
}

/// One pipeline on `status.video_decode.pipelines`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PipelineDecode {
    pub playlist_id: i64,
    /// Its song's last decoded picture lay on the GPU.
    pub gpu_decoding: bool,
    /// Its producer's ring, while it holds one.
    pub ring: Option<RingStatus>,
}

/// A pipeline's row in the table.
#[derive(Default)]
struct Row {
    gpu_decoding: bool,
    producer: Option<Weak<dyn Producer>>,
}

/// Playlist `playlist_id`'s song ended: its pictures lie nowhere. Called
/// after its decode producer was joined, so no late frame of it writes the
/// row after this.
pub fn song_ended(playlist_id: i64) {
    pipelines().set_gpu_decoding(playlist_id, false);
}

/// The pipelines that decode on the GPU or hold a producer, by playlist.
pub struct Pipelines {
    rows: Mutex<BTreeMap<i64, Row>>,
    /// Songs the card had no memory for ([`Leased::NoRoom`]).
    vram_refusals: AtomicU64,
}

static PIPELINES: Pipelines = Pipelines::empty();

/// The process's table.
pub fn pipelines() -> &'static Pipelines {
    &PIPELINES
}

impl Pipelines {
    /// An empty table (the process's [`pipelines`]; a test's own). Not
    /// `new`: a `Default` nobody calls would be dead weight.
    pub const fn empty() -> Self {
        Self {
            rows: Mutex::new(BTreeMap::new()),
            vram_refusals: AtomicU64::new(0),
        }
    }

    pub fn vram_refusals(&self) -> u64 {
        self.vram_refusals.load(Ordering::Relaxed)
    }

    fn rows(&self) -> MutexGuard<'_, BTreeMap<i64, Row>> {
        self.rows.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Playlist `playlist_id`'s song now decodes on the GPU (`true`) or not.
    pub fn set_gpu_decoding(&self, playlist_id: i64, gpu: bool) {
        self.rows().entry(playlist_id).or_default().gpu_decoding = gpu;
    }

    /// Playlist `playlist_id`'s producer is `producer` now (`None`: none).
    pub fn set_producer<T: Producer>(&self, playlist_id: i64, producer: Option<&Arc<T>>) {
        let weak = producer.map(|p| {
            let shared: Arc<dyn Producer> = Arc::clone(p) as Arc<dyn Producer>;
            Arc::downgrade(&shared)
        });
        self.rows().entry(playlist_id).or_default().producer = weak;
    }

    /// Playlist `playlist_id`'s pipeline ended.
    pub fn forget(&self, playlist_id: i64) {
        self.rows().remove(&playlist_id);
    }

    /// Whether playlist `playlist_id`'s song decodes on the GPU.
    pub fn gpu_decoding(&self, playlist_id: i64) -> bool {
        self.rows()
            .get(&playlist_id)
            .is_some_and(|row| row.gpu_decoding)
    }

    /// Every pipeline that decodes on the GPU or holds a live producer, by
    /// playlist id, with its ring's counters (read after the table's lock).
    pub fn status(&self) -> Vec<PipelineDecode> {
        let rows: Vec<_> = self
            .rows()
            .iter()
            .map(|(&id, row)| {
                let live = row.producer.as_ref().and_then(Weak::upgrade);
                (id, row.gpu_decoding, live)
            })
            .collect();
        rows.into_iter()
            .filter(|(_, gpu, live)| *gpu || live.is_some())
            .map(|(playlist_id, gpu_decoding, live)| PipelineDecode {
                playlist_id,
                gpu_decoding,
                ring: live.map(|p| RingStatus::of(p.ring())),
            })
            .collect()
    }
}

/// The decode producer's report of a song's frame kind (#279 P3a,
/// `DecodeProducer::take_kind_change`): its first picture's (`first`), or a
/// change of it mid-song (a fall back to software). Writes the table and
/// logs one INFO per song (the path, the codec, the size, the ring), a WARN
/// for a change mid-song.
pub fn note_song_path(
    playlist_id: i64,
    gpu: bool,
    first: bool,
    codec: Option<&str>,
    (width, height): (u32, u32),
    ring: Option<RingStats>,
) {
    pipelines().set_gpu_decoding(playlist_id, gpu);
    // `ram`: the pictures lie in CPU memory (decoded in software).
    let path = if gpu { "gpu_resident" } else { "ram" };
    if first {
        info!(
            playlist_id,
            path,
            codec = codec.unwrap_or("?"),
            width,
            height,
            ring = ?ring,
            "paced producer: the song's pictures (#279 P3a: gpu_resident = they stay on the GPU)"
        );
    } else {
        warn!(
            playlist_id,
            path,
            codec = codec.unwrap_or("?"),
            ring = ?ring,
            "paced producer: the song's pictures changed kind mid-song (a fall back to \
             software)"
        );
    }
}

#[cfg(test)]
#[path = "gpu_resident_tests.rs"]
mod tests;
