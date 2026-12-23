//! What the shared Player may claim about a playlist (#225).
//!
//! The Player (`sp-ui` `components/player.rs`) renders a playlist from its
//! dashboard WS store entry. Two facts can be missing there:
//!
//! - its STATE: no `PlaybackStateChanged` reached it since the page loaded (the
//!   server's on-connect replay tells every playlist's state, so this is the
//!   moment before the replay lands);
//! - its SONG: no `NowPlaying` with content yet.
//!
//! The Player never shows a guess for either. It says "Nič nehrá" only when it
//! was told nothing plays, and "● Na programe" / "○ Mimo programu" only when it
//! was told the state. The badge reads the same WS state as the state label
//! (`Playing` = on program, #170), so a program cut flips both in one render.
//! #229: while the playlist waits for the retry of its failed opens, the
//! label says so, and the badge too when that retry belongs to SP-program's
//! source (the engine's fact, `OpenFailures::on_program`), by ONE predicate. These
//! rules live here (WASM-safe, so the workspace tests and the mutation gate
//! cover them; sp-ui has no unit-test job).

use crate::playback::{OpenFailures, PlaybackMode, PlaybackState, TransportState};

/// The title while the song is not known yet.
pub const PENDING_TITLE: &str = "Načítavam…";
/// The title when the Player was told nothing plays.
pub const IDLE_TITLE: &str = "Nič nehrá";
/// The title of a song that plays without a name (its DB lookup failed).
pub const UNTITLED: &str = "Bez názvu";
/// The state label while the state is not known yet.
pub const UNKNOWN_STATE: &str = "—";

/// What the now-playing area (the title and the mixer slot) shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NowPlayingView {
    /// Not known yet: no state was told, or the pipeline plays and its song
    /// has not arrived. "Načítavam…".
    Pending,
    /// Told that nothing plays. "Nič nehrá".
    Idle,
    /// A song, playing or paused.
    Song,
}

/// The now-playing view. `state_known` = a `PlaybackStateChanged` reached the
/// playlist since the page loaded; `has_song` = it has a `NowPlaying` with
/// content; `transport` = the pipeline's own transport (#201).
pub fn now_playing_view(
    state_known: bool,
    has_song: bool,
    transport: TransportState,
) -> NowPlayingView {
    if has_song {
        NowPlayingView::Song
    } else if state_known && transport != TransportState::Playing {
        NowPlayingView::Idle
    } else {
        NowPlayingView::Pending
    }
}

/// The Player's title for `view`: "Song — Artist" for a song (the artist
/// only when known), else the pending or idle text.
pub fn player_title(view: NowPlayingView, song: &str, artist: &str) -> String {
    match view {
        NowPlayingView::Pending => PENDING_TITLE.to_string(),
        NowPlayingView::Idle => IDLE_TITLE.to_string(),
        NowPlayingView::Song => {
            let song = if song.is_empty() { UNTITLED } else { song };
            if artist.is_empty() {
                song.to_string()
            } else {
                format!("{song} — {artist}")
            }
        }
    }
}

/// The Player's state label. #221 L4b: a ▶ claims no program, so a playlist
/// that is not on air plays OFF program — the scene-aware `state` is
/// `WaitingForScene` while the transport is `Playing`. #266: one that is not
/// on air and does not decode is PAUSED ("Pozastavené (mimo programu)"; it
/// read "Čaká na scénu", but since #221 L4b nothing waits for a scene — the
/// owner at PP had no idea why his paused ytfast would not start).
pub fn state_label(
    state_known: bool,
    state: PlaybackState,
    transport: TransportState,
) -> &'static str {
    if !state_known {
        return UNKNOWN_STATE;
    }
    match (state, transport) {
        (PlaybackState::Playing, _) => "Hrá",
        (PlaybackState::Idle, _) => "Nehrá",
        (PlaybackState::WaitingForScene, TransportState::Playing) => "Hrá mimo programu",
        (PlaybackState::WaitingForScene, _) => "Pozastavené (mimo programu)",
    }
}

