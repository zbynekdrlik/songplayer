//! #317: what SongPlayer and its GPU clock helper say to each other, one
//! JSON line each way per step (`link.rs` is SongPlayer's end, `helper.rs`
//! the helper's):
//!
//! - SongPlayer to the helper (its stdin): [`Inputs`], the switch and whether
//!   anything plays;
//! - the helper to SongPlayer (its stdout): [`Reply`], the status after that
//!   step and what the step did.
//!
//! The end of the helper's stdin tells it to free the clocks and end.

use serde::{Deserialize, Serialize};
use sp_core::gpu_clocks::GpuClocksStatus;

use super::worker::Event;

/// Starts `sp-audio-host.exe` as the GPU clock helper.
const HELPER_ARG: &str = "--gpu-clocks";
/// The clocks may still be fixed by a helper that is gone.
const OWED_ARG: &str = "--owed";

/// The helper's answer to one line of inputs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Reply {
    pub status: GpuClocksStatus,
    /// The clocks may be fixed: somebody has to free them.
    pub owed: bool,
    pub events: Vec<Event>,
}

/// The helper's arguments; `owed` = it takes over clocks another helper may
/// have left fixed.
pub fn helper_args(owed: bool) -> Vec<&'static str> {
    if owed {
        vec![HELPER_ARG, OWED_ARG]
    } else {
        vec![HELPER_ARG]
    }
}

/// Whether `args` ask for the GPU clock helper, and then its `owed`.
pub fn helper_asked(args: &[String]) -> Option<bool> {
    let (first, rest) = args.split_first()?;
    (first == HELPER_ARG).then(|| rest.iter().any(|arg| arg == OWED_ARG))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_arguments_start_the_helper_and_nothing_else_does() {
        for owed in [false, true] {
            let args: Vec<String> = helper_args(owed).into_iter().map(String::from).collect();
            assert_eq!(helper_asked(&args), Some(owed));
        }
        assert_eq!(helper_asked(&["--pipe".into(), "x".into()]), None);
        assert_eq!(helper_asked(&[]), None);
    }
}
