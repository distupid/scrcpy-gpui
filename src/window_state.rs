//! Tracking scrcpy windows on the Windows desktop via Win32
//! `EnumWindows` + `GetWindowRect`, matched by owning PID (fallback:
//! window title). Used to remember popup position/size.
//!
//! Borderless scrcpy windows (`--window-borderless`) have no title bar:
//! move with Alt+drag (scrcpy native), resize by dragging edges,
//! fullscreen with Alt+f / double-click title area equivalents, close
//! with Alt+Shift+q or the task list's double-click 终止. See README.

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
        EnumWindows, GetWindowRect, GetWindowTextLengthW, GetWindowTextW,
        GetWindowThreadProcessId, IsIconic, IsWindowVisible, IsZoomed,
        SetForegroundWindow, ShowWindow, SW_RESTORE,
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

    pub fn rect_for_pid_or_title(pid: Option<u32>, title: &str) -> Option<WindowRect> {
        let snap = snapshot();
        if let Some(pid) = pid {
            if let Some((_, r)) = snap.by_pid.get(&pid) {
                return Some(*r);
            }
        }
        snap.by_title.get(title).map(|(_, r)| *r)
    }

    /// Bring a scrcpy window (matched by PID, fallback title) to the
    /// foreground, restoring it first if minimized. Task-list
    /// single-click action. Returns false when no window matches.
    pub fn bring_to_front(pid: Option<u32>, title: &str) -> bool {
        let snap = snapshot();
        let hwnd_isize = pid
            .and_then(|pid| snap.by_pid.get(&pid).map(|(h, _)| *h))
            .or_else(|| snap.by_title.get(title).map(|(h, _)| *h));
        let Some(hwnd_isize) = hwnd_isize else {
            return false;
        };
        let hwnd = HWND(hwnd_isize as *mut std::ffi::c_void);
        unsafe {
            if IsIconic(hwnd).as_bool() {
                let _ = ShowWindow(hwnd, SW_RESTORE);
            }
            SetForegroundWindow(hwnd).as_bool()
        }
    }

    pub fn screen_height() -> i32 {
        use windows::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_CYSCREEN};
        unsafe { GetSystemMetrics(SM_CYSCREEN) }
    }
}

#[cfg(windows)]
pub use imp::{bring_to_front, rect_for_pid_or_title, screen_height};

#[cfg(not(windows))]
pub fn rect_for_pid_or_title(_pid: Option<u32>, _title: &str) -> Option<WindowRect> {
    None
}
#[cfg(not(windows))]
pub fn bring_to_front(_pid: Option<u32>, _title: &str) -> bool {
    false
}
#[cfg(not(windows))]
pub fn screen_height() -> i32 {
    1080
}

// ---------- mouse isolation guard (事件穿透防护) ----------
//
// Problem: several borderless scrcpy windows (main mirror + virtual
// displays) overlap on the desktop. A click meant for the main
// screen can land on a virtual-display window (or vice versa) and
// be forwarded as a touch into that display — e.g. hitting an
// in-app back/close area and exiting the app. Windows routes the
// click to the topmost window only, but the user cannot tell which
// borderless window is on top, so the click effectively "passes
// through" to the wrong display.
//
// Fix: a WH_MOUSE_LL hook. A button/wheel event whose point is
// over a scrcpy window that is NOT the foreground window is
// swallowed and only brings that window to the foreground
// (click-to-focus, like macOS). Once focused, clicks pass through
// normally, so each virtual display only receives mouse input
// while its own window is the active page. Limitation: this is
// focus-based isolation, not per-display input routing inside
// scrcpy; a click on the already-focused window is always
// delivered to that window's display (which is the intent).

#[cfg(windows)]
mod mouse_guard {
    use std::collections::HashSet;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Mutex;
    use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::WindowsAndMessaging::{
        CallNextHookEx, GetForegroundWindow, GetMessageW, GetWindowThreadProcessId,
        SetForegroundWindow, SetWindowsHookExW, TranslateMessage, DispatchMessageW,
        UnhookWindowsHookEx, WindowFromPoint, MSLLHOOKSTRUCT, MSG, WH_MOUSE_LL,
        WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MBUTTONDOWN, WM_MBUTTONUP, WM_MOUSEWHEEL,
        WM_RBUTTONDOWN, WM_RBUTTONUP, WM_XBUTTONDOWN, WM_XBUTTONUP,
    };

    static SCRCPY_PIDS: Mutex<Option<HashSet<u32>>> = Mutex::new(None);
    static HOOK_STARTED: AtomicBool = AtomicBool::new(false);

    /// Update the set of scrcpy PIDs the guard protects and make
    /// sure the hook thread is running. Called from the UI tick.
    pub fn update_scrcpy_pids(pids: &[u32]) {
        if let Ok(mut slot) = SCRCPY_PIDS.lock() {
            *slot = Some(pids.iter().copied().collect());
        }
        if !pids.is_empty() && !HOOK_STARTED.swap(true, Ordering::SeqCst) {
            std::thread::spawn(hook_thread);
        }
    }

    fn hook_thread() {
        unsafe {
            let hmod = GetModuleHandleW(None).ok();
            let hook = SetWindowsHookExW(
                WH_MOUSE_LL,
                Some(mouse_proc),
                hmod.map(|m| windows::Win32::Foundation::HINSTANCE(m.0)),
                0,
            );
            let Ok(hook) = hook else {
                HOOK_STARTED.store(false, Ordering::SeqCst);
                return;
            };
            // Low-level hooks require a message loop on the
            // installing thread.
            let mut msg = MSG::default();
            while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            let _ = UnhookWindowsHookEx(hook);
            HOOK_STARTED.store(false, Ordering::SeqCst);
        }
    }

    unsafe extern "system" fn mouse_proc(
        code: i32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        if code >= 0 {
            let msg = wparam.0 as u32;
            let is_button_or_wheel = matches!(
                msg,
                WM_LBUTTONDOWN
                    | WM_LBUTTONUP
                    | WM_RBUTTONDOWN
                    | WM_RBUTTONUP
                    | WM_MBUTTONDOWN
                    | WM_MBUTTONUP
                    | WM_XBUTTONDOWN
                    | WM_XBUTTONUP
                    | WM_MOUSEWHEEL
            );
            if is_button_or_wheel {
                let info = &*(lparam.0 as *const MSLLHOOKSTRUCT);
                let point: POINT = info.pt;
                let hwnd = WindowFromPoint(point);
                if !hwnd.is_invalid() {
                    let mut pid: u32 = 0;
                    GetWindowThreadProcessId(hwnd, Some(&mut pid));
                    let is_scrcpy = SCRCPY_PIDS
                        .lock()
                        .ok()
                        .and_then(|slot| slot.as_ref().map(|set| set.contains(&pid)))
                        .unwrap_or(false);
                    if is_scrcpy {
                        let foreground: HWND = GetForegroundWindow();
                        if foreground != hwnd {
                            // First click on a non-focused scrcpy
                            // window: focus only, swallow the
                            // event so it never reaches that
                            // display as a touch.
                            let _ = SetForegroundWindow(hwnd);
                            return LRESULT(1);
                        }
                    }
                }
            }
        }
        CallNextHookEx(None, code, wparam, lparam)
    }
}

#[cfg(windows)]
pub use mouse_guard::update_scrcpy_pids;

#[cfg(not(windows))]
pub fn update_scrcpy_pids(_pids: &[u32]) {}
