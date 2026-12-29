pub mod ai_task_settings; // #321 Nastavenia "Textové AI (OpenRouter)"
pub mod app_window; // #430 the file dialog of the app's own window
pub mod audio_faults; // #257 the audio fault history (HealthBar segment + panel)
pub mod audio_outputs; // #233 Nastavenia "Zvukové výstupy" (the output list)
pub mod dabing_list;
pub mod data_size_line; // #261 Nastavenia's line about the data dir's size
pub mod download_queue;
pub mod dub_toggle;
pub mod health_bar;
pub mod import_box;
pub mod live_catalog;
pub mod live_mixer;
pub mod live_setlist;
pub mod lyrics_queue_card;
pub mod lyrics_song_detail;
pub mod lyrics_song_row;
pub mod lyrics_view;
pub mod mixer;
pub mod mixer_channel;
pub mod ndi_health;
pub mod player;
pub mod playlist_audio; // #242 a playlist's own volume + EQ (#278: live, a real curve)
pub mod playlist_audio_band; // #278 one EQ band's card
pub mod playlist_audio_curve; // #278 the EQ's curve, grid and draggable handles
pub mod playlist_audio_profile; // #355 Nastavenia "Zvuk playlistov" (SNV own / PP's set)
pub mod playlist_card;
pub mod playlist_picker;
pub mod playlist_workspace;
pub mod presentation_gain_field; // #389 Nastavenia: one volume for every presentation
pub mod presentation_ndi; // #415 the editor of an NDI input item
pub mod presentation_slideshow; // #378 a presentation's slideshow row
pub mod presentation_trim; // #376 an item's start, end and fade
pub mod presentation_upload; // #362 a file sent in parts
pub mod presentation_view_data;
pub mod presentation_web; // #415 the editor of a web page item
pub mod preview_video;
pub mod program; // #379 the program for the whole app: one poll, one cut, one cut button
pub mod program_control; // #209 / #379 the program bar, on every page
pub mod program_ndi_gain_field; // #403 Nastavenia: NDI SP-program audio's own gain
pub mod resolume_hosts;
pub mod rig_machine_field; // #405 Nastavenia: this PC's name on the rig
pub mod scrub_picture; // #380 the pictures of scrubbing
pub mod seek_bar; // #380 the Player's seek row and keys
pub mod selection;
pub mod settings_cat;
pub mod settings_form;
pub mod share_airplay; // #364 the share page's AirPlay block
pub mod share_cast; // #429 the share page's Win+K / Android block
pub mod share_inbox; // #362 Android "Zdieľať → SongPlayer"
pub mod song_row;
pub mod state_block;
pub mod status_chips;
pub mod task_queue; // #376 an item's changes in order, then its tap
pub mod ui_usage_line; // #256 Nastavenia's line about the usage log
pub mod uploads; // #377 the app's upload queue + its top-bar indicator
pub mod video_list;
pub mod video_list_stems;
pub mod video_settings; // #223 S13 Nastavenia "Video: sťahovanie a 4K"
pub mod web_logout; // #415 Nastavenia: sign out of every web page
pub mod web_page_ask; // #415 what a page asks, over its picture
pub mod web_page_view;
pub mod web_tls_fields; // #404 Nastavenia: the node's own HTTPS (name, token, state)
