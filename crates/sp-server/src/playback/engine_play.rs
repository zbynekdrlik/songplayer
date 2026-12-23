//! Manual /play dispatch + pause snapshot accessor for `PlaybackEngine`. #88.
//!
//! Extracted from `mod.rs` to keep that file under the 1000-line cap.
//!
//! Contract: `Pause` (via `PlayAction::Pause` in `execute_action`) captures
//! `(current_video_id, cached_position_ms)` into `PlaylistPipeline::paused_at`.
//! `handle_engine_play` (invoked from `lib.rs` on `EngineCommand::Play`)
//! reads the snapshot — if `Some`, resumes the same video at the recorded
//! position via `handle_play_video`, whose Play clears it (a failed lookup
//! keeps it, the pipeline stays paused); otherwise starts it with
//! `PlayEvent::Start` so fresh starts still pick a new video (#221 L4b: it
//! claims no program; off air it plays off program).
//! `handle_play_video` clears any stale `paused_at` so picking a different
//! setlist row after pause doesn't keep the old snapshot. `handle_play_video`
//! itself lives here too (moved out of `mod.rs` for the 1000-line cap, #215),
//! and so does the dashboard state broadcast (`broadcast_state`, the one
//! sender of `PlaybackStateChanged`; `broadcast_idle` for a playlist with no
//! pipeline, #225 unit 2) with its scene-flip half
//! (`scene_snapshot` + `broadcast_scene_flip`, the end of
//! `handle_scene_change`, #221 L4b review round 6).

use std::sync::atomic::Ordering;

use sp_core::playback::{PlaybackMode, PlaybackState, TransportState};
use sp_core::presentation_trim::Part;
use sp_core::ws::ServerMsg;
use tracing::{debug, info, warn};

use super::pipeline::PipelineCommand;
use super::state::{PlayEvent, PlayState};
use super::transport_state::transport_from_play_state;
use super::{PlaybackEngine, play_state_to_ws};

/// #392 gap 5: whether a playlist is paused on its item's held last
/// picture, and whether a seek moved its resume point since (review round 2:
/// a seek may land exactly on the old start point).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum HeldEnd {
    #[default]
    No,
    AtStart,
    Sought,
}

impl PlaybackEngine {
    /// Jump to a specific video within a playlist and start playing it.
    ///
    /// For custom playlists this also updates `playlists.current_position` so
    /// the next `Skip` advances to position+1. For youtube playlists the
    /// column is ignored by the selector — only the pipeline command is
    /// relevant. The previously-playing video (if any) is pushed onto the
    /// history stack so `Previous` still walks the history.
    pub async fn handle_play_video(
        &mut self,
        playlist_id: i64,
        video_id: i64,
        position_ms: Option<u64>,
    ) {
        self.handle_play_item(playlist_id, video_id, position_ms, Part::default())
            .await;
    }

    /// [`handle_play_video`](Self::handle_play_video) of a presentation item
    /// with its points (#376): it starts at its start point, or at
    /// `position_ms` when one is given (a resume), and ends at its end point.
    pub async fn handle_play_item(
        &mut self,
        playlist_id: i64,
        video_id: i64,
        position_ms: Option<u64>,
        part: Part,
    ) {
        self.play_item(playlist_id, video_id, position_ms, part, false)
            .await;
    }

