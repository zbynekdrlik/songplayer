//! V54 (#410): the settings of the deleted #213 obs-websocket remote control
//! (`remote_ws_enabled`, `remote_ws_port`, `remote_ws_password`): Companion
//! controls SongPlayer through its HTTP API, nothing reads them. A settings
//! PATCH refuses them (`sp_core::config::checked_retired_remote`), so nothing
//! re-creates them.

pub(super) const MIGRATION_V54: &str = "
DELETE FROM settings
WHERE key IN ('remote_ws_enabled', 'remote_ws_port', 'remote_ws_password')
";

#[cfg(test)]
#[path = "mod_tests_v54.rs"]
mod tests;