/// The on/off-program badge.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProgramBadge {
    /// The state is not known yet.
    Unknown,
    /// The wall shows this playlist.
    OnProgram,
    /// #229: it waits for the retry of its failed opens as SP-program's
    /// source: on program, its program black.
    OnProgramRetry,
    /// It is not on program.
    OffProgram,
}

impl ProgramBadge {
    /// The badge's text.
    pub fn label(self) -> &'static str {
        match self {
            ProgramBadge::Unknown => "◌ —",
            ProgramBadge::OnProgram => "● Na programe",
            ProgramBadge::OnProgramRetry => "● Na programe — čaká na ďalší pokus",
            ProgramBadge::OffProgram => "○ Mimo programu",
        }
    }

    /// Whether the badge says the playlist is on program (the Player's
    /// `on` style).
    pub fn is_on_program(self) -> bool {
        matches!(self, ProgramBadge::OnProgram | ProgramBadge::OnProgramRetry)
    }
}

/// The badge from the playlist's WS state: `Playing` is the scene-aware
/// "plays on program" (a playlist playing off program is `WaitingForScene`).
pub fn program_badge(state_known: bool, state: PlaybackState) -> ProgramBadge {
    if !state_known {
        ProgramBadge::Unknown
    } else if state == PlaybackState::Playing {
        ProgramBadge::OnProgram
    } else {
        ProgramBadge::OffProgram
    }
}

/// The play/pause toggle's `(label, title)` (review round 4). `playing` = the
/// pipeline's own transport plays (#201). Until the state is known the toggle
/// claims neither: the Player disables it too.
pub fn play_pause(state_known: bool, playing: bool) -> (&'static str, &'static str) {
    if !state_known {
        ("⏯", "Načítavam…")
    } else if playing {
        ("⏸ Pauza", "Pauza")
    } else {
        ("▶ Prehrať", "Prehrať")
    }
}

/// The mode select's value (review round 4): the mode the server told, or
/// `""` (the select's "—" option) until the state is known. The Player
/// disables the select then.
pub fn mode_value(state_known: bool, mode: PlaybackMode) -> &'static str {
    if state_known { mode.as_str() } else { "" }
}

/// #229: the Player's line for a playlist whose videos cannot be opened
/// (its health row's `open_failures`):
/// `Videá sa nedajú otvoriť (N×): {chyba} — ďalší pokus o X s`. X is the
/// wait left the server read on its own clock (`retry_in_ms`): the browser's
/// clock, on another machine, can be off. With no retry pending (the next
/// song is tried at once, an attempt is under way, the playlist was cut off
/// program or paused) the line has no "ďalší pokus".
pub fn open_failures_line(failures: &OpenFailures) -> String {
    let head = format!(
        "Videá sa nedajú otvoriť ({}×): {}",
        failures.count, failures.last_error
    );
    match failures.retry_in_ms {
        Some(left_ms) => format!("{head} — ďalší pokus o {} s", retry_in_s(left_ms)),
        None => head,
    }
}

/// `retry_in_ms` in whole seconds, rounded up: "0 s" only once it is due.
pub fn retry_in_s(retry_in_ms: u64) -> u64 {
    retry_in_ms.div_ceil(1000)
}

/// #229: the state label while a playlist waits for the retry of its
/// failed opens.
pub const RETRY_PENDING_LABEL: &str = "Čaká na ďalší pokus";

/// #229: the playlist waits for `retry` (a retry of its failed opens its
/// health row names), as far as the Player knows: its state is known, the
/// retry is there, and the pipeline is not told it decodes. A pipeline told
/// it decodes (transport `Playing`) is past the wait: the retry's Play went
/// out since the 1 Hz health row was read. The ONE rule the state label
/// (any pending retry) and the badge (a retry of SP-program's source) follow.
fn waits_for_retry(state_known: bool, transport: TransportState, retry: bool) -> bool {
    state_known && retry && transport != TransportState::Playing
}