    /// [`handle_play_item`](Self::handle_play_item); `start_paused` = the
    /// pipeline opens it paused (#414), and the caller pauses the playlist.
    // mutants::skip: I/O-heavy orchestrator — covered by handle_play_video integration tests in playback/tests.rs.
    #[cfg_attr(test, mutants::skip)]
    pub(super) async fn play_item(
        &mut self,
        playlist_id: i64,
        video_id: i64,
        position_ms: Option<u64>,
        part: Part,
        start_paused: bool,
    ) {
        // Resolve paths first — if the video row is unknown, no side-effects.
        let paths = match crate::db::models::get_song_paths(&self.pool, video_id).await {
            Ok(Some(p)) => p,
            Ok(None) => {
                warn!(
                    playlist_id,
                    video_id, "PlayVideo: no paths for video; ignoring"
                );
                return;
            }
            Err(e) => {
                warn!(playlist_id, video_id, %e, "PlayVideo: DB lookup failed; ignoring");
                return;
            }
        };

        // For custom playlists, bump current_position to the clicked item's
        // position so Skip continues from the right place.
        let kind: Option<String> = sqlx::query_scalar("SELECT kind FROM playlists WHERE id = ?")
            .bind(playlist_id)
            .fetch_optional(&self.pool)
            .await
            .unwrap_or_default();
        if kind.as_deref() == Some("custom")
            && let Ok(Some(pos)) =
                crate::db::models::position_for_playlist_item(&self.pool, playlist_id, video_id)
                    .await
        {
            let _ = sqlx::query("UPDATE playlists SET current_position = ? WHERE id = ?")
                .bind(pos)
                .bind(playlist_id)
                .execute(&self.pool)
                .await;
        }

        let part = self.end_that_holds(playlist_id, part).await;

        // #215: a pick inside a transition hold ends the hold (review rounds
        // 1 + 3): the song plays like any song played off program by hand,
        // and the clear below is not skipped as a held playlist's.
        if let Some(pp) = self.pipelines.get_mut(&playlist_id) {
            pp.end_hold();
        }
        // Clear Resolume `#sp-subs` and Presenter immediately so the previous
        // song's last line doesn't linger during the new song's intro
        // (e.g. song 17 has ~19s before first lyric).
        self.clear_lyrics_display(playlist_id);

        // Send the pipeline command and update engine bookkeeping.
        let (video_path, audio_path) = paths;
        if let Some(pp) = self.pipelines.get_mut(&playlist_id) {
            if let Some(prev) = pp.current_video_id
                && prev != video_id
            {
                pp.history.push_back(prev);
                // #378: a slideshow plays an item every few seconds all day.
                while pp.history.len() > super::PREVIOUS_HISTORY_CAPACITY {
                    pp.history.pop_front();
                }
            }
            pp.current_video_id = Some(video_id);
            pp.last_presenter_text = None;
            pp.last_resolume_subtitles_signature = None;
            pp.last_lyrics_ws_signature = None;
            pp.paused_at = None;
            pp.state = PlayState::Playing { video_id };
            // Its Started fixes the title clock.
            let (start_position_ms, part) = pp.begin_item(part, position_ms);
            info!(
                playlist_id,
                video_id, %video_path, %audio_path,
                position_ms,
                ?start_position_ms,
                ?part,
                "PlayVideo → jumping to clicked song"
            );
            pp.pipeline.send(PipelineCommand::Play {
                video: video_path.into(),
                audio: audio_path.into(),
                start_position_ms,
                part,
                start_paused,
            });

            // #134: a manually-picked song must count toward "already
            // played" the same as a naturally-selected one (SelectAndPlay
            // marks its song the same way) — otherwise the unplayed-first
            // selector would immediately re-offer a song the operator just
            // played by hand. #229: it is recorded when it really starts
            // (`song_started`), so a song that never opened is not played.
            pp.record_on_start = Some(video_id);
            // #229 follow-up: Loop plays this song after a restart too
            // (written after the Play went out: never on its way).
            crate::playlist::loop_memory::remember_logged(&self.pool, playlist_id, video_id).await;

            // #170: a PlayVideo on an off-program playlist shows
            // WaitingForScene (the WS replay re-tells it, #225); #201: the
            // transport is the raw decoding state (Playing here), so an
            // off-program dub reads `⏸ Pauza` while it plays.
            self.broadcast_state(playlist_id);
            self.publish_open_failures(playlist_id); // #229: the Play ended a retry
        } else {
            warn!(playlist_id, video_id, "PlayVideo: no pipeline for playlist");
        }
        self.resync_after_play(playlist_id).await;
    }

    /// The part a play of `video_id` with no item named takes (Previous,
    /// #376): its first item's in a presentation, the whole file anywhere
    /// else, and when the points cannot be read.
    pub(super) async fn item_part(&self, playlist_id: i64, video_id: i64) -> Part {
        let part = crate::presentation::store::part_of(&self.pool, playlist_id, video_id, None);
        let part = match part.await {
            Ok(part) => part.unwrap_or_default(),
            Err(e) => {
                warn!(playlist_id, video_id, %e, "the item's points could not be read - the whole file plays");
                Part::default()
            }
        };
        // #392 gap 5 review round 3: Previous is a Play too.
        self.end_that_holds(playlist_id, part).await
    }

