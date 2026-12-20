//! Single-instance guard via a named mutex. A second launch finds the
//! existing main window by title, restores/foregrounds it, and exits.

pub enum InstanceGuard {
    /// We are the first instance; keep this alive for the process lifetime.
    Primary(PrimaryGuard),
    /// Another instance is running and has been activated.
    AlreadyRunning,
}

pub struct PrimaryGuard {
    #[cfg(windows)]
    handle: isize,
}

#[cfg(windows)]
impl Drop for PrimaryGuard {
    fn drop(&mut self) {
        use windows::Win32::Foundation::{CloseHandle, HANDLE};
        unsafe {
            let _ = CloseHandle(HANDLE(self.handle as *mut core::ffi::c_void));
        }
    }
}

#[cfg(windows)]
pub fn acquire(window_title: &str) -> InstanceGuard {
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS};
    use windows::Win32::System::Threading::CreateMutexW;
    use windows::Win32::UI::WindowsAndMessaging::{
        FindWindowW, IsIconic, SetForegroundWindow, ShowWindow, SW_RESTORE,
    };

    let mutex_name: Vec<u16> = "Local\\ScrcpyGpuiManager.SingleInstance\0"
        .encode_utf16()
        .collect();
    unsafe {
        match CreateMutexW(None, false, PCWSTR(mutex_name.as_ptr())) {
            Ok(handle) => {
                if GetLastError() == ERROR_ALREADY_EXISTS {
                    // Activate the existing window, then let caller exit.
                    let title: Vec<u16> = format!("{window_title}\0").encode_utf16().collect();
                    if let Ok(hwnd) = FindWindowW(None, PCWSTR(title.as_ptr())) {
                        if IsIconic(hwnd).as_bool() {
                            let _ = ShowWindow(hwnd, SW_RESTORE);
                        }
                        let _ = SetForegroundWindow(hwnd);
                    }
                    let _ = windows::Win32::Foundation::CloseHandle(handle);
                    InstanceGuard::AlreadyRunning
                } else {
                    InstanceGuard::Primary(PrimaryGuard {
                        handle: handle.0 as isize,
                    })
                }
            }
            // If mutex creation itself fails, run anyway rather than
            // refusing to start.
            Err(_) => InstanceGuard::Primary(PrimaryGuard { handle: 0 }),
        }
    }
}

#[cfg(not(windows))]
pub fn acquire(_window_title: &str) -> InstanceGuard {
    InstanceGuard::Primary(PrimaryGuard {})
}
