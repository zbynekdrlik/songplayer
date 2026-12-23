//! The recorder's verdict: one JSON object on stdout and the exit code.

use serde::Serialize;

/// Faults listed one by one; the counts hold all of them.
pub const LISTED_FAULTS: usize = 40;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Side {
    Picture,
    Sound,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FaultKind {
    /// Nothing carries the slot's stamp.
    Missing,
    /// Fewer samples than the slot holds.
    Short,
    /// The slot's stamp came again.
    Doubled,
    /// The stamp is older than one before it.
    OutOfOrder,
    /// The stamp is no boundary of the 30 fps grid.
    OffGrid,
}

/// One fault, at its time on the recording's axis.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct Fault {
    pub t_s: f64,
    pub side: Side,
    pub kind: FaultKind,
}

/// Arrival minus stamp over a side's frames. For reading only: late frames
/// with right stamps are no fault here.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct Arrival {
    pub min_ms: f64,
    pub max_ms: f64,
}

impl Arrival {
    /// `before` widened by one frame that came `late_100ns` after its stamp.
    pub fn with(before: Option<Self>, late_100ns: i64) -> Self {
        let ms = late_100ns as f64 / 1e4;
        match before {
            None => Self {
                min_ms: ms,
                max_ms: ms,
            },
            Some(a) => Self {
                min_ms: a.min_ms.min(ms),
                max_ms: a.max_ms.max(ms),
            },
        }
    }
}

/// One side of a take.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
pub struct SideReport {
    pub frames: u64,
    pub missing: u64,
    pub short: u64,
    pub doubled: u64,
    pub out_of_order: u64,
    pub off_grid: u64,
    pub arrival: Option<Arrival>,
}

/// A step of the fleet clock inside the take: both sides' stamps jumped by it
/// and the frames went on arriving evenly.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct ClockStep {
    pub t_s: f64,
    pub ms: f64,
}

/// The faults no clock step explains.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Left {
    pub picture_missing: u64,
    pub sound_missing: u64,
    /// Of every other kind, both sides.
    pub other: u64,
}

impl Left {
    pub fn of(picture: &[(usize, FaultKind)], sound: &[(usize, FaultKind)]) -> Self {
        let missing = |side: &[(usize, FaultKind)]| {
            side.iter().filter(|f| f.1 == FaultKind::Missing).count() as u64
        };
        let (picture_missing, sound_missing) = (missing(picture), missing(sound));
        Self {
            picture_missing,
            sound_missing,
            other: (picture.len() + sound.len()) as u64 - picture_missing - sound_missing,
        }
    }
}

/// What the recorder's own side counted. The frames are from the connect on.
/// The losses are from the first picture and sound on, so the warm-up of the
/// connection explains no gap: `*_dropped` = the NDI receiver, because the
/// recorder did not take them in time; `queue_dropped` = pictures lost
/// because the downscale's queue was full. A gap without a loss here came
/// from the sender or the network.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Receiver {
    pub video_frames: i64,
    pub audio_frames: i64,
    pub video_dropped: i64,
    pub audio_dropped: i64,
    pub queue_dropped: i64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    /// Every slot of the take holds one picture and one whole sound block.
    Clean,
    /// Recorded, with stamp faults.
    Faults,
    /// Not recorded; `reason` says why.
    Failed,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Report {
    pub status: Status,
    pub reason: Option<String>,
    pub source: String,
    pub url: String,
    /// The subnet none of this process's own endpoints was ever seen in, and
    /// how often they were read.
    pub off_subnet: Option<String>,
    pub endpoint_reads: u32,
    pub start_100ns: Option<i64>,
    pub seconds: u32,
    pub picture: SideReport,
    pub sound: SideReport,
    pub receiver: Receiver,
    pub clock_steps: Vec<ClockStep>,
    pub left: Left,
    /// The first [`LISTED_FAULTS`].
    pub faults: Vec<Fault>,
}

impl Report {
    /// Nothing recorded yet.
    pub fn new(source: &str, url: &str, seconds: u32) -> Self {
        Self {
            status: Status::Failed,
            reason: None,
            source: source.into(),
            url: url.into(),
            off_subnet: None,
            endpoint_reads: 0,
            start_100ns: None,
            seconds,
            picture: SideReport::default(),
            sound: SideReport::default(),
            receiver: Receiver::default(),
            clock_steps: Vec::new(),
            left: Left::default(),
            faults: Vec::new(),
        }
    }

    /// The take could not be recorded.
    pub fn failed(mut self, reason: String) -> Self {
        self.status = Status::Failed;
        self.reason = Some(reason);
        self
    }