    /// #378, #385: an `Ended` while a newer Play is still unanswered is the
    /// end of the item or song that Play replaced, never the new one's: the
    /// pipeline answers each Play once and in order (`PlayAnswers`), and an
    /// item ends only after its own Play's `Started`. Every playlist kind:
    /// a song's late end must not select a next song over a tap
    /// (Continuous), stop it (Single) or restart it (Loop).
    pub(super) fn stale_end(&self, playlist_id: i64) -> bool {
        let Some(pp) = self.pipelines.get(&playlist_id) else {
            return false;
        };
        let stale = pp.pending_plays.pending() > 0;
        if stale {
            info!(
                playlist_id,
                pending = pp.pending_plays.pending(),
                "the end of an item or song a newer Play replaced - ignored"
            );
        }
        stale
    }

    /// #378: a presentation item that ended by itself, with its slideshow
    /// on, is followed by the next item (`presentation::slideshow::next_after`),
    /// played as a tap plays it (its part: the photo's slide time, the
    /// crossfade). `true` = it plays; `false` = nothing follows (the
    /// slideshow off, the last item with no loop, a song, a read that
    /// failed): the end goes on as before. Only the `Ended` arm calls it: a
    /// failed item, a skip, a cut or a pause never advance. An `Ended` that
    /// came while a newer Play is still unanswered is the END OF THE ITEM
    /// BEFORE it (a tap landed as the photo ended): the tapped item plays,
    /// nothing advances from it.
    pub(super) async fn advance_slideshow(&mut self, playlist_id: i64) -> bool {
        let Some(pp) = self.pipelines.get(&playlist_id) else {
            return false;
        };
        let Some(item) = pp.part.item else {
            return false;
        };
        let pool = &self.pool;
        let next = crate::presentation::slideshow::next_after(pool, playlist_id, item).await;
        let (next_item, video_id) = match next {
            Ok(Some(next)) => next,
            Ok(None) => return false,
            Err(e) => {
                warn!(playlist_id, item, %e, "slideshow: the next item could not be read - it stops");
                return false;
            }
        };
        let part =
            crate::presentation::store::part_of(pool, playlist_id, video_id, Some(next_item));
        let part = match part.await {
            Ok(Some(part)) => part,
            Ok(None) => return false, // removed in between
            Err(e) => {
                warn!(playlist_id, item = next_item, %e, "slideshow: the next item's part could not be read - it stops");
                return false;
            }
        };
        info!(
            playlist_id,
            ended = item,
            next = next_item,
            video_id,
            "slideshow: the next item plays"
        );
        self.handle_play_item(playlist_id, video_id, None, part)
            .await;
        true
    }

    /// Test-only: consume the paused snapshot for `playlist_id`; `None` if
    /// never paused. #88. (The ▶ only reads it since release 0.68.0 review
    /// round 6; `handle_play_video` clears it with its Play.)
    #[cfg(test)]
    pub(crate) fn take_paused_snapshot(&mut self, playlist_id: i64) -> Option<(i64, u64)> {
        self.pipelines
            .get_mut(&playlist_id)
            .and_then(|pp| pp.paused_at.take())
    }

    /// Manual /play: resume paused video if snapshot present, else start it. #88.
    /// A pipeline that is ALREADY Playing (e.g. an off-program dub after a page
    /// reload showed ▶ Prehrať) is a no-op: the state machine ignores
    /// `VideosAvailable` and `Start` while Playing (the guard the old scene-on
    /// fallback needed is gone). #221 L4b: a ▶ claims nothing (the
    /// playback authority decides what is on program): `PlayEvent::Start`
    /// leaves `scene_active` and the wall alone, so a playlist that is not on
    /// air plays OFF program (the Player reads "Hrá mimo programu"), and one
    /// on air starts as a scene-on would.
    pub async fn handle_engine_play(&mut self, playlist_id: i64) {
        // Read, not take: `handle_play_video` clears the snapshot with its
        // Play. A resume whose song lookup fails sends no Play, so the
        // pipeline stays paused and keeps its resume point (release 0.68.0
        // review round 6: an empty one let a queued `Started` through).
        let pp = self.pipelines.get(&playlist_id);
        let snapshot = pp.and_then(|pp| Some((pp.paused_at?, pp.part, pp.held_end)));
        match snapshot {
            Some(((video_id, position_ms), part, held)) => {
                let (position_ms, part) = match held {
                    HeldEnd::No => {
                        let part = self.with_stored_hold(playlist_id, video_id, part).await;
                        (position_ms, part)
                    }
                    held => {
                        let sought = held == HeldEnd::Sought;
                        self.held_replay(playlist_id, video_id, (position_ms, sought), part)
                            .await
                    }
                };
                self.handle_play_item(playlist_id, video_id, Some(position_ms), part)
                    .await;
            }
            None => {
                self.apply_event(playlist_id, PlayEvent::VideosAvailable)
                    .await;
                self.apply_event(playlist_id, PlayEvent::Start).await;
            }
        }
    }

