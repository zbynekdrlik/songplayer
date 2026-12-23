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
    GetCurrentThread, SetThreadPriority, THREAD_MODE_BACKGROUND_BEGIN, THREAD_MODE_BACKGROUND_END,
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

thread_local! {
    /// Whether [`in_background`] said a failure of this thread already.
    static SAID: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Do `work` with this thread in the background, and bring it back. `failed`
/// hears of the thread's first failure only: it works on, many times a second.
pub fn in_background<T>(work: impl FnOnce() -> T, failed: impl Fn(String)) -> T {
    let failed = |e| {
        SAID.replace(true);
        {
            failed(e);
        }
    };
    let there = background_thread();
    let done = work();
    match there {
        Ok(()) => {
            // SAFETY: as above.
            let back = unsafe { SetThreadPriority(GetCurrentThread(), THREAD_MODE_BACKGROUND_END) };
            if let Err(e) = back {
                failed(format!("back from the background: {e}"));
            }
        }
        Err(e) => failed(e),
    }
    done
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

    #[test]
    fn a_thread_says_its_failure_once() {
        std::thread::spawn(|| {
            super::background_thread().unwrap();
            let said = std::cell::Cell::new(0);
            for n in 0..5 {
                // It is there already.
                let done = super::in_background(|| n, |_| said.set(said.get() + 1));
                assert_eq!(done, n);
            }
            assert_eq!(said.get(), 1);
        })
        .join()
        .unwrap();
    }

    #[test]
    fn work_in_the_background_ends_there() {
        use windows::Win32::System::Threading::{GetCurrentThread, GetThreadPriority};
        std::thread::spawn(|| {
            let fails = |e: String| panic!("{e}");
            for _ in 0..2 {
                // It is there already: the second begin is refused.
                let inside = || super::background_thread().is_err();
                assert!(super::in_background(inside, fails));
                // SAFETY: the pseudo handle of this thread.
                assert_eq!(unsafe { GetThreadPriority(GetCurrentThread()) }, 0);
            }
        })
        .join()
        .unwrap();
    }
}
