//! #414: `sp-keeper.exe`: starts MediaPlayer again after an unplanned end.
//! MediaPlayer starts it (`sp_tauri_lib::run`); all of it lives in
//! `crates/sp-keeper` (tested there), this is only the entry point.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    std::process::exit(sp_keeper::run_main());
}