/// The Player's state label ([`state_label`]), except while the playlist
/// waits for the retry of its failed opens ([`waits_for_retry`]): "Čaká na
/// ďalší pokus", not "Pozastavené (mimo programu)" (it may well be on
/// program, black). A pipeline told it decodes keeps its label ("Hrá", or
/// "Hrá mimo programu" off program). Until the state is known the label claims nothing ("—",
/// #225), the retry included.
pub fn player_state_label(
    state_known: bool,
    state: PlaybackState,
    transport: TransportState,
    retry_pending: bool,
) -> &'static str {
    if waits_for_retry(state_known, transport, retry_pending) {
        RETRY_PENDING_LABEL
    } else {
        state_label(state_known, state, transport)
    }
}

/// The Player's badge ([`program_badge`]), except while the playlist waits
/// for a retry that belongs to SP-program's source (`retry_on_program`:
/// its health row's `OpenFailures::retry_on_program`, the engine's fact,
/// ROZHODNUTÉ 6029773698; [`waits_for_retry`], the label's own rule): "●
/// Na programe — čaká na ďalší pokus". The engine reports `WaitingForScene`
/// then (nothing decodes), which alone read "○ Mimo programu" for the
/// playlist on program, its program black (design record 6029071745). A
/// retry of a playlist played off program (a ▶ off air) keeps "○ Mimo
/// programu" (its label still says "Čaká na ďalší pokus"). A pipeline told
/// it decodes keeps its badge, read from the WS state as always.
pub fn player_program_badge(
    state_known: bool,
    state: PlaybackState,
    transport: TransportState,
    retry_on_program: bool,
) -> ProgramBadge {
    if waits_for_retry(state_known, transport, retry_on_program) {
        ProgramBadge::OnProgramRetry
    } else {
        program_badge(state_known, state)
    }
}

/// #266: a playlist's state in words, for the playlist list (the desktop
/// rows and the mobile `<select>`). The owner's rule (ROZHODNUTÉ
/// 13.10.2026): no ▶ / ⏸ glyph as a STATE marker — a glyph reads as the
/// button that does that action — so a state is said in words.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlaylistStatus {
    /// The state is not known yet: no word (#225: claim nothing).
    Unknown,
    /// SP-program's playlist: the wall shows it.
    OnProgram,
    /// Its pipeline decodes off program (a ▶ off air, a dub prepared).
    PlaysOffProgram,
    /// Its pipeline does not decode, off program.
    Paused,
    /// Nothing is loaded.
    Idle,
}

impl PlaylistStatus {
    /// The words the list shows ("" while the state is not known).
    pub fn label(self) -> &'static str {
        match self {
            PlaylistStatus::Unknown => "",
            PlaylistStatus::OnProgram => "NA PROGRAME",
            PlaylistStatus::PlaysOffProgram => "hrá mimo programu",
            PlaylistStatus::Paused => "pozastavené",
            PlaylistStatus::Idle => "nehrá",
        }
    }

    /// The row's `data-status` and its CSS class (`status-<code>`).
    pub fn code(self) -> &'static str {
        match self {
            PlaylistStatus::Unknown => "unknown",
            PlaylistStatus::OnProgram => "on_program",
            PlaylistStatus::PlaysOffProgram => "off_program",
            PlaylistStatus::Paused => "paused",
            PlaylistStatus::Idle => "idle",
        }
    }
}

/// #266: the playlist list's word for a playlist, from its WS state and
/// transport. "On program" is the Player badge's own rule
/// ([`player_program_badge`]: the WS `state == Playing`, and #229's retry
/// of SP-program's source), so a row and the Player's badge never
/// disagree. Off program the transport decides: decoding → "hrá mimo
/// programu", else "pozastavené"; `Idle` → "nehrá"; nothing until the state
/// is known.
pub fn playlist_status(
    state_known: bool,
    state: PlaybackState,
    transport: TransportState,
    retry_on_program: bool,
) -> PlaylistStatus {
    if !state_known {
        return PlaylistStatus::Unknown;
    }
    if player_program_badge(state_known, state, transport, retry_on_program).is_on_program() {
        return PlaylistStatus::OnProgram;
    }
    match (state, transport) {
        (PlaybackState::Idle, _) => PlaylistStatus::Idle,
        (_, TransportState::Playing) => PlaylistStatus::PlaysOffProgram,
        _ => PlaylistStatus::Paused,
    }
}

