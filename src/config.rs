//! Persistent configuration and shared data types.
//!
//! Storage: `config.json` next to the exe (user-approved relaxation
//! of the old single-file rule — a whole JSON blob does not belong
//! in the registry). If the exe directory is not writable, falls
//! back to `%APPDATA%\ScrcpyGpuiManager\config.json` and says so in
//! the startup log. First run migrates the legacy registry value
//! (`HKCU\Software\ScrcpyGpuiManager`, `ConfigJson`) into the file;
//! the registry value is left in place, never deleted.

use serde::{Deserialize, Serialize};

pub const APP_TITLE: &str = "Scrcpy GPUI Manager";

/// Global launch parameters, edited via the header
/// 「修改默认参数」 popup and saved to `config.json` (defaults are the portrait 1080x1920/320, window height =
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
    /// Software encoder name when this session runs beyond the
    /// hardware-encoder limit (3rd+ stream): started immediately
    /// on a (sw) encoder instead of queueing. None = hardware.
    #[serde(default)]
    pub software_encoder: Option<String>,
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
            software_encoder: None,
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
    /// Persisted in `config.json`.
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

/// Insert or overwrite one last-closed position entry. Pure
/// function so the position table is black-box testable without
/// a window. Returns true when the table changed.
pub fn upsert_position(
    table: &mut Vec<LastWindowPosition>,
    key: &str,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    maximized: bool,
) -> bool {
    match table.iter_mut().find(|p| p.key == key) {
        Some(slot) => {
            if (slot.x, slot.y, slot.w, slot.h, slot.maximized) == (x, y, w, h, maximized) {
                false
            } else {
                slot.x = x;
                slot.y = y;
                slot.w = w;
                slot.h = h;
                slot.maximized = maximized;
                true
            }
        }
        None => {
            table.push(LastWindowPosition {
                key: key.to_string(),
                x,
                y,
                w,
                h,
                maximized,
            });
            true
        }
    }
}

/// Where the config file lives, in priority order.
pub fn config_paths() -> (std::path::PathBuf, Option<std::path::PathBuf>) {
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|d| d.to_path_buf()))
        .unwrap_or_else(|| std::path::PathBuf::from("."));
    let primary = exe_dir.join("config.json");
    let fallback = std::env::var_os("APPDATA").map(|appdata| {
        std::path::PathBuf::from(appdata)
            .join("ScrcpyGpuiManager")
            .join("config.json")
    });
    (primary, fallback)
}

/// Load config, returning human-readable notes for the startup log
/// (migration / fallback / corruption). Never silently loses the
/// old settings: file (exe dir, then %APPDATA%) wins; if no file
/// exists, the legacy registry value is migrated into the file.
pub fn load_with_report() -> (AppConfig, Vec<String>) {
    let (primary, fallback) = config_paths();
    load_from(&primary, fallback.as_deref(), registry_read())
}

fn load_from(
    primary: &std::path::Path,
    fallback: Option<&std::path::Path>,
    legacy_registry_json: Option<String>,
) -> (AppConfig, Vec<String>) {
    let mut notes = Vec::new();
    for (path, is_fallback) in
        std::iter::once((primary, false)).chain(fallback.map(|p| (p, true)))
    {
        match std::fs::read_to_string(path) {
            Ok(text) => match serde_json::from_str::<AppConfig>(&text) {
                Ok(cfg) => {
                    if is_fallback {
                        notes.push(format!(
                            "配置：exe 同目录 config.json 不可用，已从回退路径读取 {}",
                            path.display()
                        ));
                    }
                    return (cfg, notes);
                }
                Err(e) => notes.push(format!(
                    "配置：{} 解析失败（{e}），继续尝试其他来源，未覆盖原文件",
                    path.display()
                )),
            },
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                notes.push(format!("配置：读取 {} 失败（{e}）", path.display()));
            }
            Err(_) => {}
        }
    }
    // No usable file: migrate the legacy registry config if present.
    if let Some(json) = legacy_registry_json {
        match serde_json::from_str::<AppConfig>(&json) {
            Ok(cfg) => {
                match write_config(primary, fallback, &cfg) {
                    Ok(path) => notes.push(format!(
                        "配置：已将旧注册表配置（HKCU\\Software\\ScrcpyGpuiManager\\ConfigJson）迁移到 {}；注册表旧值保留未删，之后以 config.json 为准",
                        path.display()
                    )),
                    Err(e) => notes.push(format!(
                        "配置：旧注册表配置已读取，但写入 config.json 失败（{e}），本次先用迁移值运行"
                    )),
                }
                return (cfg, notes);
            }
            Err(e) => notes.push(format!("配置：旧注册表配置解析失败（{e}），使用默认配置")),
        }
    }
    (AppConfig::default(), notes)
}

/// Save config to `config.json` next to the exe; if that directory
/// is not writable, fall back to %APPDATA%. Returns the path used
/// so callers can log a fallback instead of failing silently.
pub fn save(cfg: &AppConfig) -> std::io::Result<std::path::PathBuf> {
    let (primary, fallback) = config_paths();
    write_config(&primary, fallback.as_deref(), cfg)
}

