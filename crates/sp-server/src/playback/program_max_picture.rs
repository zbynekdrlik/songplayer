//! [`MaxPicture`]'s methods (a child module of `program_max.rs`, which is
//! at the 1000-line cap): a source's picture, and the side the compositor
//! draws of it.

use sp_gpu::{Nv12Picture, Side};

use super::MaxPicture;
use crate::playback::picture::Picture;
use crate::playback::submit_handoff::SubmitJob;

impl MaxPicture {
    /// The picture of a source's boundary job: its own frame and layout.
    pub fn of(job: &SubmitJob) -> Self {
        Self {
            width: job.width,
            height: job.height,
            stride: job.stride,
            video: job.video.clone(),
        }
    }

    /// The picture as the compositor draws it: a CPU picture uploaded,
    /// labelled `id` (#388: placed whole on every target when it is a
    /// photo's, `SharedFrame::is_whole`; #388 review: with the gain it was
    /// faded over black at, `SharedFrame::gain_q8`, so the compositor counts
    /// the rest as black over the whole target); #279 P2: a ring frame sampled in
    /// place, labelled by its own id (`id` unused).
    pub fn side(&self, id: u64) -> Side<'_> {
        match &self.video {
            Picture::Cpu(frame) => Side::Cpu(Nv12Picture {
                id,
                width: self.width,
                height: self.height,
                stride: self.stride,
                data: frame,
                whole: frame.is_whole(),
                gain_q8: frame.gain_q8(),
            }),
            Picture::Gpu(frame) => Side::Gpu(frame),
        }
    }
}
