//! The contained start of the host: a Job object, a token without admin
//! rights, a pipe only this PC's user may open.

pub mod clock;
pub mod job;
pub mod pipe;
pub mod processes;
pub mod sockets;
pub mod token;

use windows::Win32::Foundation::{CloseHandle, HANDLE};

/// 8-byte aligned room for a struct of the kernel's with data behind it.
pub fn room(bytes: usize) -> Vec<u64> {
    vec![0; bytes.div_ceil(8)]
}

/// A handle that is closed when dropped.
pub struct Owned(pub HANDLE);

// SAFETY: a kernel handle is a number for the whole process; any thread may
// use and close it.
unsafe impl Send for Owned {}
// SAFETY: as above.
unsafe impl Sync for Owned {}

impl Drop for Owned {
    fn drop(&mut self) {
        // SAFETY: this value alone owns the open handle.
        if let Err(e) = unsafe { CloseHandle(self.0) } {
            eprintln!("closing a handle: {e}");
        }
    }
}