/// #266: the mobile `<select>`'s option: the playlist, its scene label and
/// its state in words (the name alone while the state is not known).
pub fn picker_option_text(name: &str, scene: &str, status: PlaylistStatus) -> String {
    match status {
        PlaylistStatus::Unknown => format!("{name} ({scene})"),
        _ => format!("{name} ({scene}) — {}", status.label()),
    }
}

/// #266: the preview slot's line for a paused playlist.
pub const PREVIEW_PAUSED: &str = "Náhľad sa zobrazí, keď playlist hrá — tento je pozastavený.";
/// #266: the preview slot's line for a playlist that plays nothing.
pub const PREVIEW_IDLE: &str = "Náhľad sa zobrazí, keď playlist hrá — tento nehrá.";
/// #279 P3a: the preview slot's line while its playlist decodes on the GPU.
pub const PREVIEW_GPU: &str = "Náhľad nedostupný pri GPU dekódovaní.";

/// #266: what the Player's live-preview slot may do for its playlist.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PreviewSlot {
    /// Not known yet: no state was told (#225), or the pipeline decodes and
    /// its song has not arrived. "Načítavam…".
    Pending,
    /// The pipeline DECODES a song (its own transport plays, #201 — on or off
    /// program, the dub prepared off program included): "▶ Živý náhľad" is
    /// offered.
    Offered,
    /// A song is loaded and the pipeline does not decode. No NEW preview: a
    /// paused pipeline offers the encoder no picture (#221 A1), ffmpeg never
    /// opens its inputs, no init segment comes, the `<video>` stays black
    /// (the owner's ytslow at PP). A preview already running keeps its last
    /// picture (`preview_view`).
    Paused,
    /// Nothing plays.
    Idle,
    /// #279 P3a: the pipeline decodes its song GPU-resident: its pictures
    /// stay in VRAM and reach no preview tap before P3b, so no preview is
    /// offered ([`gpu_preview`]).
    GpuDecoded,
}

impl PreviewSlot {
    /// The slot's line while it shows no preview and offers none.
    pub fn text(self) -> &'static str {
        match self {
            PreviewSlot::Pending => PENDING_TITLE,
            PreviewSlot::Offered => "",
            PreviewSlot::Paused => PREVIEW_PAUSED,
            PreviewSlot::Idle => PREVIEW_IDLE,
            PreviewSlot::GpuDecoded => PREVIEW_GPU,
        }
    }

    /// The operator's preview ends with its playlist's song: nothing plays
    /// any more, so a later song never starts an encoder by itself. Not
    /// while the state is unknown (a reconnect: the preview comes back by
    /// itself, #225) nor at a pause (it resumes with the song).
    pub fn ends_preview(self) -> bool {
        self == PreviewSlot::Idle
    }
}

/// #266: the ONE rule of the preview slot — a preview is offered only while
/// the pipeline decodes (`transport == Playing`) a song. It read the
/// scene-aware WS `state` (`Playing | WaitingForScene` + a song), so a PAUSED
/// playlist off program (`WaitingForScene`, transport `Paused`) offered a
/// preview that could only stay black.
pub fn preview_slot(
    state_known: bool,
    has_song: bool,
    state: PlaybackState,
    transport: TransportState,
) -> PreviewSlot {
    if !state_known {
        return PreviewSlot::Pending;
    }
    // The pipeline's OWN transport says whether it decodes (#201), on program
    // or off; the scene-aware `state` folds the program in.
    if transport == TransportState::Playing {
        return if has_song {
            PreviewSlot::Offered
        } else {
            PreviewSlot::Pending
        };
    }
    if has_song && state != PlaybackState::Idle {
        PreviewSlot::Paused
    } else {
        PreviewSlot::Idle
    }
}

/// #279 P3a: the slot of a playlist whose pipeline decodes on the GPU
/// (`gpu_decoded`, its `/api/v1/ndi/health` row): an offered preview reads
/// [`PreviewSlot::GpuDecoded`] (it would get no picture until P3b); every
/// other slot is as [`preview_slot`] said.
pub fn gpu_preview(slot: PreviewSlot, gpu_decoded: bool) -> PreviewSlot {
    match slot {
        PreviewSlot::Offered if gpu_decoded => PreviewSlot::GpuDecoded,
        other => other,
    }
}