    /// #392 gap 5: a presentation video item that ended by itself with its
    /// end set to hold, with nothing playing next by itself (the slideshow
    /// advance comes first), PAUSES there instead of going black, in any mode
    /// but Loop (which plays it again): the pipeline keeps its last picture
    /// up (`Pacer::end_scope`, a bridge that never runs out), the dashboard
    /// reads it paused, and ▶ plays the item again from its start point
    /// ([`mark_held_end`](Self::mark_held_end)). `false` = the end goes on
    /// as before.
    pub(super) async fn hold_at_end(&mut self, playlist_id: i64) -> bool {
        let Some(pp) = self.pipelines.get(&playlist_id) else {
            return false;
        };
        let held = pp.part.hold_end && pp.mode != PlaybackMode::Loop;
        let (Some(video_id), true) = (pp.current_video_id, held) else {
            return false;
        };
        info!(
            playlist_id,
            video_id, "presentation: the item ended on its last picture - paused there"
        );
        self.apply_event(playlist_id, PlayEvent::SceneOff).await;
        self.mark_held_end(playlist_id);
        true
    }

    /// An item that holds its end and ended (by [`hold_at_end`](Self::hold_at_end),
    /// or paused by a #215 transition hold as it ended): its resume point is
    /// its start point, never its end (where ▶ would end it again at once),
    /// and a seek while it holds moves that point itself (`seek.rs`: the
    /// pipeline is idle after the end). Nothing for any other item.
    pub(super) fn mark_held_end(&mut self, playlist_id: i64) {
        let Some(pp) = self.pipelines.get_mut(&playlist_id) else {
            return;
        };
        let (Some((video_id, _)), true) = (pp.paused_at, pp.part.hold_end) else {
            return;
        };
        let start_ms = pp.part.trim.start_ms.unwrap_or(0);
        pp.paused_at = Some((video_id, start_ms));
        pp.held_end = HeldEnd::AtStart;
        debug!(
            playlist_id,
            video_id, start_ms, "presentation: held at its end - ▶ plays it from its start"
        );
    }

    /// #392 gap 5 review round 2: a Play of an item holds its end only where
    /// the end will hold, so its picture fades out wherever it does not: not
    /// with a slideshow item after it (the advance comes first; Loop is
    /// `begin_item`'s). Decided at the Play: the decoder fades the picture
    /// as it plays. A slideshow that cannot be read keeps the hold (its
    /// advance would stop there too).
    async fn end_that_holds(&self, playlist_id: i64, part: Part) -> Part {
        let (true, Some(item)) = (part.hold_end, part.item) else {
            return part;
        };
        let pool = &self.pool;
        let next = crate::presentation::slideshow::next_after(pool, playlist_id, item).await;
        if let Err(e) = &next {
            warn!(playlist_id, item, %e, "presentation: the slideshow could not be read - the end holds");
        }
        let holds = !matches!(next, Ok(Some(_)));
        Part {
            hold_end: holds,
            ..part
        }
    }

    /// A resume of an item derives its hold from the item's STORED choice
    /// again (review round 3): its Play kept the derived one in `pp.part`,
    /// so a hold cleared by a slideshow item after it, or by Loop, would
    /// stay cleared after either went. Its points stay the pause's (read at
    /// the tap); a failed read keeps the part as it was.
    async fn with_stored_hold(&self, playlist_id: i64, video_id: i64, part: Part) -> Part {
        let Some(item) = part.item else {
            return part;
        };
        use crate::presentation::store::part_of;
        match part_of(&self.pool, playlist_id, video_id, Some(item)).await {
            Ok(Some(stored)) => Part {
                hold_end: stored.hold_end,
                ..part
            },
            Ok(None) => part,
            Err(e) => {
                warn!(playlist_id, video_id, %e, "presentation: the item's end could not be read - resumed as it was");
                part
            }
        }
    }

