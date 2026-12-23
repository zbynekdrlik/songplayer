//! The contained start of the host: a Job object, a token without admin
//! rights, a pipe only this PC's user may open.

pub mod clock;
pub mod job;
pub mod pipe;
pub mod processes;
pub mod sockets;
pub mod token;

use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::System::Threading::{
    GetCurrentThread, SetThreadPriority, THREAD_MODE_BACKGROUND_BEGIN,
};

/// 8-byte aligned room for a struct of the kernel's with data behind it.
pub fn room(bytes: usize) -> Vec<u64> {
    vec![0; bytes.div_ceil(8)]
}

/// The calling thread works in the background from now on: the lowest
/// processor, disk and memory priority, whatever the class of its process.
pub fn background_thread() -> Result<(), String> {
    // SAFETY: the pseudo handle of this thread needs no closing.
    unsafe { SetThreadPriority(GetCurrentThread(), THREAD_MODE_BACKGROUND_BEGIN) }
        .map_err(|e| format!("the background priority: {e}"))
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

#[cfg(test)]
mod tests {
    #[test]
    fn a_thread_goes_to_the_background_once() {
        let (first, again) = std::thread::spawn(|| {
            let first = super::background_thread();
            (first, super::background_thread())
        })
        .join()
        .unwrap();
        assert_eq!(first, Ok(()));
        // Windows' own proof that it is there already.
        assert!(again.is_err());
    }
}
