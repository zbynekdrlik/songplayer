//! #357: what each holder builds on a span, in production: the glue between
//! [`NdiShared`] and the holders' follows (design comment 7857136813). Each
//! piece is a thin closure over the SDK; the follows themselves are tested
//! over mocks (`ndi_runtime_follow_tests.rs`, `program_output_follow_tests.rs`,
//! `ndi_input_tests_follow.rs`).

use std::sync::Arc;
use std::time::Duration;

use sp_ndi::{
    NdiReceiveBackend, NdiSender, NdiSourceFinder, RealNdiBackend, RealNdiReceiveBackend,
    RealNdiSourceFinder,
};
use tracing::warn;

use super::follow::{EpochNow, Open, SpanFollow};
use super::run::NdiShared;
use crate::playback::ndi_discover::MakeFinder;
use crate::playback::ndi_input::{INPUT_OPEN_THREAD, InputFollow};
use crate::playback::program_bus::PROGRAM_NDI_NAME;
use crate::playback::program_output::follow::{OPEN_THREAD, SenderFollow};

/// How long after a failed sender create the next one runs (on the open
/// helper; the span is taken again, or a newer one).
const SENDER_RETRY: Duration = Duration::from_secs(5);

/// A receive backend on the span current NOW (the input's source list).
pub type ReceiveNow = Arc<dyn Fn() -> Option<Arc<dyn NdiReceiveBackend>> + Send + Sync>;

fn epoch_of(ndi: &Arc<NdiShared>) -> EpochNow {
    let link = ndi.link.clone();
    Arc::new(move || link.epoch())
}

/// `SP-program`'s sender, made on each new span (a failed create is retried
/// every [`SENDER_RETRY`] on the helper).
#[cfg_attr(test, mutants::skip)] // needs the NDI runtime
pub fn sender_follow(ndi: &Arc<NdiShared>) -> SenderFollow<RealNdiBackend> {
    let link = ndi.link.clone();
    let open: Open<NdiSender<RealNdiBackend>> = Arc::new(move |after| {
        loop {
            let (epoch, span) = link.wait_runtime(after)?;
            let backend = Arc::new(RealNdiBackend::new(span));
            match NdiSender::new_with_clocking(backend, PROGRAM_NDI_NAME, false, false) {
                Ok(sender) => return Some((epoch, sender)),
                Err(e) => {
                    warn!(%e, epoch, "failed to create the SP-program NDI sender — retrying in 5 s (#357)");
                    std::thread::sleep(SENDER_RETRY);
                }
            }
        }
    });
    SpanFollow::new(epoch_of(ndi), open, OPEN_THREAD)
}

/// The NDI input's receive backend, made on each new span (`None` = the
/// runtime lacks the receive symbols: the input stays on its standby).
#[cfg_attr(test, mutants::skip)] // needs the NDI runtime
pub fn input_follow(ndi: &Arc<NdiShared>) -> InputFollow {
    let link = ndi.link.clone();
    let open: Open<Arc<dyn NdiReceiveBackend>> = Arc::new(move |after| {
        let (epoch, span) = link.wait_runtime(after)?;
        let backend = RealNdiReceiveBackend::new(span)?;
        Some((epoch, Arc::new(backend) as Arc<dyn NdiReceiveBackend>))
    });
    SpanFollow::new(epoch_of(ndi), open, INPUT_OPEN_THREAD)
}

/// A receive backend on the span current now, for one source listing.
#[cfg_attr(test, mutants::skip)] // needs the NDI runtime
pub fn receive_now(ndi: &Arc<NdiShared>) -> ReceiveNow {
    let link = ndi.link.clone();
    Arc::new(move || {
        let span = link.current().1?;
        let backend = RealNdiReceiveBackend::new(span)?;
        Some(Arc::new(backend) as Arc<dyn NdiReceiveBackend>)
    })
}

/// The discover task's finder on the span current now.
#[cfg_attr(test, mutants::skip)] // needs the NDI runtime
pub fn finders(ndi: &Arc<NdiShared>) -> (EpochNow, MakeFinder) {
    let link = ndi.link.clone();
    let make: MakeFinder = Arc::new(move || {
        let (epoch, span) = link.current();
        let finder = RealNdiSourceFinder::new(span?)?;
        Some((epoch, Arc::new(finder) as Arc<dyn NdiSourceFinder>))
    });
    (epoch_of(ndi), make)
}
