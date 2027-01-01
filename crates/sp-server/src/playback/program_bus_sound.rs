//! #450: the program's picture and its sound are chosen apart. A child of
//! `program_bus.rs` (1000-line cap).
//!
//! The bus runs TWO [`ProgramCore`]s behind its one lock: the picture's,
//! whose boundaries the `SP-program` sender serves, and the sound's, whose
//! boundaries' audio the `program-audio` thread takes (`program_bus_audio.rs`).
//! Every offered pair is split: its picture goes to the first, its audio to
//! the second, with the same stamps. Every touch, release and transition
//! setting goes to both, so a sound switch waits, fades, fills and counts
//! its losses by the picture's own rules, and with both on one source both
//! decide the same.
//!
//! What is on air is [`OnAir`]: the picture's source and, while the sound is
//! HELD, the sound's own. With none held the sound follows the picture.
//!
//! The sound core exists only with the audio side on
//! ([`ProgramBus::with_audio_ahead`], production). Off, the audio stays in
//! the picture's job, as it always did.

use std::sync::OnceLock;

use super::{BusState, Hold, OfferOutcome, ProgramBus, ProgramCore, ProgramStatus};
use crate::playback::fleet_shift;
use crate::playback::frame_buf::SharedFrame;
use crate::playback::picture::Picture;
use crate::playback::program_on_air::OnAir;
use crate::playback::program_transition::TransitionSpec;
use crate::playback::submit_handoff::SubmitJob;

/// What a switch changes: the picture (with the scene it is cut for), and
/// the sound held after it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Change {
    /// The source the picture is cut to; `None` = the picture stays.
    pub picture: Option<(i64, Option<String>)>,
    /// The source of the sound held from now on; `None` = the sound follows
    /// the picture.
    pub sound: Option<i64>,
}

/// `job`'s audio as a pair of its own for the sound core; `job` keeps the
/// picture. The pair holds no picture, so a pipeline's ring slot is never
/// kept for the sound's sake.
fn split_sound(job: &mut SubmitJob) -> SubmitJob {
    static NO_PICTURE: OnceLock<SharedFrame> = OnceLock::new();
    let none = NO_PICTURE.get_or_init(|| SharedFrame::new(Vec::new()));
    SubmitJob {
        width: 0,
        height: 0,
        stride: 0,
        video: Picture::Cpu(none.clone()),
        audio: std::mem::take(&mut job.audio),
        blend: None,
        ..*job
    }
}

impl ProgramCore {
    /// The picture core beside a sound core: it knows how far the sources
    /// commit ahead (where a cut lands) and queues no audio.
    pub(super) fn with_lead(mut self, lead_slots: i64) -> Self {
        self.ahead.set_lead(lead_slots);
        self
    }

    /// The sound core's boundaries carry no picture: nobody takes them.
    fn drop_pictures(&mut self) {
        while self.take_queued().is_some() {}
    }
}

impl BusState {
    /// Both cores, the picture's first.
    fn cores(&mut self) -> impl Iterator<Item = &mut ProgramCore> {
        std::iter::once(&mut self.core).chain(self.sound.as_mut())
    }

    /// The state as the API shows it, `on_air` being what is published: the
    /// picture core's, with the losses of the sound's.
    fn status(&self, on_air: &OnAir) -> ProgramStatus {
        let mut status = self.core.status();
        status.sound_source = on_air.sound_source();
        status.sound_held = on_air.sound.is_some();
        if let Some(sound) = &self.sound {
            let sound = sound.status().health;
            status.health.filled_owned = sound.filled_owned;
            status.health.resyncs_owned = sound.resyncs_owned;
            status.health.audio.coalesced = sound.audio.coalesced;
        }
        status
    }
}

impl ProgramBus {
    /// The audio side on (`program_bus_audio.rs`), the sources committing
    /// `lead_slots` ahead: from here on the sound has its own core.
    pub fn with_audio_ahead(mut self, lead_slots: i64) -> Self {
        let st = self.state.get_mut().unwrap_or_else(|p| p.into_inner());
        st.core = std::mem::take(&mut st.core).with_lead(lead_slots);
        st.sound = Some(ProgramCore::new().with_audio_ahead(lead_slots));
        self
    }

