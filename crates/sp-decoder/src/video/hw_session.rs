//! The Direct3D 11 device a `GpuResident` reader hands to Media Foundation
//! (#223 S3b, #279 P3a): its pipeline's producer device
//! (`sp_gpu::ProducerGpu`, kept across the pipeline's songs) behind a DXGI
//! device manager, set on the source reader as
//! `MF_SOURCE_READER_D3D_MANAGER`, so the decoder's pictures lie on the
//! device whose ring they are copied into.
//!
//! Microsoft: "Use this attribute to provide a Direct3D device for any video
//! decoders loaded by the source reader ... Setting this attribute enables
//! the decoder to use DXVA." (MF_SOURCE_READER_D3D_MANAGER). The decoder MFT
//! opens its own handle on the manager's device; one manager per reader.

use std::sync::Arc;

use sp_gpu::ProducerGpu;
use windows::Win32::Media::MediaFoundation::{IMFDXGIDeviceManager, MFCreateDXGIDeviceManager};

/// A device manager reset to its pipeline's producer device.
pub(crate) struct HwSession {
    manager: IMFDXGIDeviceManager,
    producer: Arc<ProducerGpu>,
}

impl HwSession {
    /// The session on `producer`'s device, or why there is none (the reader
    /// then opens the file in software). A producer whose ring is dead (its
    /// device was lost) is no device.
    pub(crate) fn new(producer: Arc<ProducerGpu>) -> Result<Self, String> {
        if producer.ring_dead() {
            return Err("the producer's ring is dead (its device was lost)".into());
        }
        let mut token: u32 = 0;
        let mut manager: Option<IMFDXGIDeviceManager> = None;
        unsafe { MFCreateDXGIDeviceManager(&mut token, &mut manager) }
            .map_err(|e| format!("MFCreateDXGIDeviceManager: {e}"))?;
        let manager = manager.ok_or("MFCreateDXGIDeviceManager gave no manager")?;
        unsafe { manager.ResetDevice(producer.device(), token) }
            .map_err(|e| format!("IMFDXGIDeviceManager::ResetDevice: {e}"))?;
        Ok(Self { manager, producer })
    }

    /// The manager the source reader is given.
    pub(crate) fn manager(&self) -> &IMFDXGIDeviceManager {
        &self.manager
    }

    /// The adapter's name (`NVIDIA GeForce RTX 3070 Ti` on the box).
    pub(crate) fn adapter_name(&self) -> &str {
        &self.producer.adapter().name
    }

    /// The producer whose ring a GPU-decoded picture is copied into.
    pub(crate) fn producer(&self) -> &ProducerGpu {
        &self.producer
    }
}