    /// The take is on its axis: clean, or with its faults.
    pub fn placed(mut self, placed: &crate::take::Placed) -> Self {
        self.start_100ns = Some(placed.start_100ns);
        self.picture = placed.picture_report;
        self.sound = placed.sound_report;
        self.clock_steps = placed.clock_steps.clone();
        self.left = placed.left;
        self.faults = placed.faults.iter().take(LISTED_FAULTS).copied().collect();
        if placed.faults.is_empty() {
            self.status = Status::Clean;
        } else {
            self.status = Status::Faults;
            self.reason = Some(format!("{} stamp faults", placed.faults.len()));
        }
        self
    }

    /// The process's exit code.
    pub fn exit_code(&self) -> u8 {
        match self.status {
            Status::Clean => 0,
            Status::Faults => 1,
            Status::Failed => 2,
        }
    }

    pub fn json(&self) -> String {
        serde_json::to_string(self).expect("a report of plain fields serializes")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::take::Placed;

    fn placed(faults: usize) -> Placed {
        Placed {
            start_100ns: 77,
            pictures: Vec::new(),
            sound: Vec::new(),
            channels: 2,
            picture_report: SideReport {
                frames: 5,
                ..SideReport::default()
            },
            sound_report: SideReport {
                frames: 6,
                ..SideReport::default()
            },
            faults: vec![
                Fault {
                    t_s: 1.5,
                    side: Side::Sound,
                    kind: FaultKind::OutOfOrder
                };
                faults
            ],
            clock_steps: vec![ClockStep {
                t_s: 1.5,
                ms: 260.3,
            }],
            left: Left {
                sound_missing: 3,
                ..Left::default()
            },
        }
    }

    #[test]
    fn a_take_with_no_fault_is_clean() {
        let r = Report::new("PC (SP-program)", "10.0.0.1:5961", 20).placed(&placed(0));
        assert_eq!((r.status, r.exit_code()), (Status::Clean, 0));
        assert_eq!((r.start_100ns, r.reason.clone()), (Some(77), None));
        assert_eq!((r.picture.frames, r.sound.frames), (5, 6));
    }

    #[test]
    fn faults_fail_the_take_and_the_list_is_bounded() {
        let r = Report::new("PC (SP-program)", "10.0.0.1:5961", 20).placed(&placed(41));
        assert_eq!((r.status, r.exit_code()), (Status::Faults, 1));
        assert_eq!(r.reason.as_deref(), Some("41 stamp faults"));
        assert_eq!(r.faults.len(), 40);
        let json: serde_json::Value = serde_json::from_str(&r.json()).unwrap();
        assert_eq!(json["status"], "faults");
        assert_eq!(
            json["faults"][0],
            serde_json::json!({"t_s": 1.5, "side": "sound", "kind": "out_of_order"})
        );
        assert_eq!(
            json["clock_steps"],
            serde_json::json!([{"t_s": 1.5, "ms": 260.3}])
        );
        assert_eq!(
            json["left"],
            serde_json::json!({"picture_missing": 0, "sound_missing": 3, "other": 0})
        );
        assert_eq!(json["receiver"]["queue_dropped"], 0);
    }

    #[test]
    fn what_no_clock_step_explains_is_counted_by_kind() {
        use FaultKind::{Doubled, Missing, OffGrid, Short};
        let left = Left::of(
            &[(0, Missing), (1, Doubled), (2, Missing)],
            &[(0, Missing), (3, Short), (4, OffGrid)],
        );
        let expected = Left {
            picture_missing: 2,
            sound_missing: 1,
            other: 3,
        };
        assert_eq!(left, expected);
    }

    #[test]
    fn a_failure_names_its_reason() {
        let r = Report::new("PC (SP-program)", "10.0.0.1:5961", 20).failed("no sound came".into());
        assert_eq!((r.status, r.exit_code()), (Status::Failed, 2));
        let json: serde_json::Value = serde_json::from_str(&r.json()).unwrap();
        assert_eq!(json["reason"], "no sound came");
        assert_eq!(json["source"], "PC (SP-program)");
        assert_eq!(json["url"], "10.0.0.1:5961");
        assert_eq!(json["seconds"], 20);
    }

    #[test]
    fn the_arrival_keeps_both_ends() {
        let a = Arrival::with(None, 330_000);
        assert_eq!((a.min_ms, a.max_ms), (33.0, 33.0));
        let a = Arrival::with(Some(a), 10_000);
        let a = Arrival::with(Some(a), 500_000);
        assert_eq!((a.min_ms, a.max_ms), (1.0, 50.0));
    }
}
