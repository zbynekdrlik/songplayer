//! SongPlayer shared types and models.
//!
//! This crate is WASM-safe — no OS-specific dependencies.

pub mod ai_tasks; // #321: the text AI tasks, their provider and OpenRouter model settings
pub mod arena_offset; // #272: Arena's offset for the MAX sends, or `off`
pub mod asio_resampling; // #233: a running ASIO output's chips (the owner's resampling row)
pub mod audio_delay; // #289: an output's delay from the stamp (range, texts, settings keys)
pub mod audio_faults; // #257: the audio fault ledger's answer, the HealthBar segment, the panel's texts
pub mod audio_faults_timeline; // #257: the panel's timeline (buckets, bars, axis)
pub mod audio_fx; // #242: a playlist's own volume + parametric EQ (model, filters, curve)
pub mod audio_fx_profile; // #355: which set of playlist sounds plays (SNV own / PP copy)
pub mod audio_fx_send; // #278: the EQ panel's live sends (50 ms throttle, one in flight)
pub mod audio_fx_view; // #278: the EQ panel's view maths (drag, sliders, labels, grid, order)
pub mod audio_level;
pub mod audio_outputs;
pub mod audio_outputs_save; // #233 release review: the dashboard's save decisions
pub mod background_hold; // #230: a sp-90s press holds the background work 4 h / until sp-slow
pub mod blend;
pub mod clock_health;
pub mod config;
pub mod crash_restarts; // #414: the app's unplanned ends and the restart after them
pub mod dante_status; // #285: a running Dante output's chips and reasons
pub mod data_size; // #261: the data dir's size on the status, Nastavenia's line
pub mod fit;
pub mod genlock;
pub mod gpu_clocks; // #317: the GPU's clocks held while video plays (switch, status)
pub mod health;
pub mod lyrics;
pub mod lyrics_follow;
pub mod lyrics_view; // #248: Texty's one filtered table (state, filter, counts)
pub mod metadata;
pub mod mixer_model;
pub mod models;
pub mod ndi_item; // #415: an NDI input as an item of a presentation
pub mod ndi_library; // #423: the closed NDI library or nstack
pub mod nv12;
pub mod output_gain; // #403: a gain per program output + NDI SP-program
pub mod playback;
pub mod player_view;
pub mod presentation_gain; // #389: one gain for every presentation, on top of its own
pub mod presentation_slideshow; // #378: a presentation's slideshow
pub mod presentation_trim;
pub mod presentation_view; // #362: the presentations page's view rules
pub mod preview_lag;
pub mod prod_env; // #233: the production environment's problems, status and health segment
pub mod program_ndi; // #357: SP-program's NDI listing, the HealthBar segment
pub mod program_refusal;
pub mod program_transition_save; // #405: a save sends the transition only when changed
pub mod query_param; // #256: the one whole-count query parse (hours, days)
pub mod rig; // #405: this PC's name on the rig (dcontroller's Map)
pub mod screen_share; // #360: the notebook screen share (wire, status, texts)
pub mod screen_share_airplay; // #364: the AirPlay receiver's settings
pub mod screen_share_rtsp; // #364: Android phones on the share
pub mod scrub; // #380: scrubbing in the shared Player (pictures, pointer, keys)
pub mod seek_model;
pub mod shell; // #248: the shared shell (cut groups, health short names)
pub mod song_block; // #265: the per-node song block list (the /blok page, the wall title)
pub mod status_chip;
pub mod ui_usage; // #256: the dashboard's usage log (wire, client rules, summary, Nastavenia line)
pub mod upload_queue; // #377: the app's presentation upload queue (order, state, texts)
pub mod video_upgrade_view; // #223 S13: Nastavenia's view of the 4K upgrade
pub mod wall; // #259: the LED wall's state, problems, status and health segment
pub mod wall_clip; // #275: SongPlayer's clip on the wall (the fact and the health bar's note)
pub mod web_page; // #415: a web page as an item of a presentation (settings, limits, texts)
pub mod web_tls; // #404: the node's own HTTPS (settings, status, Nastavenia's texts)
pub mod ws;

#[cfg(test)]
mod tests {
    use super::*;

    // ---- PlaybackMode ----

    #[test]
    fn playback_mode_default_is_continuous() {
        assert_eq!(
            playback::PlaybackMode::default(),
            playback::PlaybackMode::Continuous
        );
    }

    #[test]
    fn playback_mode_as_str() {
        assert_eq!(playback::PlaybackMode::Continuous.as_str(), "continuous");
        assert_eq!(playback::PlaybackMode::Single.as_str(), "single");
        assert_eq!(playback::PlaybackMode::Loop.as_str(), "loop");
    }

    #[test]
    fn playback_mode_from_str_lossy_valid() {
        assert_eq!(
            playback::PlaybackMode::from_str_lossy("continuous"),
            playback::PlaybackMode::Continuous,
        );
        assert_eq!(
            playback::PlaybackMode::from_str_lossy("SINGLE"),
            playback::PlaybackMode::Single,
        );
        assert_eq!(
            playback::PlaybackMode::from_str_lossy("Loop"),
            playback::PlaybackMode::Loop,
        );
    }

