//! The Windows side of the trial: a contained process tree, and what can be
//! seen of it from outside.

pub mod job;
pub mod own;
pub mod processes;
pub mod sockets;
pub mod sound;
pub mod token;
pub mod windows_of;

use windows::Win32::Foundation::{CloseHandle, HANDLE};

/// 8-byte aligned room for a struct of the kernel's with data behind it.
fn room(bytes: usize) -> Vec<u64> {
    vec![0; bytes.div_ceil(8)]
}

/// A handle that is closed when dropped.
pub struct Owned(pub HANDLE);

impl Drop for Owned {
    fn drop(&mut self) {
        // SAFETY: this value alone owns the open handle.
        if let Err(e) = unsafe { CloseHandle(self.0) } {
            eprintln!("closing a handle: {e}");
        }
    }
}