fn write_config(
    primary: &std::path::Path,
    fallback: Option<&std::path::Path>,
    cfg: &AppConfig,
) -> std::io::Result<std::path::PathBuf> {
    let json = serde_json::to_string_pretty(cfg).unwrap_or_default();
    match write_atomic(primary, &json) {
        Ok(()) => Ok(primary.to_path_buf()),
        Err(primary_err) => match fallback {
            Some(path) => {
                if let Some(dir) = path.parent() {
                    let _ = std::fs::create_dir_all(dir);
                }
                write_atomic(path, &json).map(|()| path.to_path_buf()).map_err(|_| primary_err)
            }
            None => Err(primary_err),
        },
    }
}

/// Write via a sibling temp file + rename so a crash mid-write
/// cannot truncate the only copy of the config.
fn write_atomic(path: &std::path::Path, contents: &str) -> std::io::Result<()> {
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, contents)?;
    match std::fs::rename(&tmp, path) {
        Ok(()) => Ok(()),
        Err(e) => {
            let _ = std::fs::remove_file(&tmp);
            Err(e)
        }
    }
}

#[cfg(windows)]
const REG_SUBKEY: &str = "Software\\ScrcpyGpuiManager";
#[cfg(windows)]
const REG_VALUE: &str = "ConfigJson";

#[cfg(windows)]
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Legacy registry config, read only for first-run migration.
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

#[cfg(not(windows))]
fn registry_read() -> Option<String> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "scrcpy-gpui-config-test-{}-{tag}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn migrates_registry_config_to_file_once() {
        let dir = temp_dir("migrate");
        let primary = dir.join("config.json");
        let legacy = serde_json::to_string(&AppConfig {
            global_volume: 33,
            pinned_apps: vec!["com.example.app".into()],
            last_window_positions: vec![LastWindowPosition {
                key: "virtual:serial1:com.example.app".into(),
                x: 10,
                y: 20,
                w: 540,
                h: 960,
                maximized: false,
            }],
            ..Default::default()
        })
        .unwrap();
        let (cfg, notes) = load_from(&primary, None, Some(legacy));
        assert_eq!(cfg.global_volume, 33);
        assert_eq!(cfg.pinned_apps, ["com.example.app"]);
        assert_eq!(cfg.last_window_positions[0].x, 10);
        assert!(notes.iter().any(|n| n.contains("迁移")), "{notes:?}");
        // File now exists and wins over a different registry value.
        let (cfg2, notes2) =
            load_from(&primary, None, Some("{\"global_volume\":99}".into()));
        assert_eq!(cfg2.global_volume, 33);
        assert!(notes2.is_empty(), "{notes2:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn corrupt_primary_falls_back_without_overwriting() {
        let dir = temp_dir("corrupt");
        let primary = dir.join("config.json");
        let fallback = dir.join("appdata").join("config.json");
        std::fs::write(&primary, "{not json").unwrap();
        std::fs::create_dir_all(fallback.parent().unwrap()).unwrap();
        std::fs::write(&fallback, "{\"global_volume\":41}").unwrap();
        let (cfg, notes) = load_from(&primary, Some(&fallback), None);
        assert_eq!(cfg.global_volume, 41);
        assert!(notes.iter().any(|n| n.contains("解析失败")), "{notes:?}");
        assert!(notes.iter().any(|n| n.contains("回退路径")), "{notes:?}");
        assert_eq!(std::fs::read_to_string(&primary).unwrap(), "{not json");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn save_falls_back_when_primary_unwritable() {
        let dir = temp_dir("fallback");
        // Primary parent is a file, so creating config.json.tmp fails.
        let blocker = dir.join("blocker");
        std::fs::write(&blocker, "x").unwrap();
        let primary = blocker.join("config.json");
        let fallback = dir.join("appdata").join("config.json");
        let cfg = AppConfig { global_volume: 55, ..Default::default() };
        let used = write_config(&primary, Some(&fallback), &cfg).unwrap();
        assert_eq!(used, fallback);
        let (loaded, _) = load_from(&primary, Some(&fallback), None);
        assert_eq!(loaded.global_volume, 55);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn position_table_upsert_overwrites_same_key_only() {
        let mut table = Vec::new();
        assert!(upsert_position(&mut table, "virtual:S:com.a", 1, 2, 540, 960, false));
        assert!(upsert_position(&mut table, "main:S", 3, 4, 540, 960, false));
        // Same key, new rect: overwrite in place, no duplicate.
        assert!(upsert_position(&mut table, "virtual:S:com.a", 100, 0, 540, 960, true));
        assert_eq!(table.len(), 2);
        let a = table.iter().find(|p| p.key == "virtual:S:com.a").unwrap();
        assert_eq!((a.x, a.y, a.maximized), (100, 0, true));
        // Identical rect: no change reported (no dirty save churn).
        assert!(!upsert_position(&mut table, "virtual:S:com.a", 100, 0, 540, 960, true));
        // Other device/app keys untouched.
        let m = table.iter().find(|p| p.key == "main:S").unwrap();
        assert_eq!((m.x, m.y), (3, 4));
    }

    #[test]
    fn old_registry_json_shape_still_parses() {
        // Config written by registry-era builds: missing newer fields
        // must default, unknown fields must not break parsing.
        let old = r#"{"global_volume":66,"volume_locked":false,
            "params":{"res_w":720,"res_h":1280,"dpi":240},
            "future_field":true}"#;
        let cfg: AppConfig = serde_json::from_str(old).unwrap();
        assert_eq!(cfg.global_volume, 66);
        assert!(!cfg.volume_locked);
        assert_eq!(cfg.params.res_w, 720);
        assert_eq!(cfg.encoder_limit, 2);
        assert!(cfg.last_window_positions.is_empty());
    }
}