    #[test]
    fn playback_mode_from_str_lossy_garbage_returns_continuous() {
        assert_eq!(
            playback::PlaybackMode::from_str_lossy("garbage"),
            playback::PlaybackMode::Continuous,
        );
        assert_eq!(
            playback::PlaybackMode::from_str_lossy(""),
            playback::PlaybackMode::Continuous,
        );
        assert_eq!(
            playback::PlaybackMode::from_str_lossy("repeat"),
            playback::PlaybackMode::Continuous,
        );
    }

    #[test]
    fn playback_mode_parse_knows_the_three_names_and_nothing_else() {
        assert_eq!(
            playback::PlaybackMode::parse("continuous"),
            Some(playback::PlaybackMode::Continuous),
        );
        assert_eq!(
            playback::PlaybackMode::parse("SINGLE"),
            Some(playback::PlaybackMode::Single),
        );
        assert_eq!(
            playback::PlaybackMode::parse("Loop"),
            Some(playback::PlaybackMode::Loop),
        );
        // An unknown value is not the default: the caller decides (#225).
        assert_eq!(playback::PlaybackMode::parse("garbage"), None);
        assert_eq!(playback::PlaybackMode::parse(""), None);
        assert_eq!(playback::PlaybackMode::parse("repeat"), None);
    }

    #[test]
    fn playback_mode_serde_roundtrip() {
        for mode in [
            playback::PlaybackMode::Continuous,
            playback::PlaybackMode::Single,
            playback::PlaybackMode::Loop,
        ] {
            let json = serde_json::to_string(&mode).unwrap();
            let back: playback::PlaybackMode = serde_json::from_str(&json).unwrap();
            assert_eq!(mode, back);
        }
    }

    // ---- PlaybackState ----

    #[test]
    fn playback_state_default_is_idle() {
        assert_eq!(
            playback::PlaybackState::default(),
            playback::PlaybackState::Idle
        );
    }

    #[test]
    fn playback_state_serde_roundtrip() {
        for state in [
            playback::PlaybackState::Idle,
            playback::PlaybackState::WaitingForScene,
            playback::PlaybackState::Playing,
        ] {
            let json = serde_json::to_string(&state).unwrap();
            let back: playback::PlaybackState = serde_json::from_str(&json).unwrap();
            assert_eq!(state, back);
        }
    }

    // ---- MetadataSource ----

    #[test]
    fn metadata_source_as_str() {
        assert_eq!(metadata::MetadataSource::Gemini.as_str(), "gemini");
        assert_eq!(metadata::MetadataSource::Regex.as_str(), "regex");
    }

    #[test]
    fn metadata_source_serde_roundtrip() {
        for src in [
            metadata::MetadataSource::Gemini,
            metadata::MetadataSource::Regex,
        ] {
            let json = serde_json::to_string(&src).unwrap();
            let back: metadata::MetadataSource = serde_json::from_str(&json).unwrap();
            assert_eq!(src, back);
        }
    }

    // ---- VideoMetadata ----

    #[test]
    fn video_metadata_serde_roundtrip() {
        let meta = metadata::VideoMetadata {
            song: "Bohemian Rhapsody".into(),
            artist: "Queen".into(),
            source: metadata::MetadataSource::Gemini,
            gemini_failed: false,
        };
        let json = serde_json::to_string(&meta).unwrap();
        let back: metadata::VideoMetadata = serde_json::from_str(&json).unwrap();
        assert_eq!(meta, back);
    }

    // ---- Models ----

    #[test]
    fn playlist_serde_roundtrip() {
        let p = models::Playlist {
            id: 1,
            name: "Test".into(),
            youtube_url: "https://youtube.com/playlist?list=PLxyz".into(),
            ndi_output_name: "SP-test".into(),
            playback_mode: "continuous".into(),
            is_active: true,
            created_at: None,
            updated_at: None,
            karaoke_enabled: true,
            kind: "youtube".into(),
            current_position: 0,
        };
        let json = serde_json::to_string(&p).unwrap();
        let back: models::Playlist = serde_json::from_str(&json).unwrap();
        assert_eq!(p, back);
    }

    #[test]
    fn video_serde_roundtrip() {
        let v = models::Video {
            id: 42,
            playlist_id: 1,
            youtube_id: "dQw4w9WgXcQ".into(),
            title: "Never Gonna Give You Up".into(),
            song: Some("Never Gonna Give You Up".into()),
            artist: Some("Rick Astley".into()),
            duration_ms: Some(213000),
            cached: true,
            normalized: true,
            gemini_failed: false,
            suppress_resolume_en: false,
            spotify_track_id: None,
            download_attempts: 0,
            last_download_error: None,
            stems_state: None,
            dub_requested: false,
            dub_status: None,
            video_width: Some(3840),
            video_height: Some(2160),
        };
        let json = serde_json::to_string(&v).unwrap();
        let back: models::Video = serde_json::from_str(&json).unwrap();
        assert_eq!(v, back);
    }

