//! Sound sessions of a set of processes on the PC's sound devices. A page
//! whose sound goes only to the host's callback has none.

use windows::Win32::Media::Audio::{
    DEVICE_STATE_ACTIVE, IAudioSessionControl2, IAudioSessionManager2, IMMDeviceEnumerator,
    MMDeviceEnumerator, eRender,
};
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree,
};
use windows::core::Interface;

use crate::report::SoundSession;

pub struct SoundWatch {
    devices: IMMDeviceEnumerator,
}

impl SoundWatch {
    /// For the calling thread.
    pub fn new() -> Result<Self, String> {
        // SAFETY: plain COM start and object creation on this thread. The
        // thread keeps COM for its life (the trial's main thread).
        unsafe {
            CoInitializeEx(None, COINIT_MULTITHREADED)
                .ok()
                .map_err(|e| format!("starting COM: {e}"))?;
            let devices = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
                .map_err(|e| format!("the sound devices: {e}"))?;
            Ok(Self { devices })
        }
    }

    /// How many sound outputs the PC has, and the sessions `pids` hold there.
    pub fn look(&self, pids: &[u32]) -> Result<(usize, Vec<SoundSession>), String> {
        self.read(pids)
            .map_err(|e| format!("the sound sessions: {e}"))
    }

    fn read(&self, pids: &[u32]) -> windows::core::Result<(usize, Vec<SoundSession>)> {
        let mut found = Vec::new();
        // SAFETY: COM calls on objects this thread owns; the device's name is
        // copied before its memory is freed.
        unsafe {
            let outputs = self
                .devices
                .EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)?;
            let count = outputs.GetCount()?;
            for i in 0..count {
                let device = outputs.Item(i)?;
                let id = device.GetId()?;
                let name = String::from_utf16_lossy(id.as_wide());
                CoTaskMemFree(Some(id.0.cast_const().cast()));
                let manager: IAudioSessionManager2 = device.Activate(CLSCTX_ALL, None)?;
                let sessions = manager.GetSessionEnumerator()?;
                for s in 0..sessions.GetCount()? {
                    let session: IAudioSessionControl2 = sessions.GetSession(s)?.cast()?;
                    let pid = session.GetProcessId()?;
                    if pids.contains(&pid) {
                        found.push(SoundSession {
                            pid,
                            device: name.clone(),
                        });
                    }
                }
            }
            Ok((count as usize, found))
        }
    }
}
