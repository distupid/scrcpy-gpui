//! Tracking scrcpy windows on the Windows desktop via Win32
//! `EnumWindows` + `GetWindowRect`, matched by owning PID (fallback:
//! window title). Used to remember popup position/size, apply pin
//! (always-on-top) live, and bring a window to front.
//!
//! Borderless scrcpy windows (`--window-borderless`) have no title bar:
//! move with Alt+drag (scrcpy native), resize by dragging edges,
//! fullscreen with Alt+f / double-click title area equivalents, close
//! with Alt+Shift+q or from the card's 停止 button. See README.

#[derive(Debug, Clone, Copy, Default)]
pub struct WindowRect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
    pub maximized: bool,
}

#[cfg(windows)]
mod imp {
    use super::WindowRect;
    use std::collections::HashMap;
    use windows::core::BOOL;
    use windows::Win32::Foundation::{HWND, LPARAM, RECT};
    use windows::Win32::UI::WindowsAndMessaging::{
        BringWindowToTop, EnumWindows, GetWindowRect, GetWindowTextLengthW, GetWindowTextW,
        GetWindowThreadProcessId, IsIconic, IsWindowVisible, IsZoomed, SetForegroundWindow,
        SetWindowPos, ShowWindow, HWND_NOTOPMOST, HWND_TOPMOST, SW_RESTORE, SWP_NOMOVE,
        SWP_NOSIZE,
    };

    struct Search {
        by_pid: HashMap<u32, (isize, WindowRect)>,
        by_title: HashMap<String, (isize, WindowRect)>,
    }

    unsafe extern "system" fn enum_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let search = &mut *(lparam.0 as *mut Search);
        if !IsWindowVisible(hwnd).as_bool() {
            return BOOL(1);
        }
        let mut rect = RECT::default();
        if GetWindowRect(hwnd, &mut rect).is_err() {
            return BOOL(1);
        }
        let w = rect.right - rect.left;
        let h = rect.bottom - rect.top;
        if w <= 0 || h <= 0 {
            return BOOL(1);
        }
        let info = WindowRect {
            x: rect.left,
            y: rect.top,
            w,
            h,
            maximized: IsZoomed(hwnd).as_bool(),
        };
        let mut pid: u32 = 0;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid != 0 {
            // Keep the largest window per PID (the video window).
            let entry = search.by_pid.entry(pid).or_insert((hwnd.0 as isize, info));
            if info.w * info.h > entry.1.w * entry.1.h {
                *entry = (hwnd.0 as isize, info);
            }
        }
        let len = GetWindowTextLengthW(hwnd);
        if len > 0 {
            let mut buf = vec![0u16; (len + 1) as usize];
            let copied = GetWindowTextW(hwnd, &mut buf);
            if copied > 0 {
                let title = String::from_utf16_lossy(&buf[..copied as usize]);
                search.by_title.insert(title, (hwnd.0 as isize, info));
            }
        }
        BOOL(1)
    }

    fn snapshot() -> Search {
        let mut search = Search {
            by_pid: HashMap::new(),
            by_title: HashMap::new(),
        };
        unsafe {
            let _ = EnumWindows(
                Some(enum_proc),
                LPARAM(&mut search as *mut Search as isize),
            );
        }
        search
    }

    pub fn rect_for_pid(pid: u32) -> Option<WindowRect> {
        snapshot().by_pid.get(&pid).map(|(_, r)| *r)
    }

    pub fn rect_for_pid_or_title(pid: Option<u32>, title: &str) -> Option<WindowRect> {
        let snap = snapshot();
        if let Some(pid) = pid {
            if let Some((_, r)) = snap.by_pid.get(&pid) {
                return Some(*r);
            }
        }
        snap.by_title.get(title).map(|(_, r)| *r)
    }

    fn hwnd_for(pid: u32) -> Option<HWND> {
        snapshot()
            .by_pid
            .get(&pid)
            .map(|(h, _)| HWND(*h as *mut core::ffi::c_void))
    }

    pub fn set_topmost(pid: u32, topmost: bool) -> bool {
        let Some(hwnd) = hwnd_for(pid) else { return false };
        unsafe {
            SetWindowPos(
                hwnd,
                Some(if topmost { HWND_TOPMOST } else { HWND_NOTOPMOST }),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE,
            )
            .is_ok()
        }
    }

    pub fn screen_height() -> i32 {
        use windows::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_CYSCREEN};
        unsafe { GetSystemMetrics(SM_CYSCREEN) }
    }

    pub fn bring_to_front(pid: u32) -> bool {
        let Some(hwnd) = hwnd_for(pid) else { return false };
        unsafe {
            if IsIconic(hwnd).as_bool() {
                let _ = ShowWindow(hwnd, SW_RESTORE);
            }
            let _ = BringWindowToTop(hwnd);
            SetForegroundWindow(hwnd).as_bool()
        }
    }
}

#[cfg(windows)]
pub use imp::{bring_to_front, rect_for_pid, rect_for_pid_or_title, screen_height, set_topmost};

#[cfg(not(windows))]
pub fn rect_for_pid(_pid: u32) -> Option<WindowRect> {
    None
}
#[cfg(not(windows))]
pub fn rect_for_pid_or_title(_pid: Option<u32>, _title: &str) -> Option<WindowRect> {
    None
}
#[cfg(not(windows))]
pub fn set_topmost(_pid: u32, _topmost: bool) -> bool {
    false
}
#[cfg(not(windows))]
pub fn bring_to_front(_pid: u32) -> bool {
    false
}
#[cfg(not(windows))]
pub fn screen_height() -> i32 {
    1080
}
