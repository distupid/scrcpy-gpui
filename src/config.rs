//! Persistent configuration and shared data types.
//!
//! Single-file constraint: the exe must not create any other file, so
//! the config JSON lives in the registry
//! (`HKCU\Software\ScrcpyGpuiManager`, value `ConfigJson`), never in
//! a `config.json` on disk.

use serde::{Deserialize, Serialize};

pub const APP_TITLE: &str = "Scrcpy GPUI Manager";

/// Global launch parameters, edited via the header
/// 「修改默认参数」 popup and saved to the registry `ConfigJson`
/// value (defaults are the portrait 1080x1920/320, window height =
/// screen height). Every new launch (virtual display or main
/// mirror) uses these; already-running windows keep locked params.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Params {
    pub res_w: u32,
    pub res_h: u32,
    pub dpi: u32,
    pub fps: u32,
    pub bitrate_mbps: u32,
    pub codec: String, // h264 | h265 | av1
    pub audio: bool,
    pub audio_codec: String, // opus | aac | flac | raw
    pub audio_bitrate_kbps: u32,
    pub title: String,
    pub stay_awake: bool,
    pub turn_screen_off: bool,
    pub fullscreen: bool,
    pub always_on_top: bool,
    pub no_control: bool,
    pub borderless: bool,
    pub floating_toolbar: bool,
    pub remember_pos: bool,
}

impl Default for Params {
    fn default() -> Self {
        Self {
            // Portrait by default: window height = screen height,
            // 1080x1920 @ 320dpi (user-specified default).
            res_w: 1080,
            res_h: 1920,
            dpi: 320,
            fps: 60,
            bitrate_mbps: 8,
            codec: "h264".into(),
            audio: true,
            audio_codec: "opus".into(),
            audio_bitrate_kbps: 128,
            title: "虚拟屏".into(),
            stay_awake: true,
            turn_screen_off: false,
            fullscreen: false,
            always_on_top: false,
            no_control: false,
            borderless: true,
            floating_toolbar: true,
            remember_pos: true,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CardKind {
    Main,
    Virtual,
}

/// One managed scrcpy window (mirrors `ScreenCard` in the prototype).
/// `pid`/`running` are runtime state and are not persisted as truth;
/// a restored session always starts stopped (no auto-mirroring).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct WindowCard {
    pub id: u64,
    pub kind: CardKind,
    pub title: String,
    pub serial: String,
    pub device_name: String,
    pub app_name: Option<String>,
    pub package: Option<String>,
    pub params: Params,
    pub volume: u8,
    pub pinned: bool,
    pub borderless: bool,
    // Last known window rectangle on the Windows desktop.
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
    pub maximized: bool,
    /// Waiting for a free hardware-encoder slot on its device (see
    /// `encoder_limit`). Persisted so a queued card stays visibly queued;
    /// it is only auto-started when a slot frees during this session.
    pub encoder_queued: bool,
}

impl Default for WindowCard {
    fn default() -> Self {
        Self {
            id: 0,
            kind: CardKind::Virtual,
            title: "虚拟屏".into(),
            serial: String::new(),
            device_name: String::new(),
            app_name: None,
            package: None,
            params: Params::default(),
            volume: 70,
            pinned: false,
            borderless: true,
            x: 700,
            y: 0,
            w: 540,
            h: 960,
            maximized: false,
            encoder_queued: false,
        }
    }
}

/// Last-closed desktop rectangle for one launch target, kept
/// separately from `cards`: terminating an app removes its card
/// from the task list, and a virtual-display launch always creates
/// a fresh card, so position memory stored only on the card was
/// lost exactly when the user closed the window. Keyed by
/// `main:{serial}` / `virtual:{serial}:{package}`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct LastWindowPosition {
    pub key: String,
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
    pub maximized: bool,
}

impl Default for LastWindowPosition {
    fn default() -> Self {
        Self { key: String::new(), x: 700, y: 0, w: 540, h: 960, maximized: false }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    pub global_volume: u8,
    pub volume_locked: bool,
    pub tab_wifi: bool,
    pub selected_serial: Option<String>,
    pub wifi_addr: String,
    pub params: Params,
    pub cards: Vec<WindowCard>,
    pub next_card_id: u64,
    // Main window bounds (GPUI logical pixels).
    pub main_x: Option<f32>,
    pub main_y: Option<f32>,
    pub main_w: f32,
    pub main_h: f32,
    /// Max concurrent scrcpy encoder sessions per device. Default 2 is the
    /// guaranteed floor: two virtual displays, each playing a video app.
    /// The 3rd+ session queues instead of preempting a running one.
    pub encoder_limit: u32,
    /// Per-session video bitrate cap (Mbps) applied to a newly starting
    /// session while two sessions share one device (safe two-stream combo).
    pub encoder_bitrate_cap_mbps: u32,
    /// Reference height (px) for the safe two-stream pixel budget:
    /// a new session's frame area is capped at 1920 * this value, so
    /// portrait 1080x1920 passes untouched at the default 1080.
    pub encoder_max_height: u32,
    /// Packages this tool launched, most recent first. Fallback
    /// recent-use ordering when the device usage stats are unreadable.
    pub recent_apps: Vec<String>,
    /// Pinned packages, most recently pinned first. Pinned apps sort
    /// ahead of running / recent-use ordering in the app grid.
    /// Persisted in the registry `ConfigJson` value (no file).
    pub pinned_apps: Vec<String>,
    /// Allow the pin guard's destructive last resort (force-stop +
    /// relaunch on the virtual display) when every lossless
    /// pull-back mechanism is verified ineffective. Default off:
    /// restarting the app to the virtual display must not be the
    /// routine pull-back (it resets app state / playback).
    pub pin_force_restart: bool,
    /// Last-closed window rectangle per launch target (see
    /// `LastWindowPosition`); restored on the next launch of the
    /// same app / virtual display / main mirror.
    pub last_window_positions: Vec<LastWindowPosition>,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            global_volume: 70,
            volume_locked: true,
            tab_wifi: false,
            selected_serial: None,
            wifi_addr: "192.168.1.100:5555".into(),
            params: Params::default(),
            cards: Vec::new(),
            next_card_id: 1,
            main_x: None,
            main_y: None,
            main_w: 1360.0,
            main_h: 860.0,
            encoder_limit: 2,
            encoder_bitrate_cap_mbps: 8,
            encoder_max_height: 1080,
            recent_apps: Vec::new(),
            pinned_apps: Vec::new(),
            pin_force_restart: false,
            last_window_positions: Vec::new(),
        }
    }
}

