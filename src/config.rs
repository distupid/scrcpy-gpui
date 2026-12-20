//! Persistent configuration (`config.json`) and shared data types.
//!
//! Location policy: prefer `config.json` next to the exe (portable use);
//! if that directory is not writable, fall back to
//! `%APPDATA%\ScrcpyGpuiManager\config.json`.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

pub const APP_NAME: &str = "ScrcpyGpuiManager";
pub const APP_TITLE: &str = "Scrcpy GPUI Manager";

/// Right-hand new-display parameter form (mirrors `Params` in the prototype).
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

impl Params {
    /// One-click defaults for a new virtual display.
    pub fn virtual_default() -> Self {
        Self::default()
    }
    /// One-click defaults for the main mirror.
    pub fn main_default() -> Self {
        Self {
            borderless: false,
            title: "主镜像".into(),
            ..Self::default()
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
    pub icon_path: Option<String>,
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
            icon_path: None,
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
    pub launch_mode: String, // main | new | existing
    pub apps_open: bool,
    pub log_open: bool,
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
            launch_mode: "new".into(),
            apps_open: true,
            log_open: true,
            main_x: None,
            main_y: None,
            main_w: 1360.0,
            main_h: 860.0,
            encoder_limit: 2,
            encoder_bitrate_cap_mbps: 8,
            encoder_max_height: 1080,
        }
    }
}

fn exe_dir() -> Option<PathBuf> {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.to_path_buf()))
}

fn appdata_dir() -> Option<PathBuf> {
    std::env::var_os("APPDATA").map(|d| PathBuf::from(d).join(APP_NAME))
}

/// Directory that holds runtime files extracted from the exe:
/// `%LOCALAPPDATA%\ScrcpyGpuiManager\runtime\`.
pub fn runtime_dir() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    base.join(APP_NAME).join("runtime")
}

/// Local cache for app icons: `%LOCALAPPDATA%\ScrcpyGpuiManager\icons\`.
pub fn icon_cache_dir() -> PathBuf {
    runtime_dir()
        .parent()
        .map(|p| p.join("icons"))
        .unwrap_or_else(|| std::env::temp_dir().join("scrcpy-gpui-icons"))
}

fn dir_writable(dir: &PathBuf) -> bool {
    let probe = dir.join(".scrcpy-gpui-write-test");
    match std::fs::write(&probe, b"") {
        Ok(()) => {
            let _ = std::fs::remove_file(&probe);
            true
        }
        Err(_) => false,
    }
}

/// Resolve where config.json lives, creating the fallback dir if needed.
pub fn config_path() -> PathBuf {
    if let Some(dir) = exe_dir() {
        let candidate = dir.join("config.json");
        if candidate.exists() || dir_writable(&dir) {
            return candidate;
        }
    }
    let dir = appdata_dir().unwrap_or_else(std::env::temp_dir);
    let _ = std::fs::create_dir_all(&dir);
    dir.join("config.json")
}

pub fn load() -> (AppConfig, PathBuf) {
    let path = config_path();
    let cfg = std::fs::read_to_string(&path)
        .ok()
        .and_then(|s| serde_json::from_str::<AppConfig>(&s).ok())
        .unwrap_or_default();
    (cfg, path)
}

pub fn save(cfg: &AppConfig, path: &PathBuf) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::to_string_pretty(cfg).unwrap_or_default())?;
    std::fs::rename(&tmp, path)
}
