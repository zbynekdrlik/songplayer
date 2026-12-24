//! The engine's seek (`EngineCommand::Seek`, the dashboard's seek bar): the
//! pipeline seeks the current song and reports where it really plays on from
//! (`PipelineEvent::Seeked`), and the song's title clock follows that report
//! (#217, residual 5861473237 and its follow-up 5987205883).

use tokio::time::Instant;
use tracing::{debug, info};

use super::PlaybackEngine;
use super::pipeline::PipelineCommand;

impl PlaybackEngine {
    /// Seek to `position_ms` within the currently-playing song on the given
    /// playlist. No-op when no pipeline exists for that playlist; the
    /// pipeline's own Seek handler ignores it when no song is loaded.
    ///
    /// #217: nothing else moves here. The decoder may refuse the seek and
    /// play on from where it was, so the song's title clock waits for the
    /// pipeline's report of where the song really plays from
    /// ([`seeked`](Self::seeked)), the same contract as a Play and its
    /// `Started`. Not async: it only sends the command.
    pub fn seek(&mut self, playlist_id: i64, position_ms: u64) {
        let Some(pp) = self.pipelines.get_mut(&playlist_id) else {
            return;
        };
        // #415: a page or an NDI input has no place to seek to, and a flushed
        // queue would be a gap in its sound.
        let plays = |host: &std::sync::Arc<crate::web_host::WebHost>| host.plays(playlist_id);
        let ndi = self.ndi_health_registry.ndi_item(playlist_id).is_some();
        if ndi || self.web_host.as_ref().is_some_and(plays) {
            info!(
                playlist_id,
                ndi, "seek: a web page or an NDI input plays - ignored"
            );
            return;
        }
        // #392 gap 5: an item held at its end left its pipeline idle (no
        // `Seeked` comes): the seek moves the resume point here.
        let held = pp.held_end != super::engine_play::HeldEnd::No;
        if let (true, Some((video_id, _))) = (held, pp.paused_at) {
            pp.paused_at = Some((video_id, position_ms));
            pp.held_end = super::engine_play::HeldEnd::Sought;
            info!(
                playlist_id,
                video_id, position_ms, "seek of an item held at its end: ▶ plays it from here"
            );
            self.tell_position(playlist_id, position_ms);
            return;
        }
        pp.pipeline.send(PipelineCommand::Seek { position_ms });
        info!(
            playlist_id,
            position_ms, "seek: sent to the pipeline (the title clock follows its report)"
        );
    }

    /// `PipelineEvent::Seeked` of `playlist_id`: its song plays on from
    /// `position_ms` (#217). The song's title clock re-anchors on it
    /// (`TitleClock::seeked`): the hide point moves to the song's real
    /// position, the show point stays. Its timers are re-armed from it, and
    /// the wall's title is re-synced (`resync_after_play`: on program, as the
    /// wall owner), so a seek into the last 3.5 s takes the title down at once
    /// and a seek back reopens its window; the driver acts only on a
    /// difference. A seek sent before the song's `Started` is applied by the
    /// pipeline after it, so its report moves the new clock.
    ///
    /// A paused song's report moves only its resume point (`paused_at`, the
    /// ▶'s snapshot, #362) and the dashboard's bar (#376): its resume's
    /// `Started` fixes a new clock.
    ///
    /// Ignored, with nothing sent:
    /// - with no clock: a newer Play cleared it (`begin_play`), so the report
    ///   is an earlier song's (the pipeline sends it before the next song's
    ///   `Started`, never after).
    pub(super) async fn seeked(&mut self, playlist_id: i64, position_ms: u64) {
        let now = Instant::now();
        let Some(pp) = self.pipelines.get_mut(&playlist_id) else {
            return;
        };
        if let Some((video_id, _)) = pp.paused_at {
            // #362: the pipeline already sits at the reported position, so
            // the ▶'s resume plays on from it, never from the pause.
            pp.paused_at = Some((video_id, position_ms));
            info!(
                playlist_id,
                video_id, position_ms, "seek of a paused song: the resume point follows its report"
            );
            self.tell_position(playlist_id, position_ms);
            return;
        }
        let Some(clock) = pp.title_clock else {
            debug!(
                playlist_id,
                position_ms, "seek report with no title clock (an earlier song's) — ignored"
            );
            return;
        };
        // #376: a trimmed item ends at its end point, unless sought past it.
        let ends_at = pp.part.trim.ends_at(position_ms, pp.cached_duration_ms);
        pp.title_clock = Some(clock.seeked(now, ends_at, position_ms));
        info!(
            playlist_id,
            video_id = clock.video_id,
            position_ms,
            "seek: the title clock follows the song's real position"
        );
        self.arm_title_timers(playlist_id, now);
        self.resync_after_play(playlist_id).await;
    }

    /// `PipelineEvent::PausedOn` (#376): the dashboard's bar shows the picture
    /// the pause holds, not the last 500 ms report before it, so a point set
    /// "here" is that picture. The resume point stays the pause's snapshot.
    /// Ignored once a newer Play is under way (its `begin_play` ended the
    /// pause).
    pub(super) fn paused_on(&mut self, playlist_id: i64, position_ms: u64) {
        let paused = |pp: &super::PlaylistPipeline| pp.paused_at.is_some();
        if self.pipelines.get(&playlist_id).is_some_and(paused) {
            self.tell_position(playlist_id, position_ms);
        }
    }

    /// Tell the dashboard a paused song's position now: no `Position` comes
    /// while it is paused, so the bar fell back to where it was before (#376).
    fn tell_position(&mut self, playlist_id: i64, position_ms: u64) {
        if let Some(pp) = self.pipelines.get_mut(&playlist_id) {
            pp.last_now_playing_broadcast = None; // past the 500 ms throttle
        }
        self.maybe_broadcast_position_update(playlist_id, position_ms, 0);
    }
}