/// #266: what the preview slot shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PreviewView {
    /// The live preview (`PreviewVideo`).
    Video,
    /// The "▶ Živý náhľad" start button.
    Start,
    /// The slot's line ([`PreviewSlot::text`]).
    Placeholder,
}

/// #266: the slot's view. `preview_on` = the operator started the preview
/// (and has not stopped it); `showing` = the slot shows it now. A NEW preview
/// mounts only where one is offered; a preview already showing stays through
/// a pause, holding its last picture (#221 A1 — `post-deploy-preview.spec.ts`
/// "pause freezes the preview" is the owner's path), and is never mounted
/// anew on a paused playlist (a reconnect while paused waits for the resume).
pub fn preview_view(slot: PreviewSlot, preview_on: bool, showing: bool) -> PreviewView {
    match slot {
        PreviewSlot::Offered if preview_on => PreviewView::Video,
        PreviewSlot::Offered => PreviewView::Start,
        PreviewSlot::Paused if preview_on && showing => PreviewView::Video,
        _ => PreviewView::Placeholder,
    }
}

/// #415: the web page the preview slot shows in place of the video: the one
/// the operator opened to prepare it, else the one that plays, once the
/// preview was started. `None`: the slot is as `view` says.
pub fn page_in_slot(view: PreviewView, opened: Option<i64>, playing: Option<i64>) -> Option<i64> {
    opened.or(playing.filter(|_| view == PreviewView::Video))
}

#[cfg(test)]
mod tests {
    use super::*;

    const PLAYING: TransportState = TransportState::Playing;
    const PAUSED: TransportState = TransportState::Paused;
    const IDLE: TransportState = TransportState::Idle;

    #[test]
    fn a_song_shows_whatever_else_is_known() {
        for known in [false, true] {
            for transport in [PLAYING, PAUSED, IDLE] {
                assert_eq!(
                    now_playing_view(known, true, transport),
                    NowPlayingView::Song
                );
            }
        }
    }

    #[test]
    fn nothing_plays_only_once_told_and_never_while_the_transport_plays() {
        // Told the state, no song, not decoding: nothing plays.
        assert_eq!(now_playing_view(true, false, PAUSED), NowPlayingView::Idle);
        assert_eq!(now_playing_view(true, false, IDLE), NowPlayingView::Idle);
        // Told it decodes, its song not arrived yet: pending, not idle.
        assert_eq!(
            now_playing_view(true, false, PLAYING),
            NowPlayingView::Pending
        );
        // Not told anything yet: pending, whatever the default transport.
        assert_eq!(
            now_playing_view(false, false, PAUSED),
            NowPlayingView::Pending
        );
        assert_eq!(
            now_playing_view(false, false, IDLE),
            NowPlayingView::Pending
        );
        assert_eq!(
            now_playing_view(false, false, PLAYING),
            NowPlayingView::Pending
        );
    }

    #[test]
    fn the_title_names_the_song_or_says_why_it_cannot() {
        assert_eq!(
            player_title(NowPlayingView::Song, "Song", "Artist"),
            "Song — Artist"
        );
        assert_eq!(player_title(NowPlayingView::Song, "Song", ""), "Song");
        // A song without a name still plays: never "Nič nehrá".
        assert_eq!(
            player_title(NowPlayingView::Song, "", "Artist"),
            "Bez názvu — Artist"
        );
        assert_eq!(player_title(NowPlayingView::Song, "", ""), "Bez názvu");
        // Pending / idle ignore any stale song text.
        assert_eq!(
            player_title(NowPlayingView::Pending, "Old", "Artist"),
            "Načítavam…"
        );
        assert_eq!(
            player_title(NowPlayingView::Idle, "Old", "Artist"),
            "Nič nehrá"
        );
    }