    #[test]
    fn play_history_entry_serde_roundtrip() {
        let e = models::PlayHistoryEntry {
            id: 1,
            video_id: 42,
            playlist_id: 1,
            played_at: "2026-04-06T12:00:00Z".into(),
        };
        let json = serde_json::to_string(&e).unwrap();
        let back: models::PlayHistoryEntry = serde_json::from_str(&json).unwrap();
        assert_eq!(e, back);
    }

    #[test]
    fn setting_serde_roundtrip() {
        let s = models::Setting {
            key: "obs_websocket_url".into(),
            value: "ws://127.0.0.1:4455".into(),
        };
        let json = serde_json::to_string(&s).unwrap();
        let back: models::Setting = serde_json::from_str(&json).unwrap();
        assert_eq!(s, back);
    }

    #[test]
    fn resolume_host_serde_roundtrip() {
        let h = models::ResolumeHost {
            id: 1,
            label: "Main".into(),
            host: "192.168.1.10".into(),
            port: 7000,
            is_enabled: true,
            created_at: None,
        };
        let json = serde_json::to_string(&h).unwrap();
        let back: models::ResolumeHost = serde_json::from_str(&json).unwrap();
        assert_eq!(h, back);
    }

    // ---- WebSocket messages ----

    #[test]
    fn client_msg_serde_roundtrip() {
        let messages = vec![
            ws::ClientMsg::Play { playlist_id: 1 },
            ws::ClientMsg::Pause { playlist_id: 2 },
            ws::ClientMsg::Skip { playlist_id: 3 },
            ws::ClientMsg::Previous { playlist_id: 4 },
            ws::ClientMsg::SetMode {
                playlist_id: 1,
                mode: playback::PlaybackMode::Loop,
            },
            ws::ClientMsg::SyncPlaylist { playlist_id: 1 },
            ws::ClientMsg::Ping,
        ];
        for msg in messages {
            let json = serde_json::to_string(&msg).unwrap();
            let back: ws::ClientMsg = serde_json::from_str(&json).unwrap();
            assert_eq!(msg, back);
        }
    }

    #[test]
    fn server_msg_serde_roundtrip() {
        let messages: Vec<ws::ServerMsg> = vec![
            ws::ServerMsg::NowPlaying {
                playlist_id: 1,
                video_id: 42,
                song: "Song".into(),
                artist: "Artist".into(),
                position_ms: 5000,
                duration_ms: 200000,
            },
            ws::ServerMsg::PlaybackStateChanged {
                playlist_id: 1,
                state: playback::PlaybackState::Playing,
                mode: playback::PlaybackMode::Continuous,
                transport: playback::TransportState::Playing,
            },
            ws::ServerMsg::QueueUpdate {
                playlist_id: 1,
                video_count: 10,
                cached_count: 5,
            },
            ws::ServerMsg::DownloadProgress {
                playlist_id: 1,
                youtube_id: "abc123".into(),
                title: "Video Title".into(),
                progress_pct: 45.5,
                stage: "downloading".into(),
            },
            ws::ServerMsg::ObsStatus {
                connected: true,
                active_scene: Some("Main".into()),
            },
            ws::ServerMsg::ObsStatus {
                connected: false,
                active_scene: None,
            },
            ws::ServerMsg::ResolumeStatus {
                host_id: 1,
                connected: true,
            },
            ws::ServerMsg::ToolsStatus {
                ytdlp_available: true,
                ffmpeg_available: true,
                ytdlp_version: Some("2025.01.15".into()),
                js_runtime_ok: true,
                deno_version: Some("2.9.7".into()),
            },
            ws::ServerMsg::ToolsStatus {
                ytdlp_available: false,
                ffmpeg_available: false,
                ytdlp_version: None,
                js_runtime_ok: false,
                deno_version: None,
            },
            ws::ServerMsg::Error {
                message: "something went wrong".into(),
            },
            ws::ServerMsg::Pong,
        ];
        for msg in messages {
            let json = serde_json::to_string(&msg).unwrap();
            let back: ws::ServerMsg = serde_json::from_str(&json).unwrap();
            assert_eq!(msg, back);
        }
    }

    #[test]
    fn client_msg_json_has_tag_format() {
        let msg = ws::ClientMsg::Play { playlist_id: 1 };
        let json: serde_json::Value = serde_json::to_value(&msg).unwrap();
        assert_eq!(json["type"], "Play");
        assert_eq!(json["data"]["playlist_id"], 1);
    }

    #[test]
    fn server_msg_pong_has_tag_format() {
        let msg = ws::ServerMsg::Pong;
        let json = serde_json::to_string(&msg).unwrap();
        assert!(json.contains("Pong"));
    }

    // ---- Config constants ----

    #[test]
    fn config_defaults_are_sensible() {
        assert_eq!(config::DEFAULT_API_PORT, 8920);
        assert_eq!(config::DEFAULT_MAX_RESOLUTION, 2160);
        assert_eq!(config::DEFAULT_MAX_RESOLUTION_SOFTWARE, 1440);
        // config::VERSION comes from env!("CARGO_PKG_VERSION") so it is
        // guaranteed non-empty at compile time — no runtime check needed.
        assert!(config::DEFAULT_OBS_WEBSOCKET_URL.starts_with("ws://"));
    }
}