    /// ▶ of an item held at its end plays it as it is NOW (review of release
    /// 0.113.0): its part read again (a start point moved, the hold switched
    /// off, its transition changed while it held), from the new start point,
    /// unless a seek moved the resume point (`sought`, review round 2: never
    /// told by its value, a seek may land on the old start). A failed read
    /// plays it as it was.
    async fn held_replay(
        &self,
        playlist_id: i64,
        video_id: i64,
        (position_ms, sought): (u64, bool),
        part: Part,
    ) -> (u64, Part) {
        use crate::presentation::store::part_of;
        let now = match part_of(&self.pool, playlist_id, video_id, part.item).await {
            Ok(Some(now)) => now,
            Ok(None) => part,
            Err(e) => {
                warn!(playlist_id, video_id, %e, "presentation: the held item's part unreadable - played as it was");
                part
            }
        };
        let from = match sought {
            true => position_ms,
            false => now.trim.start_ms.unwrap_or(0),
        };
        (from, now)
    }

    /// `playlist_id`'s raw state and whether it is on program, taken before a
    /// scene change (`broadcast_scene_flip`).
    pub(super) fn scene_snapshot(&self, playlist_id: i64) -> Option<(PlayState, bool)> {
        let pp = self.pipelines.get(&playlist_id)?;
        Some((pp.state.clone(), pp.scene_active.load(Ordering::Acquire)))
    }

    /// Tell the dashboard when a scene change moved `playlist_id`'s wire
    /// state (#170: `Playing` off program is `WaitingForScene`) but not its
    /// raw state; a raw state change is broadcast by `apply_event`, once.
    /// #221 L4b review round 6: a ▶'d playlist playing off program that goes
    /// on air stays `Playing`, and the dashboard read "Hrá mimo programu" for
    /// the rest of its song; one held through a transition stays `Playing`
    /// until its pause, and now reads off program at once.
    pub(super) fn broadcast_scene_flip(&self, playlist_id: i64, before: Option<(PlayState, bool)>) {
        let (Some((was, was_on)), Some(pp)) = (before, self.pipelines.get(&playlist_id)) else {
            return;
        };
        let state = play_state_to_ws(&pp.state, pp.scene_active.load(Ordering::Acquire));
        if pp.state != was || state == play_state_to_ws(&was, was_on) {
            return;
        }
        self.broadcast_state(playlist_id);
    }

    /// Tell the dashboard `playlist_id`'s state (`PlaybackStateChanged`):
    /// the wire state folds in whether it is on program (#170: `Playing` off
    /// program is `WaitingForScene`), the transport is the raw decoding
    /// state (#201). The engine's one sender of it; #225: it goes through
    /// `send_dashboard`, so the WS on-connect replay tells a new dashboard
    /// the same state (`dashboard_replay.rs`).
    pub(super) fn broadcast_state(&self, playlist_id: i64) {
        let Some(pp) = self.pipelines.get(&playlist_id) else {
            return;
        };
        self.send_dashboard(ServerMsg::PlaybackStateChanged {
            playlist_id,
            state: play_state_to_ws(&pp.state, pp.scene_active.load(Ordering::Acquire)),
            mode: pp.mode,
            transport: transport_from_play_state(&pp.state),
        });
    }

    /// #225 unit 2: the state of a playlist with NO pipeline (inactive, or
    /// no NDI name), which `broadcast_state` cannot tell: `Idle` in `mode`,
    /// the mode its row now holds (`playlist_mode.rs::apply_mode`), what
    /// the on-connect replay tells for it too.
    pub(super) fn broadcast_idle(&self, playlist_id: i64, mode: PlaybackMode) {
        self.send_dashboard(ServerMsg::PlaybackStateChanged {
            playlist_id,
            state: PlaybackState::Idle,
            mode,
            transport: TransportState::Idle,
        });
    }
}
