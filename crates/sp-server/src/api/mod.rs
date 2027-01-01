//! HTTP API and WebSocket — Axum router, REST endpoints, and dashboard WebSocket.

pub mod ai_openrouter; // #321: the OpenRouter probe + the translation A/B
pub mod audio; // #233: GET /api/v1/audio/asio-drivers (the ASIO driver list)
pub mod audio_faults; // #257: GET /api/v1/audio/faults (the audio fault ledger)
pub mod blocked; // #265: GET/POST /api/v1/blocked + DELETE /api/v1/blocked/{youtube_id}
pub mod compression; // #387: gzip for the API's JSON answers (a 1 Mb/s link)
pub mod control_ws; // #410: GET /api/v1/control/ws (the program pushed to a controller)
pub mod dabing; // #180 dubbing D1
pub mod dabing_probe; // #232 unit 2: POST /api/v1/dabing/probe (the live Live Translate gate)
pub mod diag; // #223 S0: POST /api/v1/diag/decode-bench
pub mod live;
pub mod lyrics;
pub mod lyrics_catalog;
pub mod lyrics_g35t; // #144: POST /api/v1/lyrics/g35t/probe (the live g35t gate)
pub mod metadata; // #136: status.metadata + POST /api/v1/metadata/probe
pub mod mix; // #184 round G — the ONE live mixer console
pub mod mix_apply; // #184 live-first mix apply seam
pub mod ndi_runtime; // #357: POST /api/v1/program/ndi-reinit + GET …/ndi-runtime (live A/B)
pub mod playlist_audio; // #242: GET/PUT /api/v1/playlists/{id}/audio (own volume + EQ)
pub mod presentations; // #362: /api/v1/presentations
pub mod preview;
pub mod program; // #209 program bus: GET /api/v1/program + POST /api/v1/program/cut
pub mod routes;
pub mod routes_import; // #180 shared bare-URL import core
pub mod routes_mode; // #225 unit 2: a playlist's mode — the row first, then the engine
pub mod routes_seek; // #194 unified seek route
pub mod routes_status; // #221 L4b: /api/v1/status's program fields from SongPlayer's own program
pub mod screen_share; // #360: the screen share's WebSocket
pub mod scrub; // #380: the seek bar's pictures
pub mod settings; // #229: GET/PATCH /api/v1/settings (secrets masked)
pub mod stems;
pub mod test_item; // #228: /api/v1/test-item (camera-box's measurement clip as the test item)
pub mod ui_usage; // #256: POST /api/v1/ui-usage + GET /api/v1/ui-usage/summary (the usage log)
pub mod video_upgrade; // #223 S11: POST /api/v1/video-upgrade (one song's in-place upgrade)
pub mod videos;
pub mod wall_text_ws; // #451: GET /api/v1/wall/text/ws (the words on the wall)
pub mod web_page_files; // #415: a file for a page that asks for one
pub mod web_page_view; // #415: a page live in the operator's browser
pub mod web_pages; // #415: the loaded web pages: status, open, input
pub mod websocket;
pub mod youtube_probe; // #232: POST /api/v1/youtube/probe (the live YouTube gate)

use std::path::PathBuf;

use axum::Router;
use tower_http::cors::CorsLayer;
use tower_http::services::{ServeDir, ServeFile};

use crate::AppState;

