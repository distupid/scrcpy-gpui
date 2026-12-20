//! Per-process volume via WASAPI audio sessions.
//!
//! Enumerates sessions on the default render endpoint
//! (`IMMDeviceEnumerator` -> `IAudioSessionManager2` ->
//! `IAudioSessionEnumerator`), matches `IAudioSessionControl2::GetProcessId`
//! against the scrcpy PID, and sets `ISimpleAudioVolume::SetMasterVolume`.
//! This is the same mechanism as the Windows volume mixer, so it works
//! regardless of scrcpy's own audio options. Note a session only appears
//! after the process has produced audio; callers retry on a timer.

#[cfg(windows)]
mod imp {
    use windows::core::{Interface, GUID, PCWSTR};
    use windows::Win32::Media::Audio::{
        eConsole, eRender, IAudioSessionControl2, IAudioSessionManager2, IMMDeviceEnumerator,
        ISimpleAudioVolume, MMDeviceEnumerator,
    };
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_ALL, COINIT_MULTITHREADED,
    };

    const SESSION_GUID: GUID = GUID::from_u128(0x5c2b_9f31_7a4d_4e6a_9b1c_2d3e4f506172);

    /// Set volume (0..=100) for every audio session owned by `pid`.
    /// Returns how many sessions were adjusted (0 = not playing yet).
    pub fn set_process_volume(pid: u32, volume_0_100: u8) -> Result<usize, String> {
        let scalar = (volume_0_100.min(100) as f32) / 100.0;
        unsafe {
            // COM may already be initialized by GPUI on this thread;
            // S_FALSE / RPC_E_CHANGED_MODE are both fine to proceed.
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            let result = (|| -> windows::core::Result<usize> {
                let enumerator: IMMDeviceEnumerator =
                    CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
                let device = enumerator.GetDefaultAudioEndpoint(eRender, eConsole)?;
                let manager: IAudioSessionManager2 = device.Activate(CLSCTX_ALL, None)?;
                let sessions = manager.GetSessionEnumerator()?;
                let count = sessions.GetCount()?;
                let mut adjusted = 0usize;
                for i in 0..count {
                    let control = sessions.GetSession(i)?;
                    let control2: IAudioSessionControl2 = control.cast()?;
                    if control2.GetProcessId()? == pid {
                        let volume: ISimpleAudioVolume = control.cast()?;
                        volume.SetMasterVolume(scalar, &SESSION_GUID)?;
                        volume.SetMute(scalar <= 0.0, &SESSION_GUID)?;
                        adjusted += 1;
                    }
                }
                Ok(adjusted)
            })();
            CoUninitialize();
            result.map_err(|e| format!("WASAPI 设置音量失败：{e}"))
        }
    }

    /// Set volumes for many PIDs with ONE session enumeration.
    /// The UI used to call set_process_volume per window on the UI
    /// thread (full COM enumeration each time), which made the
    /// global-volume slider stutter. Callers now go through a
    /// coalescing worker thread + this batch entry point.
    pub fn set_process_volumes(targets: &[(u32, u8)]) -> Result<usize, String> {
        if targets.is_empty() {
            return Ok(0);
        }
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            let result = (|| -> windows::core::Result<usize> {
                let enumerator: IMMDeviceEnumerator =
                    CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
                let device = enumerator.GetDefaultAudioEndpoint(eRender, eConsole)?;
                let manager: IAudioSessionManager2 = device.Activate(CLSCTX_ALL, None)?;
                let sessions = manager.GetSessionEnumerator()?;
                let mut adjusted = 0usize;
                for i in 0..sessions.GetCount()? {
                    let control = sessions.GetSession(i)?;
                    let control2: IAudioSessionControl2 = control.cast()?;
                    let pid = control2.GetProcessId()?;
                    if let Some((_, vol)) = targets.iter().find(|(p, _)| *p == pid) {
                        let scalar = ((*vol).min(100) as f32) / 100.0;
                        let volume: ISimpleAudioVolume = control.cast()?;
                        volume.SetMasterVolume(scalar, &SESSION_GUID)?;
                        volume.SetMute(scalar <= 0.0, &SESSION_GUID)?;
                        adjusted += 1;
                    }
                }
                Ok(adjusted)
            })();
            CoUninitialize();
            result.map_err(|e| format!("WASAPI 设置音量失败：{e}"))
        }
    }

    /// Current volume (0..=100) of the first session owned by `pid`.
    pub fn get_process_volume(pid: u32) -> Option<u8> {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            let result = (|| -> windows::core::Result<Option<u8>> {
                let enumerator: IMMDeviceEnumerator =
                    CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
                let device = enumerator.GetDefaultAudioEndpoint(eRender, eConsole)?;
                let manager: IAudioSessionManager2 = device.Activate(CLSCTX_ALL, None)?;
                let sessions = manager.GetSessionEnumerator()?;
                for i in 0..sessions.GetCount()? {
                    let control = sessions.GetSession(i)?;
                    let control2: IAudioSessionControl2 = control.cast()?;
                    if control2.GetProcessId()? == pid {
                        let volume: ISimpleAudioVolume = control.cast()?;
                        return Ok(Some((volume.GetMasterVolume()? * 100.0).round() as u8));
                    }
                }
                Ok(None)
            })();
            CoUninitialize();
            result.ok().flatten()
        }
    }

    // Keep PCWSTR referenced so feature set stays minimal but complete.
    #[allow(dead_code)]
    fn _unused(_: PCWSTR) {}
}

#[cfg(windows)]
pub use imp::{get_process_volume, set_process_volume, set_process_volumes};

#[cfg(not(windows))]
pub fn set_process_volume(_pid: u32, _volume_0_100: u8) -> Result<usize, String> {
    Err("WASAPI 仅在 Windows 上可用".into())
}
#[cfg(not(windows))]
pub fn set_process_volumes(_targets: &[(u32, u8)]) -> Result<usize, String> {
    Err("WASAPI 仅在 Windows 上可用".into())
}
#[cfg(not(windows))]
pub fn get_process_volume(_pid: u32) -> Option<u8> {
    None
}
