//! The program bus's persisted source (#209) and held sound (#450): the setting, the one cut
//! path and the startup restore. A child of `program_bus.rs` (1000-line
//! cap); it reaches the bus's `cut_serial`.

use sqlx::SqlitePool;
use tracing::{info, warn};

use super::{Change, ProgramBus, ProgramStatus, SETTING_PROGRAM_SOUND, SETTING_PROGRAM_SOURCE};
use crate::db::models::{get_setting, set_setting};
use crate::playback::fleet_shift::timeline_now_100ns;

/// Persist what `change` selects FIRST, then switch the program (a failed
/// write switches nothing) and publish it as on air (#221). The one switch
/// path of `POST /api/v1/program/cut`; two switches never interleave, so what
/// is persisted is always what is on program.
pub async fn persist_and_change(
    pool: &SqlitePool,
    bus: &ProgramBus,
    change: Change,
) -> Result<ProgramStatus, sqlx::Error> {
    let _serial = bus.cut_serial.lock().await;
    let sound = change.sound.map(|pid| pid.to_string()).unwrap_or_default();
    set_setting(pool, SETTING_PROGRAM_SOUND, &sound).await?;
    if let Some((source, _)) = &change.picture {
        set_setting(pool, SETTING_PROGRAM_SOURCE, &source.to_string()).await?;
    }
    Ok(bus.change(change, timeline_now_100ns())) // #224 part 2: the stamps' timeline
}

/// [`persist_and_change`] of an ordinary cut: the picture and its sound.
pub async fn persist_and_cut(
    pool: &SqlitePool,
    bus: &ProgramBus,
    pid: i64,
    scene: Option<&str>,
) -> Result<ProgramStatus, sqlx::Error> {
    let picture = Some((pid, scene.map(str::to_string)));
    let change = Change {
        picture,
        sound: None,
    };
    persist_and_change(pool, bus, change).await
}

/// #450: the source of the sound held before the start; `None` when none
/// was, when the setting cannot be read, and when that playlist can no
/// longer go on program (the sound then follows the picture).
async fn restored_sound(pool: &SqlitePool) -> Option<i64> {
    let raw = get_setting(pool, SETTING_PROGRAM_SOUND)
        .await
        .inspect_err(|e| warn!(%e, "program bus: reading the persisted sound failed"))
        .ok()??;
    let pid = raw
        .trim()
        .parse::<i64>()
        .ok()
        .filter(|pid| !pid.is_negative())?;
    crate::playback::scene_catalog::scene_of_source(pool, pid)
        .await
        .map(|_| pid)
}

/// Restore the persisted program source into `bus` (startup). Returns the
/// restored source id; a missing or unreadable setting leaves the program on
/// its standby pair, and so does an id that is neither a playlist's nor
/// Blank's: the screen share (#360: nobody shares at a start) or no source at
/// all. #221: published as on air with the playlist's catalog scene
/// (`scene_catalog::scene_of_source`).
pub async fn restore_selected_source(pool: &SqlitePool, bus: &ProgramBus) -> Option<i64> {
    let raw = match get_setting(pool, SETTING_PROGRAM_SOURCE).await {
        Ok(v) => v?,
        Err(e) => {
            warn!(%e, "program bus: reading the persisted source failed");
            return None;
        }
    };
    let pid = match raw.trim().parse::<i64>() {
        Ok(pid) => pid,
        Err(e) => {
            warn!(%e, raw = %raw, "program bus: persisted source is not a source id");
            return None;
        }
    };
    if pid <= 0 && pid != sp_core::config::PROGRAM_BLANK_ID {
        warn!(
            source = pid,
            "program bus: the persisted source is not one a start can show — not restored"
        );
        return None;
    }
    let scene = crate::playback::scene_catalog::scene_of_source(pool, pid).await;
    let sound = restored_sound(pool).await;
    bus.select_initial_with(pid, scene.as_deref(), sound);
    info!(source = pid, scene = ?scene, ?sound, "program bus: restored the selected source");
    Some(pid)
}