/// Build the Axum router with all API routes.
///
/// If `dist_dir` is provided, serves the WASM frontend as a SPA fallback.
pub fn router(state: AppState, dist_dir: Option<PathBuf>) -> Router {
    let mut app = Router::new()
        // Playlists
        .route(
            "/api/v1/playlists",
            axum::routing::get(routes::list_playlists).post(routes::create_playlist),
        )
        .route(
            "/api/v1/playlists/{id}",
            axum::routing::get(routes::get_playlist)
                .put(routes::update_playlist)
                .delete(routes::delete_playlist),
        )
        .route(
            "/api/v1/playlists/{id}/sync",
            axum::routing::post(routes::sync_playlist),
        )
        .route(
            "/api/v1/playlists/{id}/audio",
            axum::routing::get(playlist_audio::get_playlist_audio)
                .put(playlist_audio::put_playlist_audio),
        )
        .route(
            "/api/v1/playlists/{id}/videos",
            axum::routing::get(videos::list_videos),
        )
        .route(
            "/api/v1/videos/{id}",
            axum::routing::patch(routes::patch_video),
        )
        .route(
            "/api/v1/videos/import",
            axum::routing::post(routes::import_video),
        )
        // #380: the seek bar's pictures, of any video
        .route(
            "/api/v1/videos/{id}/scrub/{strip}",
            axum::routing::get(scrub::strip),
        )
        .route(
            "/api/v1/videos/{id}/scrub/at/{ms}",
            axum::routing::get(scrub::at),
        )
        // #180 dubbing D1 — Dabing section + per-video dub toggle/mixer.
        .route("/api/v1/dabing", axum::routing::get(dabing::get_dabing))
        .route(
            "/api/v1/dabing/import",
            axum::routing::post(dabing::import_dabing),
        )
        // #232 unit 2: one short real Gemini Live Translate dub (the post-deploy gate)
        .route(
            "/api/v1/dabing/probe",
            axum::routing::post(dabing_probe::probe),
        )
        .route(
            "/api/v1/videos/{id}/dub",
            axum::routing::patch(dabing::patch_dub),
        )
        // Playback
        .route(
            "/api/v1/playback/{playlist_id}/play",
            axum::routing::post(routes::play),
        )
        .route(
            "/api/v1/playback/{playlist_id}/pause",
            axum::routing::post(routes::pause),
        )
        .route(
            "/api/v1/playback/{playlist_id}/skip",
            axum::routing::post(routes::skip),
        )
        .route(
            "/api/v1/playback/{playlist_id}/previous",
            axum::routing::post(routes::previous),
        )
        .route(
            "/api/v1/playback/{playlist_id}/mode",
            axum::routing::put(routes_mode::set_mode),
        )
        // #194: unified seek — same playback family as play/pause/skip/mode.
        .route(
            "/api/v1/playback/{playlist_id}/seek",
            axum::routing::post(routes_seek::post_seek),
        )
        // #15 part 2: live low-res video preview of the currently-playing song.
        .route(
            "/api/v1/playback/{playlist_id}/preview.jpg",
            axum::routing::get(preview::get_playback_preview),
        )
        // #178: live A/V preview STREAM (fragmented MP4 over WebSocket → MSE).
        .route(
            "/api/v1/playback/{playlist_id}/preview.ws",
            axum::routing::get(preview::get_playback_preview_ws),
        )
        // Settings
        .route(
            "/api/v1/settings",
            axum::routing::get(settings::get_settings).patch(settings::update_settings),
        )
        // #184 round G — the ONE global live mixer console (GET faders + now-
        // playing stems; PATCH any subset of the three faders).
        .route(
            "/api/v1/mix",
            axum::routing::get(mix::get_mix).patch(mix::patch_mix),
        )
        // #177: operator re-enqueue of a song for stem separation.
        .route(
            "/api/v1/stems/{video_id}/enqueue",
            axum::routing::post(stems::enqueue),
        )
        // Status
        .route("/api/v1/status", axum::routing::get(routes::status))
        // #230: the background hold (a sp-90s press → no new background job)
        .route(
            "/api/v1/background-hold",
            axum::routing::get(routes_status::background_hold),
        )
        // #233: the production environment (edition, Defender, firewall)
        .route(
            "/api/v1/environment",
            axum::routing::get(routes_status::environment),
        )
        // #259: the LED wall report (Arena's own output setup vs the box)
        .route("/api/v1/wall", axum::routing::get(routes_status::wall))
        .route(
            "/api/v1/crash-restarts",
            axum::routing::get(crate::crash_restarts::get),
        )
        // #256: the dashboard's usage log (its batches, and their summary)
        .route(
            "/api/v1/blocked",
            axum::routing::get(blocked::list_blocked).post(blocked::block_song),
        )
        .route(
            "/api/v1/blocked/{youtube_id}",
            axum::routing::delete(blocked::unblock_song),
        )
        .route(
            "/api/v1/ui-usage",
            axum::routing::post(ui_usage::post_ui_usage),
        )
        .route(
            "/api/v1/ui-usage/summary",
            axum::routing::get(ui_usage::get_ui_usage_summary),
        )
        // #136: run each metadata provider of the production chain on one video
        .route(
            "/api/v1/metadata/probe",
            axum::routing::post(metadata::probe),
        )
        // #223 S0: what one picture costs the real video decoder, on a sample
        // in `<data dir>/bench/`.
        .route(
            "/api/v1/diag/decode-bench",
            axum::routing::post(diag::post_decode_bench),
        )
        // #228: the local test item (camera-box's measurement clip): its ids,
        // its import from the sample dir, its start from 0 and its stop.
        .route(
            "/api/v1/test-item",
            axum::routing::get(test_item::get_test_item),
        )
        .route(
            "/api/v1/test-item/import",
            axum::routing::post(test_item::post_import),
        )
        .route(
            "/api/v1/test-item/start",
            axum::routing::post(test_item::post_start),
        )
        .route(
            "/api/v1/test-item/stop",
            axum::routing::post(test_item::post_stop),
        )
        // Resolume hosts
        .route(
            "/api/v1/resolume/hosts",
            axum::routing::get(routes::list_resolume_hosts).post(routes::add_resolume_host),
        )
        .route(
            "/api/v1/resolume/hosts/{id}",
            axum::routing::delete(routes::delete_resolume_host),
        )
        .route(
            "/api/v1/resolume/health",
            axum::routing::get(routes::get_resolume_health),
        )
        .route(
            "/api/v1/ndi/health",
            axum::routing::get(routes::get_ndi_health),
        )
        // #209: the program bus — SongPlayer's own NDI `SP-program` (master switcher).
        .route("/api/v1/program", axum::routing::get(program::get_program))
        // #410: the program's state pushed to a controller (Companion).
        .route(
            "/api/v1/control/ws",
            axum::routing::get(control_ws::control_ws),
        )
        .route(
            "/api/v1/wall/text/ws",
            axum::routing::get(wall_text_ws::wall_text_ws),
        )
        .route(
            "/api/v1/program/cut",
            axum::routing::post(program::post_program_cut),
        )
        // #147: the SP-program sender's per-boundary trace, by UTC window.
        .route(
            "/api/v1/program/trace",
            axum::routing::get(program::get_program_trace),
        )
        // #228: the 911014 burn on SP-program (in memory, default off).
        .route(
            "/api/v1/program/burn",
            axum::routing::post(program::post_program_burn),
        )
        // #407: NDI SP-program with or without its alpha (in memory, default on).
        .route(
            "/api/v1/program/ndi-alpha",
            axum::routing::post(program::post_program_ndi_alpha),
        )
        // #357: one re-init of the NDI runtime, for the live A/B (never automatic).
        .route(
            "/api/v1/program/ndi-reinit",
            axum::routing::post(ndi_runtime::post_ndi_reinit),
        )
        .route(
            "/api/v1/program/ndi-runtime",
            axum::routing::get(ndi_runtime::get_ndi_runtime),
        )
        // #243: a deploy quiesces the Spout senders before it kills SongPlayer.
        .route(
            "/api/v1/program/spout/quiesce",
            axum::routing::post(program::post_spout_quiesce),
        )
        // #233: the registered ASIO drivers (an ASIO output's driver list).
        .route(
            "/api/v1/audio/asio-drivers",
            axum::routing::get(audio::get_asio_drivers),
        )
        // #257: every audio path's faults over the last N hours (the ledger).
        .route(
            "/api/v1/audio/faults",
            axum::routing::get(audio_faults::get_audio_faults),
        )
        // Lyrics
        .route(
            "/api/v1/videos/{id}/lyrics",
            axum::routing::get(routes::get_video_lyrics),
        )
        .route(
            "/api/v1/lyrics/status",
            axum::routing::get(routes::get_lyrics_status),
        )
        .route(
            "/api/v1/lyrics/queue",
            axum::routing::get(lyrics::get_queue),
        )
        .route(
            "/api/v1/lyrics/songs",
            axum::routing::get(lyrics::list_songs),
        )
        .route(
            "/api/v1/lyrics/songs/{video_id}",
            axum::routing::get(lyrics::get_song_detail),
        )
        .route(
            "/api/v1/lyrics/songs/{video_id}/reference-feedback",
            axum::routing::post(lyrics::post_reference_feedback),
        )
        .route(
            "/api/v1/lyrics/songs/{video_id}/reference",
            axum::routing::post(lyrics::post_set_reference),
        )
        .route(
            "/api/v1/lyrics/songs/{video_id}/translation-gender",
            axum::routing::patch(lyrics::patch_translation_gender),
        )
        .route(
            "/api/v1/lyrics/reprocess",
            axum::routing::post(lyrics::post_reprocess),
        )
        .route(
            "/api/v1/lyrics/reprocess-all-stale",
            axum::routing::post(lyrics::post_reprocess_all_stale),
        )
        .route(
            "/api/v1/lyrics/clear-manual-queue",
            axum::routing::post(lyrics::post_clear_manual),
        )
        .route(
            "/api/v1/lyrics/reprocess-catalog-with-new-gate",
            axum::routing::post(lyrics_catalog::reprocess_catalog_with_new_gate),
        )
        .route(
            "/api/v1/lyrics/quarantine",
            axum::routing::post(lyrics::quarantine_lyrics),
        )
        .route(
            "/api/v1/lyrics/probe-sources",
            axum::routing::post(lyrics::post_probe_sources),
        )
        // #144: one short real Gemini 3.5 Transcribe request (the post-deploy gate)
        .route(
            "/api/v1/lyrics/g35t/probe",
            axum::routing::post(lyrics_g35t::probe),
        )
        // #232: the box's yt-dlp resolves one fixed video (the post-deploy gate)
        .route(
            "/api/v1/youtube/probe",
            axum::routing::post(youtube_probe::probe),
        )
        // #223 S11: one cached song's video upgraded in place (the pilot)
        .route(
            "/api/v1/video-upgrade",
            axum::routing::get(video_upgrade::status).post(video_upgrade::upgrade),
        )
        // #405: dcontroller's rig-service contract (`docs/rig-service.md`)
        .route("/api/status", axum::routing::get(crate::rig::get_status))
        .route(
            "/api/config",
            axum::routing::get(crate::rig::get_config)
                .put(crate::rig::put_config)
                .layer(axum::extract::DefaultBodyLimit::max(crate::rig::BODY_LIMIT)),
        )
        .route("/api/schema", axum::routing::get(crate::rig::get_schema))
        .route("/api/sources", axum::routing::get(crate::rig::get_sources))
        .route("/api/state", axum::routing::put(crate::rig::put_state))
        // WebSocket
        // #360: the notebook screen share (source -3).
        .route(
            "/api/v1/share/ws",
            axum::routing::get(screen_share::get_share_ws),
        )
        .route("/api/v1/ws", axum::routing::get(websocket::ws_handler))
        // #321: the OpenRouter text path's live gate and the translation A/B
        .route(
            "/api/v1/ai/openrouter/probe",
            axum::routing::post(ai_openrouter::probe),
        )
        .route(
            "/api/v1/ai/translate-ab",
            axum::routing::get(ai_openrouter::ab_status).post(ai_openrouter::ab_start),
        )
        // Custom playlist set list + click-to-play.
        .route(
            "/api/v1/playlists/{id}/items",
            axum::routing::get(live::get_items).post(live::post_add_item),
        )
        .route(
            "/api/v1/playlists/{id}/items/{video_id}",
            axum::routing::delete(live::delete_item),
        )
        .route(
            "/api/v1/playlists/{id}/items/{video_id}/move",
            axum::routing::post(live::post_move_item),
        )
        .route(
            "/api/v1/playlists/{id}/play-video",
            axum::routing::post(live::post_play_video),
        )
        // #362: presentations (prepared images / videos / MP3s / YouTube)
        .route(
            "/api/v1/presentations",
            axum::routing::get(presentations::list).post(presentations::create),
        )
        .route(
            "/api/v1/presentations/{id}",
            axum::routing::get(presentations::get),
        )
        .route(
            "/api/v1/presentations/{id}/uploads",
            axum::routing::post(presentations::upload_start),
        )
        .route(
            "/api/v1/presentations/{id}/uploads/{uid}/{n}",
            axum::routing::put(presentations::upload_part).layer(
                axum::extract::DefaultBodyLimit::max(crate::presentation::upload::PART_BODY_LIMIT),
            ),
        )
        .route(
            "/api/v1/presentations/{id}/uploads/{uid}/done",
            axum::routing::post(presentations::upload_done),
        )
        .route(
            "/api/v1/presentations/{id}/youtube",
            axum::routing::post(presentations::add_youtube),
        )
        .route(
            // #415: a web page as an item
            "/api/v1/presentations/{id}/web-pages",
            axum::routing::post(presentations::add_web_page),
        )
        .route(
            "/api/v1/presentations/{id}/items/{item}/web-page",
            axum::routing::put(presentations::set_web_page),
        )
        .route(
            "/api/v1/presentations/{id}/items/{item}/web-page/open",
            axum::routing::post(web_pages::open),
        )
        .route(
            "/api/v1/presentations/{id}/items/{item}/web-page/input",
            axum::routing::post(web_pages::input),
        )
        .route(
            "/api/v1/presentations/{id}/items/{item}/web-page/files",
            axum::routing::post(web_page_files::upload),
        )
        .route(
            "/api/v1/presentations/{id}/items/{item}/web-page/view.ws",
            axum::routing::get(web_page_view::view),
        )
        .route(
            // #415: a computer over NDI as an item
            "/api/v1/presentations/{id}/ndi-inputs",
            axum::routing::post(presentations::add_ndi_input),
        )
        .route(
            "/api/v1/presentations/{id}/items/{item}/ndi-input",
            axum::routing::put(presentations::set_ndi_input),
        )
        .route(
            "/api/v1/ndi/sources",
            axum::routing::get(presentations::ndi_sources),
        )
        .route("/api/v1/web-pages", axum::routing::get(web_pages::status))
        .route(
            "/api/v1/web-pages/logout",
            axum::routing::post(web_pages::logout),
        )
        .route(
            "/api/v1/presentations/{id}/order",
            axum::routing::put(presentations::reorder),
        )
        .route(
            // #378: the slideshow (on, time a photo, crossfade, loop)
            "/api/v1/presentations/{id}/slideshow",
            axum::routing::put(presentations::set_slideshow),
        )
        .route(
            "/api/v1/presentations/{id}/items/{item}",
            axum::routing::patch(presentations::rename).delete(presentations::remove),
        )
        .route(
            "/api/v1/presentations/{id}/items/{item}/trim",
            axum::routing::put(presentations::set_trim),
        )
        .route(
            "/api/v1/presentations/{id}/items/{item}/fade",
            axum::routing::put(presentations::set_fade),
        )
        .route(
            "/api/v1/presentations/{id}/items/{item}/transition",
            axum::routing::put(presentations::set_transition),
        )
        .route(
            "/api/v1/presentations/{id}/items/{item}/end",
            axum::routing::put(presentations::set_end),
        )
        .route(
            "/api/v1/presentations/{id}/items/{item}/fit",
            axum::routing::put(presentations::set_fit),
        )
        .route(
            "/api/v1/presentations/{id}/items/{item}/thumb",
            axum::routing::get(presentations::thumb),
        )
        // Middleware
        .layer(compression::layer())
        .layer(CorsLayer::permissive())
        .with_state(state);

    // Serve WASM frontend as SPA if dist_dir is provided.
    if let Some(dist) = dist_dir {
        let index = dist.join("index.html");
        app = app.fallback_service(ServeDir::new(&dist).fallback(ServeFile::new(index)));
    }

    app
}