    #[test]
    fn the_state_label_is_neutral_until_the_state_is_known() {
        for state in [
            PlaybackState::Idle,
            PlaybackState::WaitingForScene,
            PlaybackState::Playing,
        ] {
            for transport in [PLAYING, PAUSED, IDLE] {
                assert_eq!(state_label(false, state, transport), "—");
            }
        }
        assert_eq!(state_label(true, PlaybackState::Playing, PLAYING), "Hrá");
        assert_eq!(state_label(true, PlaybackState::Idle, IDLE), "Nehrá");
        assert_eq!(
            state_label(true, PlaybackState::WaitingForScene, PLAYING),
            "Hrá mimo programu"
        );
        // #266: a paused pipeline off program is said as such (nothing waits
        // for a scene since #221 L4b).
        assert_eq!(
            state_label(true, PlaybackState::WaitingForScene, PAUSED),
            "Pozastavené (mimo programu)"
        );
    }

    #[test]
    fn the_badge_follows_the_ws_state_and_is_neutral_until_known() {
        assert_eq!(
            program_badge(false, PlaybackState::Playing),
            ProgramBadge::Unknown
        );
        assert_eq!(
            program_badge(true, PlaybackState::Playing),
            ProgramBadge::OnProgram
        );
        // Playing off program is WaitingForScene on the wire (#170).
        assert_eq!(
            program_badge(true, PlaybackState::WaitingForScene),
            ProgramBadge::OffProgram
        );
        assert_eq!(
            program_badge(true, PlaybackState::Idle),
            ProgramBadge::OffProgram
        );
        assert_eq!(ProgramBadge::Unknown.label(), "◌ —");
        assert_eq!(ProgramBadge::OnProgram.label(), "● Na programe");
        assert_eq!(ProgramBadge::OffProgram.label(), "○ Mimo programu");
    }

    #[test]
    fn the_toggle_claims_neither_until_the_state_is_known() {
        assert_eq!(play_pause(false, true), ("⏯", "Načítavam…"));
        assert_eq!(play_pause(false, false), ("⏯", "Načítavam…"));
        assert_eq!(play_pause(true, true), ("⏸ Pauza", "Pauza"));
        assert_eq!(play_pause(true, false), ("▶ Prehrať", "Prehrať"));
    }

    #[test]
    fn the_mode_select_shows_the_told_mode_only() {
        assert_eq!(mode_value(false, PlaybackMode::Loop), "");
        assert_eq!(mode_value(true, PlaybackMode::Loop), "loop");
        assert_eq!(mode_value(true, PlaybackMode::Single), "single");
        assert_eq!(mode_value(true, PlaybackMode::Continuous), "continuous");
    }

    /// #229: the seconds left round up, so the line never says "0 s" while
    /// the retry is still ahead; a due retry reads 0.
    #[test]
    fn the_retry_countdown_rounds_up_to_whole_seconds() {
        assert_eq!(retry_in_s(10_000), 10);
        assert_eq!(retry_in_s(4_001), 5, "a part of a second counts whole");
        assert_eq!(retry_in_s(4_000), 4);
        assert_eq!(retry_in_s(1), 1);
        assert_eq!(retry_in_s(0), 0, "due");
    }

    /// #229: while the retry waits the label says so, on or off program; a
    /// playlist told `Playing` keeps "Hrá", and with no retry the label is
    /// the usual one.
    #[test]
    fn the_state_label_says_the_playlist_waits_for_its_retry() {
        assert_eq!(
            player_state_label(true, PlaybackState::WaitingForScene, PAUSED, true),
            "Čaká na ďalší pokus"
        );
        assert_eq!(
            player_state_label(true, PlaybackState::Playing, PLAYING, true),
            "Hrá"
        );
        assert_eq!(
            player_state_label(true, PlaybackState::WaitingForScene, PLAYING, true),
            "Hrá mimo programu",
            "the retry's Play went out off program before the health row moved"
        );
        assert_eq!(
            player_state_label(true, PlaybackState::WaitingForScene, PAUSED, false),
            "Pozastavené (mimo programu)"
        );
        assert_eq!(
            player_state_label(false, PlaybackState::Idle, IDLE, false),
            "—"
        );
        assert_eq!(
            player_state_label(false, PlaybackState::WaitingForScene, PAUSED, true),
            "—",
            "until the state is known it claims nothing, a retry included"
        );
    }