    /// See [`ProgramCore::set_transition`].
    pub fn set_transition(&self, spec: TransitionSpec) -> bool {
        let mut st = self.lock();
        let mut changed = false;
        for core in st.cores() {
            changed |= core.set_transition(spec);
        }
        changed
    }

    /// See [`ProgramCore::hold_for`]: the later end of the picture's fade
    /// and the sound's.
    pub fn hold_for(&self, pid: i64) -> Option<Hold> {
        self.lock()
            .cores()
            .filter_map(|core| core.hold_for(pid))
            .max_by_key(|Hold::Until(end)| *end)
    }

    /// See [`ProgramCore::is_candidate`], for the picture or the sound.
    pub fn is_candidate(&self, pid: i64) -> bool {
        self.lock().cores().any(|core| core.is_candidate(pid))
    }

    /// See [`ProgramCore::touch`], for the picture or the sound.
    pub fn touch(&self, pid: i64, stamp_100ns: i64) -> bool {
        let mut st = self.lock();
        let mut on = false;
        for core in st.cores() {
            on |= core.touch(pid, stamp_100ns);
        }
        on
    }

    /// See [`ProgramCore::offer`]. The outcome is the picture's; for a
    /// source the program shows no picture of, the sound's.
    pub fn offer(&self, pid: i64, mut job: SubmitJob) -> OfferOutcome {
        let mut st = self.lock();
        let heard = st.sound.as_mut().map(|sound| {
            let outcome = sound.offer(pid, split_sound(&mut job));
            sound.drop_pictures();
            outcome
        });
        let shown = st.core.offer(pid, job);
        drop(st);
        self.notify(); // the waiters re-check their queues themselves
        match shown {
            OfferOutcome::NotOwner => heard.unwrap_or(shown),
            _ => shown,
        }
    }

    /// Release missed boundaries (the sender thread's per-boundary check).
    pub fn release_due(&self, now_100ns: i64) {
        let mut st = self.lock();
        st.core.release(now_100ns);
        if let Some(sound) = &mut st.sound {
            sound.release(now_100ns);
            sound.drop_pictures();
        }
        drop(st);
        self.notify();
    }

    /// Cut the program to `pid`, its picture and its sound (see
    /// [`change`](Self::change)).
    pub fn cut(&self, pid: i64, now_100ns: i64, scene: Option<&str>) -> ProgramStatus {
        let change = Change {
            picture: Some((pid, scene.map(str::to_string))),
            sound: None,
        };
        self.change(change, now_100ns)
    }

    /// Switch the program (see [`ProgramCore::cut`]), publish what is on air
    /// and return the new state. #221: EVERY switch is published, a cut to
    /// the source already on air too, under the state lock (so in order).
    pub fn change(&self, change: Change, now_100ns: i64) -> ProgramStatus {
        let mut st = self.lock();
        let next = self.on_air_now().after(change);
        if let Some(source) = next.source {
            st.core.cut(source, now_100ns);
        }
        if let (Some(sound), Some(heard)) = (&mut st.sound, next.sound_source()) {
            sound.cut(heard, now_100ns);
        }
        let status = st.status(&next);
        self.publish(next);
        status
            .with_line(self.audio_line().status())
            .on_wire(fleet_shift::global())
    }

    /// See [`ProgramCore::select_initial`]; published as on air for `scene`.
    pub fn select_initial(&self, pid: i64, scene: Option<&str>) {
        self.select_initial_with(pid, scene, None);
    }

    /// [`select_initial`](Self::select_initial) with the sound held on
    /// `sound`.
    pub fn select_initial_with(&self, pid: i64, scene: Option<&str>, sound: Option<i64>) {
        let mut st = self.lock();
        st.core.select_initial(pid);
        if let Some(core) = &mut st.sound {
            core.select_initial(sound.unwrap_or(pid));
        }
        self.publish(self.on_air_now().after(Change {
            picture: Some((pid, scene.map(str::to_string))),
            sound,
        }));
    }

    pub fn status(&self) -> ProgramStatus {
        let st = self.lock();
        let status = st.status(&self.on_air_now());
        drop(st);
        status
            .with_line(self.audio_line().status())
            .on_wire(fleet_shift::global())
    }
}

#[cfg(test)]
#[path = "program_bus_sound_tests.rs"]
mod tests;
