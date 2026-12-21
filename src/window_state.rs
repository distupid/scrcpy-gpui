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

// ---------- mouse isolation guard (hover/滚动穿透防护) ----------
//
// Semantics (user-specified): isolation is NOT blocking control.
// Clicks are control and are never swallowed — a click on any
// scrcpy window (main mirror or virtual display) is delivered
// normally and Windows activation makes that window the current
// page. What must not pass through is hover/scroll: mouse-move
// hover and wheel over a scrcpy window that is NOT the foreground
// page must not be forwarded into that display as hover-touch /
// scroll (it would scroll or trigger hover UI in a background
// app the user is not looking at). Hover/wheel therefore only
// act on the current foreground page; to scroll another display,
// click it first (click control is retained), then wheel.
//
// Dragging is control too: mouse-move with any button held is
// never swallowed, so drags that cross window boundaries work.
//
// Why WH_MOUSE_LL and not WM_MOUSEACTIVATE / WM_NCHITTEST
// (evaluated per review suggestion): those messages are delivered
// to the *target window's own window procedure* — here that is
// scrcpy's SDL window in another process. Intercepting them
// would require subclassing that window cross-process (DLL
// injection into scrcpy) or modifying scrcpy itself; neither is
// acceptable for a manager tool. Their semantics also do not
// match: MA_ACTIVATEANDEAT / MA_NOACTIVATEANDEAT eat the click
// (exactly the control we must retain), and WM_NCHITTEST only
// classifies hit-testing — it cannot selectively drop hover /
// wheel while preserving clicks. SetWinEventHook can observe
// activation changes but cannot veto message delivery. A
// low-level mouse hook is the only supported user-mode way to
// filter delivery to another process's window without injection,
// so it is retained but narrowed to hover-move + wheel only:
// buttons are untouched, the callback allocates nothing, has an
// atomic fast path when no scrcpy window is running, and only
// does WindowFromPoint for move/wheel while scrcpy runs.

#[cfg(windows)]
mod mouse_guard {
    use std::collections::HashSet;
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
    use std::sync::RwLock;
    use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::WindowsAndMessaging::{
        CallNextHookEx, GetForegroundWindow, GetMessageW, GetWindowRect,
        GetWindowThreadProcessId, SetWindowsHookExW, TranslateMessage,
        DispatchMessageW, UnhookWindowsHookEx, WindowFromPoint,
        MSLLHOOKSTRUCT, MSG, WH_MOUSE_LL, WM_LBUTTONDOWN, WM_LBUTTONUP,
        WM_MBUTTONDOWN, WM_MBUTTONUP, WM_MOUSEHWHEEL, WM_MOUSEMOVE,
        WM_MOUSEWHEEL, WM_RBUTTONDOWN, WM_RBUTTONUP, WM_XBUTTONDOWN,
        WM_XBUTTONUP,
    };

    static SCRCPY_PIDS: RwLock<Option<HashSet<u32>>> = RwLock::new(None);
    static HAS_PIDS: AtomicBool = AtomicBool::new(false);
    static HOOK_STARTED: AtomicBool = AtomicBool::new(false);
    /// Buttons currently held (bitmask), tracked from the hook's
    /// own button events so drags are exempt from hover filtering.
    static BUTTONS_DOWN: AtomicU32 = AtomicU32::new(0);

    const BTN_LEFT: u32 = 1;
    const BTN_RIGHT: u32 = 2;
    const BTN_MIDDLE: u32 = 4;
    const BTN_X: u32 = 8;

    /// Update the set of scrcpy PIDs the guard protects and make
    /// sure the hook thread is running. Called from the UI tick.
    pub fn update_scrcpy_pids(pids: &[u32]) {
        if let Ok(mut slot) = SCRCPY_PIDS.write() {
            *slot = Some(pids.iter().copied().collect());
        }
        HAS_PIDS.store(!pids.is_empty(), Ordering::Relaxed);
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

    fn is_scrcpy_hwnd(hwnd: HWND) -> bool {
        if hwnd.is_invalid() {
            return false;
        }
        let mut pid: u32 = 0;
        unsafe {
            GetWindowThreadProcessId(hwnd, Some(&mut pid));
        }
        pid != 0
            && SCRCPY_PIDS
                .read()
                .ok()
                .and_then(|slot| slot.as_ref().map(|set| set.contains(&pid)))
                .unwrap_or(false)
    }

    unsafe extern "system" fn mouse_proc(
        code: i32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        if code >= 0 && HAS_PIDS.load(Ordering::Relaxed) {
            let msg = wparam.0 as u32;
            // Track held buttons for the drag exemption. Button
            // events themselves are control: never swallowed,
            // never focus-eaten.
            let button_bit = match msg {
                WM_LBUTTONDOWN | WM_LBUTTONUP => Some((BTN_LEFT, msg == WM_LBUTTONDOWN)),
                WM_RBUTTONDOWN | WM_RBUTTONUP => Some((BTN_RIGHT, msg == WM_RBUTTONDOWN)),
                WM_MBUTTONDOWN | WM_MBUTTONUP => {
                    Some((BTN_MIDDLE, msg == WM_MBUTTONDOWN))
                }
                WM_XBUTTONDOWN | WM_XBUTTONUP => Some((BTN_X, msg == WM_XBUTTONDOWN)),
                _ => None,
            };
            if let Some((bit, down)) = button_bit {
                if down {
                    BUTTONS_DOWN.fetch_or(bit, Ordering::Relaxed);
                } else {
                    BUTTONS_DOWN.fetch_and(!bit, Ordering::Relaxed);
                }
            } else if msg == WM_MOUSEWHEEL
                || msg == WM_MOUSEHWHEEL
                || (msg == WM_MOUSEMOVE
                    && BUTTONS_DOWN.load(Ordering::Relaxed) == 0)
            {
                // Hover-move (no button held) or wheel: only the
                // current foreground page may receive it.
                let info = &*(lparam.0 as *const MSLLHOOKSTRUCT);
                let point: POINT = info.pt;
                let foreground: HWND = GetForegroundWindow();
                // Fast path: point inside the foreground scrcpy
                // window -> it is the current page, pass through.
                let over_foreground = is_scrcpy_hwnd(foreground) && {
                    let mut rect = windows::Win32::Foundation::RECT::default();
                    GetWindowRect(foreground, &mut rect).is_ok()
                        && point.x >= rect.left
                        && point.x < rect.right
                        && point.y >= rect.top
                        && point.y < rect.bottom
                };
                if !over_foreground {
                    let hwnd = WindowFromPoint(point);
                    if hwnd != foreground && is_scrcpy_hwnd(hwnd) {
                        // Hover/scroll over a non-foreground
                        // scrcpy window: swallow so it is not
                        // forwarded as hover-touch/scroll into
                        // that display. Do not steal focus —
                        // switching pages is a click's job, and
                        // clicks are retained above.
                        return LRESULT(1);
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