    /// #229 follow-up (design record 6029071745, ROZHODNUTÉ 6029773698):
    /// with a retry pending, the badge for each WS state as the engine
    /// reports it (with the transport it comes with), for a retry of
    /// SP-program's source and one of a playlist off program, beside the
    /// label, which follows the same rule for any pending retry. The
    /// engine's pause after failed opens is `WaitingForScene` / `Paused`. A
    /// pipeline told it decodes keeps its own badge and label (on program
    /// "Hrá", off program "Hrá mimo programu").
    #[test]
    fn the_badge_says_on_program_while_a_retry_of_sp_program_s_source_waits() {
        // (state, transport, the badge for a retry of SP-program's source,
        // the label for any pending retry)
        let table = [
            (
                PlaybackState::Playing,
                PLAYING,
                ProgramBadge::OnProgram,
                "Hrá",
            ),
            (
                PlaybackState::WaitingForScene,
                PAUSED,
                ProgramBadge::OnProgramRetry,
                "Čaká na ďalší pokus",
            ),
            (
                PlaybackState::WaitingForScene,
                PLAYING,
                ProgramBadge::OffProgram,
                "Hrá mimo programu",
            ),
            (
                PlaybackState::Idle,
                IDLE,
                ProgramBadge::OnProgramRetry,
                "Čaká na ďalší pokus",
            ),
        ];
        for (state, transport, badge, label) in table {
            assert_eq!(
                player_program_badge(true, state, transport, true),
                badge,
                "{state:?} / {transport:?}, a retry of SP-program's source"
            );
            assert_eq!(
                player_program_badge(true, state, transport, false),
                program_badge(true, state),
                "{state:?} / {transport:?}: a retry off program, or none: \
                 the WS state's badge"
            );
            assert_eq!(
                player_state_label(true, state, transport, true),
                label,
                "{state:?} / {transport:?}: the label, for any pending retry"
            );
            for retry_on_program in [false, true] {
                assert_eq!(
                    player_program_badge(false, state, transport, retry_on_program),
                    ProgramBadge::Unknown,
                    "{state:?} / {transport:?}: nothing is claimed until the state is known"
                );
            }
        }
        // ROZHODNUTÉ 6029773698: a ▶ off program that waits for its retry
        // keeps "○ Mimo programu", its label "Čaká na ďalší pokus".
        assert_eq!(
            player_program_badge(true, PlaybackState::WaitingForScene, PAUSED, false),
            ProgramBadge::OffProgram
        );
        assert_eq!(
            player_state_label(true, PlaybackState::WaitingForScene, PAUSED, true),
            "Čaká na ďalší pokus"
        );
        assert_eq!(
            ProgramBadge::OnProgramRetry.label(),
            "● Na programe — čaká na ďalší pokus"
        );
    }

    /// Both on-program badges take the Player's `on` style: the retry one
    /// is on program too, only black.
    #[test]
    fn both_on_program_badges_take_the_on_style() {
        assert!(ProgramBadge::OnProgram.is_on_program());
        assert!(ProgramBadge::OnProgramRetry.is_on_program());
        assert!(!ProgramBadge::OffProgram.is_on_program());
        assert!(!ProgramBadge::Unknown.is_on_program());
    }

    #[test]
    fn the_open_failures_line_names_the_count_the_error_and_the_retry() {
        let mut failures = OpenFailures {
            count: 4,
            last_error: "No video: SetCurrentMediaType failed: No suitable transform".into(),
            retry_at_ms: Some(1_791_331_230_000),
            retry_in_ms: Some(29_500),
            on_program: true,
        };
        assert_eq!(
            open_failures_line(&failures),
            "Videá sa nedajú otvoriť (4×): No video: SetCurrentMediaType failed: \
             No suitable transform — ďalší pokus o 30 s"
        );
        failures.retry_at_ms = None;
        failures.retry_in_ms = None;
        assert_eq!(
            open_failures_line(&failures),
            "Videá sa nedajú otvoriť (4×): No video: SetCurrentMediaType failed: \
             No suitable transform",
            "no retry pending: no countdown"
        );
    }
}

#[cfg(test)]
#[path = "player_view_tests_status.rs"]
mod status_tests;