/// Load config from the registry; any failure yields defaults.
/// No file is read or created.
pub fn load() -> AppConfig {
    registry_read()
        .and_then(|json| serde_json::from_str::<AppConfig>(&json).ok())
        .unwrap_or_default()
}

/// Save config to the registry. No file is created.
pub fn save(cfg: &AppConfig) -> std::io::Result<()> {
    let json = serde_json::to_string(cfg).unwrap_or_default();
    registry_write(&json)
}

#[cfg(windows)]
const REG_SUBKEY: &str = "Software\\ScrcpyGpuiManager";
#[cfg(windows)]
const REG_VALUE: &str = "ConfigJson";

#[cfg(windows)]
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

#[cfg(windows)]
fn registry_read() -> Option<String> {
    use windows::core::PCWSTR;
    use windows::Win32::System::Registry::{
        RegCloseKey, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_CURRENT_USER, KEY_READ,
        REG_SZ,
    };
    unsafe {
        let subkey = wide(REG_SUBKEY);
        let value = wide(REG_VALUE);
        let mut key = HKEY::default();
        if RegOpenKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(subkey.as_ptr()),
            Some(0),
            KEY_READ,
            &mut key,
        )
        .0 != 0
        {
            return None;
        }
        let mut kind = REG_SZ;
        let mut len: u32 = 0;
        let sized = RegQueryValueExW(
            key,
            PCWSTR(value.as_ptr()),
            None,
            Some(&mut kind),
            None,
            Some(&mut len),
        );
        if sized.0 != 0 || len == 0 {
            let _ = RegCloseKey(key);
            return None;
        }
        let mut buf = vec![0u8; len as usize];
        let read = RegQueryValueExW(
            key,
            PCWSTR(value.as_ptr()),
            None,
            Some(&mut kind),
            Some(buf.as_mut_ptr()),
            Some(&mut len),
        );
        let _ = RegCloseKey(key);
        if read.0 != 0 {
            return None;
        }
        buf.truncate(len as usize);
        let units: Vec<u16> = buf
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .take_while(|u| *u != 0)
            .collect();
        String::from_utf16(&units).ok()
    }
}

#[cfg(windows)]
fn registry_write(json: &str) -> std::io::Result<()> {
    use windows::core::PCWSTR;
    use windows::Win32::System::Registry::{
        RegCloseKey, RegCreateKeyExW, RegSetValueExW, HKEY, HKEY_CURRENT_USER, KEY_WRITE,
        REG_OPTION_NON_VOLATILE, REG_SZ,
    };
    unsafe {
        let subkey = wide(REG_SUBKEY);
        let value = wide(REG_VALUE);
        let data = wide(json);
        let bytes: Vec<u8> = data.iter().flat_map(|u| u.to_le_bytes()).collect();
        let mut key = HKEY::default();
        let created = RegCreateKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(subkey.as_ptr()),
            Some(0),
            PCWSTR::null(),
            REG_OPTION_NON_VOLATILE,
            KEY_WRITE,
            None,
            &mut key,
            None,
        );
        if created.0 != 0 {
            return Err(std::io::Error::from_raw_os_error(created.0 as i32));
        }
        let set = RegSetValueExW(key, PCWSTR(value.as_ptr()), Some(0), REG_SZ, Some(&bytes));
        let _ = RegCloseKey(key);
        if set.0 != 0 {
            return Err(std::io::Error::from_raw_os_error(set.0 as i32));
        }
        Ok(())
    }
}

#[cfg(not(windows))]
fn registry_read() -> Option<String> {
    None
}

#[cfg(not(windows))]
fn registry_write(_json: &str) -> std::io::Result<()> {
    Ok(())
}
