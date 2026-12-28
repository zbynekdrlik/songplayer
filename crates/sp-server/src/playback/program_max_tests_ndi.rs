//! #279: the `program-max` thread takes every boundary whatever the two
//! Spout switches say (NDI's picture is its readback), and MAX's hand-off
//! and size settings are read and applied.
//! Wired via `#[cfg(test)] #[path = "program_max_tests_ndi.rs"] mod tests_ndi;`
//! in `program_max_phase.rs`.

use sp_core::config::SpoutSend;

use super::{
    DEFAULT_MAX_SIZE, SETTING_PROGRAM_MAX_SIZE, apply_phase_settings, load_max_size,
    load_spout_send, program_max_size,
};
use crate::playback::program_max::{MaxJob, MaxNext, MaxOut};

fn black(stamp: i64) -> MaxJob {
    MaxJob::Black { stamp_100ns: stamp }
}

/// The stamp of the ready step's job (`try_next`: never a wait).
fn job_stamp(step: Option<MaxNext>) -> i64 {
    match step {
        Some(MaxNext::Job(job, _)) => job.stamp_100ns(),
        other => panic!("expected a job, got {other:?}"),
    }
}

/// #279 P5: NDI `SP-program`'s picture is the compositor's readback and
/// nothing else, so the compositor runs whatever the two Spout switches say:
/// with both off every boundary is still taken, a flip of either drops no
/// queued job, and MAX itself reads `off`.
#[test]
fn the_compositor_takes_every_boundary_with_both_spout_switches_off() {
    let max = MaxOut::new();
    let _consumer = max.attach();
    assert!(!max.set_enabled(false), "off is the start");
    assert!(!max.set_fhd_enabled(false));
    assert!(max.accepting(), "NDI wants the compositor");
    assert!(max.offer_with(|| black(1)));
    assert_eq!(max.status().state, "off", "MAX reads off");

    max.set_enabled(true);
    max.set_fhd_enabled(true);
    max.set_fhd_enabled(false);
    max.set_enabled(false);
    assert_eq!(max.queued(), 1, "the flips drop nothing");
    assert_eq!(job_stamp(max.try_next()), 1);
    assert!(max.try_next().is_none(), "it waits, it never releases");
}

async fn settings_pool() -> sqlx::SqlitePool {
    let pool = crate::db::create_memory_pool().await.unwrap();
    crate::db::run_migrations(&pool).await.unwrap();
    pool
}

/// #251 (19.10.2026): `program_max_spout_send` is read with MAX's other
/// settings and applied at once; unset is today's `synced`.
#[tokio::test]
async fn the_spout_hand_off_setting_is_read_and_applied_with_max_s() {
    use crate::db::models::set_setting;
    let pool = settings_pool().await;
    assert_eq!(load_spout_send(&pool).await.unwrap(), SpoutSend::Synced);
    let max = MaxOut::new();
    assert_eq!(max.spout_send(), SpoutSend::Synced, "before any read");
    set_setting(&pool, "program_max_spout_send", "release_then_wait")
        .await
        .unwrap();
    apply_phase_settings(&pool, &max).await;
    assert_eq!(max.spout_send(), SpoutSend::ReleaseThenWait, "applied");
    set_setting(&pool, "program_max_spout_send", "plain")
        .await
        .unwrap();
    apply_phase_settings(&pool, &max).await;
    assert_eq!(max.spout_send(), SpoutSend::Plain, "changed");
    set_setting(&pool, "program_max_spout_send", "")
        .await
        .unwrap();
    apply_phase_settings(&pool, &max).await;
    assert_eq!(max.spout_send(), SpoutSend::Synced, "and back");
}

/// #251 (19.10.2026): MAX's size is the canvas unless the setting names
/// `WxH` with each side even, the width 640..=3840 and the height
/// 360..=2160 (trimmed).
#[test]
fn the_max_size_is_the_canvas_unless_the_setting_names_another() {
    assert_eq!(SETTING_PROGRAM_MAX_SIZE, "program_max_size");
    assert_eq!(DEFAULT_MAX_SIZE, (3840, 2160));
    assert_eq!(program_max_size(None), (3840, 2160), "no setting");
    assert_eq!(program_max_size(Some("1920x1080")), (1920, 1080));
    assert_eq!(
        program_max_size(Some(" 2580x1080\n")),
        (2580, 1080),
        "trimmed"
    );
    assert_eq!(
        program_max_size(Some("640x360")),
        (640, 360),
        "the smallest"
    );
    assert_eq!(
        program_max_size(Some("3840x2160")),
        (3840, 2160),
        "the largest"
    );
    for other in [
        "",
        "1920",
        "1920x",
        "x1080",
        "1920X1080",
        "1920 x 1080",
        "-1920x1080",
        "638x360",
        "640x358",
        "3842x2160",
        "3840x2162",
        "1921x1080",
        "1920x1081",
        "1920x1080x2",
    ] {
        assert_eq!(program_max_size(Some(other)), (3840, 2160), "{other:?}");
    }
}

/// #251: `program_max_size` is read and applied with MAX's other settings.
#[tokio::test]
async fn the_max_size_setting_is_read_and_applied_with_max_s() {
    use crate::db::models::set_setting;
    let pool = settings_pool().await;
    assert_eq!(load_max_size(&pool).await.unwrap(), (3840, 2160));
    let max = MaxOut::new();
    assert_eq!(max.max_size(), (3840, 2160), "before any read");
    set_setting(&pool, "program_max_size", "1920x1080")
        .await
        .unwrap();
    apply_phase_settings(&pool, &max).await;
    assert_eq!(max.max_size(), (1920, 1080), "applied");
    assert_eq!((max.status().width, max.status().height), (1920, 1080));
    set_setting(&pool, "program_max_size", "").await.unwrap();
    apply_phase_settings(&pool, &max).await;
    assert_eq!(max.max_size(), (3840, 2160), "and back");
}
