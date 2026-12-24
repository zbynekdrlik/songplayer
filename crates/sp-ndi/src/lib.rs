//! NDI SDK FFI sender bindings for SongPlayer.
//!
//! Provides a safe, mockable interface for sending video and audio frames
//! over NDI. The NDI shared library is loaded at runtime via `libloading`,
//! so the crate compiles on any platform without the NDI SDK installed.

pub mod capture; // #415: the raw receive calls (the A/V gate's recorder)
pub mod deinterleave;
pub mod error;
pub(crate) mod handle_table;
pub mod ndi_sdk;
pub mod receive; // #212: the receive half (recv + FrameSync FFI, mockable trait)
pub mod receiver; // #212: the safe RAII `NdiFrameSync` + planar→interleaved audio
pub mod runtime; // #357: one NDIlib_initialize … NDIlib_destroy span
pub mod sender;
pub mod sender_real;
pub mod source_finder; // #305 item 3: one long-lived source finder (discoverability)
pub mod types;

// The mock backend is compiled only for tests / downstream test binaries.
#[cfg(any(test, feature = "test-util"))]
pub mod receive_mock;
#[cfg(any(test, feature = "test-util"))]
pub mod sender_mock;
#[cfg(any(test, feature = "test-util"))]
pub mod source_finder_mock;

// Re-export key public types for convenience.
pub use capture::{Captured, NdiCapture, RawAudio, RawVideo};
pub use error::NdiError;
pub use ndi_sdk::NdiLib;
pub use receive::{NdiReceiveBackend, RealNdiReceiveBackend};
pub use receiver::{CapturedAudio, CapturedVideo, NdiFrameSync};
pub use runtime::NdiRuntime;
#[cfg(any(test, feature = "test-util"))]
pub use sender::test_util;
pub use sender::{AudioFrame, NdiBackend, NdiSender, RealNdiBackend, VideoFrame};
#[cfg(any(test, feature = "test-util"))]
pub use sender_mock::MockNdiBackend;
pub use source_finder::{FoundSource, NdiSourceFinder, RealNdiSourceFinder};
pub use types::{
    FRAME_FORMAT_PROGRESSIVE, FourCCAudioType, FourCCVideoType, NDI_SEND_TIMECODE_SYNTHESIZE,
    PixelFormat,
};

#[cfg(test)]
mod tests {
    use super::*;
    use std::mem;

    // FFI struct size / alignment sanity checks.
    // These ensure the #[repr(C)] layout hasn't accidentally changed.

    #[test]
    fn send_create_t_is_non_zero_size() {
        assert!(mem::size_of::<types::NDIlib_send_create_t>() > 0);
    }

    #[test]
    fn video_frame_v2_t_is_non_zero_size() {
        assert!(mem::size_of::<types::NDIlib_video_frame_v2_t>() > 0);
    }

    #[test]
    fn audio_frame_v3_t_is_non_zero_size() {
        assert!(mem::size_of::<types::NDIlib_audio_frame_v3_t>() > 0);
    }

    #[test]
    fn fourcc_video_bgra_value_and_bytes() {
        assert_eq!(FourCCVideoType::BGRA as u32, 0x4152_4742);
        let bytes = (FourCCVideoType::BGRA as u32).to_le_bytes();
        assert_eq!(&bytes, b"BGRA");
    }

    #[test]
    fn fourcc_video_nv12_value_and_bytes() {
        assert_eq!(FourCCVideoType::NV12 as u32, 0x3231_564E);
        let bytes = (FourCCVideoType::NV12 as u32).to_le_bytes();
        assert_eq!(&bytes, b"NV12");
    }

    /// #279 P1b: the send side's UYVY is the FourCC the receive side reads.
    #[test]
    fn fourcc_video_uyvy_value_and_bytes() {
        assert_eq!(FourCCVideoType::UYVY as u32, 0x5956_5955);
        let bytes = (FourCCVideoType::UYVY as u32).to_le_bytes();
        assert_eq!(&bytes, b"UYVY");
        assert_eq!(FourCCVideoType::UYVY as u32, receive::FOURCC_UYVY);
    }

    /// #388: the send side's UYVA is the FourCC the receive side reads.
    #[test]
    fn fourcc_video_uyva_value_and_bytes() {
        assert_eq!(FourCCVideoType::UYVA as u32, 0x4156_5955);
        let bytes = (FourCCVideoType::UYVA as u32).to_le_bytes();
        assert_eq!(&bytes, b"UYVA");
        assert_eq!(FourCCVideoType::UYVA as u32, receive::FOURCC_UYVA);
    }

    #[test]
    fn each_pixel_format_names_its_fourcc() {
        assert_eq!(PixelFormat::Bgra.four_cc(), FourCCVideoType::BGRA);
        assert_eq!(PixelFormat::Nv12.four_cc(), FourCCVideoType::NV12);
        assert_eq!(PixelFormat::Uyva.four_cc(), FourCCVideoType::UYVA);
        assert_eq!(PixelFormat::Uyvy.four_cc(), FourCCVideoType::UYVY);
    }

    #[test]
    fn fourcc_audio_fltp_value_and_bytes() {
        assert_eq!(FourCCAudioType::FLTP as u32, 0x7054_4C46);
        let bytes = (FourCCAudioType::FLTP as u32).to_le_bytes();
        assert_eq!(&bytes, b"FLTp");
    }

    #[test]
    fn pixel_format_variants_are_distinct() {
        assert_ne!(types::PixelFormat::Bgra, types::PixelFormat::Nv12);
    }

    #[test]
    fn timecode_synthesize_is_i64_max() {
        assert_eq!(NDI_SEND_TIMECODE_SYNTHESIZE, i64::MAX);
    }

    #[test]
    fn frame_format_progressive_is_one() {
        assert_eq!(FRAME_FORMAT_PROGRESSIVE, 1);
    }

    #[test]
    fn ndi_lib_open_fails_gracefully_without_sdk() {
        // On CI / dev machines without NDI SDK, this must return an error, not panic.
        let result = NdiLib::open();
        match result {
            Err(NdiError::LibraryNotFound(_)) => {} // expected
            Err(other) => panic!("Expected LibraryNotFound, got: {other}"),
            Ok(_) => panic!("Expected error when NDI SDK is not installed"),
        }
    }

    #[test]
    fn a_named_file_is_the_only_one_tried() {
        let e = NdiLib::open_file("/no/such/nstack.dll").err().unwrap();
        assert!(matches!(e, NdiError::LibraryNotFound(_)));
        assert!(e.to_string().contains("/no/such/nstack.dll"), "{e}");
    }

    #[test]
    fn ndi_error_display() {
        let e = NdiError::LibraryNotFound("test.so".into());
        assert!(format!("{e}").contains("test.so"));

        let e = NdiError::SymbolNotFound("NDIlib_foo".into());
        assert!(format!("{e}").contains("NDIlib_foo"));

        let e = NdiError::InitFailed;
        assert!(format!("{e}").contains("initialize"));

        let e = NdiError::ReceiveFailed("framesync");
        assert_eq!(format!("{e}"), "NDI receive failed: framesync");
    }
}
