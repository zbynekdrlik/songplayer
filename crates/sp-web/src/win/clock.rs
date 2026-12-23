//! The PC's one monotonic counter, the same in every process.

use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};

/// Now, in 100 ns.
pub fn now_100ns() -> i64 {
    let (mut ticks, mut per_second) = (0i64, 0i64);
    // SAFETY: valid out-pointers; neither call can fail since Windows XP.
    unsafe {
        let _ = QueryPerformanceCounter(&mut ticks);
        let _ = QueryPerformanceFrequency(&mut per_second);
    }
    (i128::from(ticks) * 10_000_000 / i128::from(per_second.max(1))) as i64
}

#[cfg(test)]
mod tests {
    #[test]
    fn it_goes_on_in_real_time() {
        let start = super::now_100ns();
        std::thread::sleep(std::time::Duration::from_millis(20));
        let ran = super::now_100ns() - start;
        assert!((190_000..100_000_000).contains(&ran), "{ran}");
    }
}
