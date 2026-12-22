//! The top-level windows of a set of processes.

use windows::Win32::Foundation::{BOOL, HWND, LPARAM, RECT, TRUE};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetClassNameW, GetWindowRect, GetWindowTextW, GetWindowThreadProcessId,
    IsWindowVisible,
};

use crate::report::WindowInfo;

struct Search<'a> {
    pids: &'a [u32],
    visible: Vec<WindowInfo>,
    hidden: usize,
}

unsafe extern "system" fn each(window: HWND, search: LPARAM) -> BOOL {
    // SAFETY: `search` is the pointer `find` passes; EnumWindows calls back
    // only during that call, on the same thread.
    let search = unsafe { &mut *(search.0 as *mut Search) };
    let mut pid = 0;
    // SAFETY: `window` is the handle Windows just gave; a window that is gone
    // by now makes the calls below return nothing.
    unsafe {
        GetWindowThreadProcessId(window, Some(&mut pid));
        if !search.pids.contains(&pid) {
            return TRUE;
        }
        if !IsWindowVisible(window).as_bool() {
            search.hidden += 1;
            return TRUE;
        }
        let mut class = [0u16; 128];
        let mut title = [0u16; 128];
        let class_length = GetClassNameW(window, &mut class).max(0) as usize;
        let title_length = GetWindowTextW(window, &mut title).max(0) as usize;
        let mut rect = RECT::default();
        if GetWindowRect(window, &mut rect).is_err() {
            return TRUE;
        }
        search.visible.push(WindowInfo {
            pid,
            class: String::from_utf16_lossy(&class[..class_length]),
            title: String::from_utf16_lossy(&title[..title_length]),
            size: (rect.right - rect.left, rect.bottom - rect.top),
        });
    }
    TRUE
}

/// The visible windows of `pids`, and how many hidden ones they have.
pub fn find(pids: &[u32]) -> Result<(Vec<WindowInfo>, usize), String> {
    let mut search = Search {
        pids,
        visible: Vec::new(),
        hidden: 0,
    };
    // SAFETY: the callback gets a pointer to `search`, which outlives the call.
    unsafe { EnumWindows(Some(each), LPARAM(&raw mut search as isize)) }
        .map_err(|e| format!("listing the windows: {e}"))?;
    Ok((search.visible, search.hidden))
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, SW_SHOWNOACTIVATE, ShowWindow, WINDOW_EX_STYLE,
        WS_OVERLAPPEDWINDOW,
    };
    use windows::core::w;

    /// The control of "no visible window": the search does see one.
    #[test]
    fn a_window_is_found_once_it_is_visible() {
        let me = [std::process::id()];
        // SAFETY: a plain window of the system class STATIC, made, shown and
        // destroyed on this thread.
        unsafe {
            let module = GetModuleHandleW(None).unwrap();
            let window = CreateWindowExW(
                WINDOW_EX_STYLE::default(),
                w!("STATIC"),
                w!("trial"),
                WS_OVERLAPPEDWINDOW,
                0,
                0,
                200,
                100,
                None,
                None,
                module,
                None,
            )
            .unwrap();
            let (visible, hidden) = find(&me).unwrap();
            assert!(!visible.iter().any(|w| w.title == "trial"));
            assert!(hidden >= 1);
            let _was_visible = ShowWindow(window, SW_SHOWNOACTIVATE);
            let (visible, _) = find(&me).unwrap();
            assert!(visible.iter().any(|w| w.title == "trial"), "{visible:?}");
            assert_eq!(find(&[]).unwrap().0, []);
            DestroyWindow(window).unwrap();
        }
    }
}
