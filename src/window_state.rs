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

    /// One EnumWindows snapshot serving every running card
    /// (tick used to snapshot the whole desktop once per card).
    pub fn rects_for_pids(pids: &[u32]) -> HashMap<u32, WindowRect> {
        let snap = snapshot();
        pids.iter()
            .filter_map(|pid| snap.by_pid.get(pid).map(|(_, r)| (*pid, *r)))
            .collect()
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
pub use imp::{bring_to_front, rect_for_pid_or_title, rects_for_pids, screen_height};

#[cfg(not(windows))]
pub fn rect_for_pid_or_title(_pid: Option<u32>, _title: &str) -> Option<WindowRect> {
    None
}
#[cfg(not(windows))]
pub fn rects_for_pids(_pids: &[u32]) -> std::collections::HashMap<u32, WindowRect> {
    std::collections::HashMap::new()
}
#[cfg(not(windows))]
pub fn bring_to_front(_pid: Option<u32>, _title: &str) -> bool {
    false
}
#[cfg(not(windows))]
pub fn screen_height() -> i32 {
    1080
}

// ---------- window event watch (no global mouse hook) ----------
//
// The WH_MOUSE_LL hover/scroll isolation hook was removed: a
// low-level hook can be silently removed by Windows after a
// slow callback (LowLevelHooksTimeout ~300ms), exactly when the
// machine is busiest, and it taxed every mouse event system-
// wide. Trade-off, stated plainly: hover/wheel over a
// non-foreground scrcpy window is no longer filtered (click
// control was and remains untouched). What replaces the hook is
// SetWinEventHook observing scrcpy window move/size-end events
// so last-closed positions are sampled the moment a drag ends,
// not only on the 500ms UI tick.

#[cfg(windows)]
mod win_event {
    use std::collections::HashSet;
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
    use std::sync::RwLock;
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::Accessibility::{
        SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        DispatchMessageW, GetMessageW, GetWindowThreadProcessId,
        TranslateMessage, EVENT_OBJECT_LOCATIONCHANGE,
        EVENT_SYSTEM_MOVESIZEEND, MSG, WINEVENT_OUTOFCONTEXT,
        WINEVENT_SKIPOWNPROCESS,
    };

    static SCRCPY_PIDS: RwLock<Option<HashSet<u32>>> = RwLock::new(None);
    static STARTED: AtomicBool = AtomicBool::new(false);
    /// Bumped on every scrcpy window move/size-end; the UI tick
    /// compares it to sample positions promptly after a drag.
    static MOVE_EVENTS: AtomicU64 = AtomicU64::new(0);

    pub fn update_scrcpy_pids(pids: &[u32]) {
        if let Ok(mut slot) = SCRCPY_PIDS.write() {
            *slot = Some(pids.iter().copied().collect());
        }
        if !pids.is_empty() && !STARTED.swap(true, Ordering::SeqCst) {
            std::thread::spawn(event_thread);
        }
    }

    pub fn move_event_count() -> u64 {
        MOVE_EVENTS.load(Ordering::Relaxed)
    }

    unsafe extern "system" fn win_event_proc(
        _hook: HWINEVENTHOOK,
        _event: u32,
        hwnd: HWND,
        _id_object: i32,
        _id_child: i32,
        _thread: u32,
        _time: u32,
    ) {
        if hwnd.is_invalid() {
            return;
        }
        let mut pid: u32 = 0;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        let is_scrcpy = pid != 0
            && SCRCPY_PIDS
                .try_read()
                .ok()
                .and_then(|slot| slot.as_ref().map(|set| set.contains(&pid)))
                .unwrap_or(false);
        if is_scrcpy {
            MOVE_EVENTS.fetch_add(1, Ordering::Relaxed);
        }
    }

    fn event_thread() {
        unsafe {
            let hook = SetWinEventHook(
                EVENT_SYSTEM_MOVESIZEEND,
                EVENT_OBJECT_LOCATIONCHANGE,
                None,
                Some(win_event_proc),
                0,
                0,
                WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
            );
            if hook.is_invalid() {
                STARTED.store(false, Ordering::SeqCst);
                return;
            }
            // Out-of-context WinEvent hooks need a message loop
            // on the installing thread.
            let mut msg = MSG::default();
            while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            let _ = UnhookWinEvent(hook);
            STARTED.store(false, Ordering::SeqCst);
        }
    }
}

#[cfg(windows)]
pub use win_event::{move_event_count, update_scrcpy_pids};

#[cfg(not(windows))]
pub fn update_scrcpy_pids(_pids: &[u32]) {}

#[cfg(not(windows))]
pub fn move_event_count() -> u64 {
    0
}
