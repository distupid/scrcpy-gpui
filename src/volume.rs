//! Per-process volume via WASAPI audio sessions.
//!
//! Enumerates sessions on every active render endpoint
//! (`IMMDeviceEnumerator` -> `IAudioSessionManager2` ->
//! `IAudioSessionEnumerator`), matches `IAudioSessionControl2::GetProcessId`
//! against the scrcpy PID, and sets `ISimpleAudioVolume::SetMasterVolume`.
//! This is the same mechanism as the Windows volume mixer, so it works
//! regardless of scrcpy's own audio options. Note a session only appears
//! after the process has produced audio; callers retry on a timer.
//!
//! Robustness (the old version's "音量锁定不工作" root causes):
//! - One bad session aborted the whole batch: expired/disconnected
//!   sessions make `GetProcessId`/`cast` fail, and the old code
//!   propagated that with `?`, so the target session was never
//!   adjusted and the error was swallowed by the worker thread.
//!   Now every session is best-effort (`continue` on error).
//! - Only the default *console* endpoint was checked; if scrcpy's
//!   audio went to another active render device (HDMI/USB headset
//!   as multimedia default), its session was never seen. Now all
//!   active render endpoints are enumerated.
//! - The result (adjusted count / error) is returned to the caller
//!   for logging instead of being discarded.

#[cfg(windows)]
mod imp {
    use windows::core::{Interface, GUID};
    use windows::Win32::Media::Audio::{
        eRender, IAudioSessionControl2, IAudioSessionManager2, IMMDeviceEnumerator,
        ISimpleAudioVolume, MMDeviceEnumerator, DEVICE_STATE_ACTIVE,
    };
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_ALL, COINIT_MULTITHREADED,
    };

    const SESSION_GUID: GUID = GUID::from_u128(0x5c2b_9f31_7a4d_4e6a_9b1c_2d3e4f506172);

    /// Set volumes for many PIDs across all active render
    /// endpoints. Returns how many sessions were adjusted.
    /// The UI only enqueues; a coalescing worker thread calls this
    /// off the UI thread so slider drags never stutter.
    pub fn set_process_volumes(targets: &[(u32, u8)]) -> Result<usize, String> {
        if targets.is_empty() {
            return Ok(0);
        }
        unsafe {
            // S_FALSE (already initialized on this thread) is fine;
            // only balance CoUninitialize when we initialized.
            let hr = CoInitializeEx(None, COINIT_MULTITHREADED);
            let result = (|| -> Result<usize, String> {
                let enumerator: IMMDeviceEnumerator =
                    CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
                        .map_err(|e| format!("WASAPI 设置音量失败：{e}"))?;
                let devices = enumerator
                    .EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)
                    .map_err(|e| format!("WASAPI 设置音量失败：{e}"))?;
                let mut adjusted = 0usize;
                let mut seen_pids: Vec<u32> = Vec::new();
                for d in 0..devices.GetCount().unwrap_or(0) {
                    let Ok(device) = devices.Item(d) else { continue };
                    let Ok(manager) =
                        device.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None)
                    else {
                        continue;
                    };
                    let Ok(sessions) = manager.GetSessionEnumerator() else {
                        continue;
                    };
                    let Ok(count) = sessions.GetCount() else { continue };
                    for i in 0..count {
                        // Best-effort per session: expired sessions
                        // fail GetProcessId/cast and must not abort
                        // the batch (old bug: `?` here killed the
                        // whole lock application).
                        let Ok(control) = sessions.GetSession(i) else {
                            continue;
                        };
                        let Ok(control2) = control.cast::<IAudioSessionControl2>()
                        else {
                            continue;
                        };
                        let Ok(pid) = control2.GetProcessId() else {
                            continue;
                        };
                        if pid == 0 {
                            continue; // system sounds session
                        }
                        seen_pids.push(pid);
                        let Some((_, vol)) =
                            targets.iter().find(|(p, _)| *p == pid)
                        else {
                            continue;
                        };
                        let scalar = ((*vol).min(100) as f32) / 100.0;
                        let Ok(volume) = control.cast::<ISimpleAudioVolume>()
                        else {
                            continue;
                        };
                        if volume.SetMasterVolume(scalar, &SESSION_GUID).is_ok() {
                            let _ = volume.SetMute(scalar <= 0.0, &SESSION_GUID);
                            adjusted += 1;
                        }
                    }
                }
                if adjusted == 0 {
                    // Diagnostic: which PIDs DO have sessions, so the
                    // log shows whether scrcpy simply has no audio
                    // session yet vs. a PID mismatch.
                    seen_pids.sort_unstable();
                    seen_pids.dedup();
                    let want: Vec<String> =
                        targets.iter().map(|(p, _)| p.to_string()).collect();
                    return Err(format!(
                        "未找到目标进程的音频会话（目标 PID {}；当前有会话的 PID {:?}；scrcpy 尚未出声时会话不存在，出声后锁定重试会自动生效）",
                        want.join(","),
                        seen_pids
                    ));
                }
                Ok(adjusted)
            })();
            if hr.is_ok() {
                CoUninitialize();
            }
            result
        }
    }
}

#[cfg(windows)]
pub use imp::set_process_volumes;

#[cfg(not(windows))]
pub fn set_process_volumes(_targets: &[(u32, u8)]) -> Result<usize, String> {
    Err("WASAPI 仅在 Windows 上可用".into())
}
