//! GPUI native UI: 1:1 layout reproduction of docs/ui-prototype/App.tsx.
//! Colors/sizes come from docs/ui-prototype/index.css (see docs/LAYOUT.md).
//! No live preview anywhere: cards and app entries show icon + status only.

use crate::apps::{self, UserApp};
use crate::config::{self, AppConfig, CardKind, LastWindowPosition, Params, WindowCard, APP_TITLE};
use crate::device::{explain_error_zh, fmt_kb, Adb};
use crate::scrcpy::{self, ProcessManager, Runtime};
use crate::{display_pin, helper, volume, window_state};
use gpui::{
    div, img, prelude::*, px, rgb, ClipboardItem, Context, Div, FocusHandle,
    FontWeight, Image, KeyDownEvent, ObjectFit, SharedString, Window,
};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::time::Duration;

// ---- palette (index.css) ----
const BG: u32 = 0x14161a;
const TITLEBAR: u32 = 0x1b1e24;
const PANEL: u32 = 0x1e2127;
const PANEL2: u32 = 0x23272f;
const PANEL3: u32 = 0x191c21;
const INSET: u32 = 0x15181d;
const BORDER: u32 = 0x30363f;
const BORDER_SOFT: u32 = 0x282d36;
const TEXT: u32 = 0xe6e9ee;
const MUTED: u32 = 0x9aa3b0;
const FAINT: u32 = 0x6e7785;
const ACCENT: u32 = 0x4f9cf9;
const ACCENT_DIM: u32 = 0x1d3552;
const GREEN: u32 = 0x3fb97c;
const AMBER: u32 = 0xe0a63c;
const RED: u32 = 0xe05d5d;
const PRIMARY: u32 = 0x2563b8;
const PRIMARY_BORDER: u32 = 0x2f74d1;
const PURPLE: u32 = 0xc4b5fd;
const LOG_BG: u32 = 0x101216;


mod controls;
mod logic;
mod render;
mod state;
mod view_model;

use controls::*;
use state::*;

fn now_hms() -> String {
    // Local time without a chrono dependency: derive from SystemTime in UTC
    // is wrong for display, so use the Win32 local time on Windows.
    #[cfg(windows)]
    unsafe {
        use windows::Win32::System::SystemInformation::GetLocalTime;
        let t = GetLocalTime();
        return format!("{:02}:{:02}:{:02}", t.wHour, t.wMinute, t.wSecond);
    }
    #[cfg(not(windows))]
    {
        let secs = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        format!(
            "{:02}:{:02}:{:02}",
            (secs / 3600) % 24,
            (secs / 60) % 60,
            secs % 60
        )
    }
}


/// Root view: composition of grouped sub-state (see `state`)
/// plus core handles (config/runtime/adb/processes/channels).
/// Behaviour in `logic`, drawing in `render`/`controls`,
/// pure view-model computation in `view_model`.
pub struct AppView {
    cfg: AppConfig,
    runtime: Runtime,
    procs: ProcessManager,
    device: DeviceState,
    app_list: AppListState,
    pin: PinState,
    ui: UiState,
    tx: Sender<UiEvent>,
    rx: Receiver<UiEvent>,
    proc_log_tx: Sender<(u64, String)>,
    proc_log_rx: Receiver<(u64, String)>,
    tick_count: u64,
    scrcpy_version_label: String,
    adb_version_label: String,
    dirty_config: bool,
    /// Volume worker: UI only enqueues (serial, percent); a
    /// background thread coalesces and sets the phone media
    /// volume via adb (see volume.rs).
    vol_tx: Sender<(String, u8)>,
    /// Resident on-device helpers (lock per card, guard per
    /// device). Primary virtual-display lock; display_pin
    /// dumpsys guard is the fallback.
    helpers: helper::HelperManager,
    /// serial|codec -> software encoder name (None = none found).
    sw_encoder_cache: HashMap<String, Option<String>>,
    /// serial|codec lookups running in background (UI never
    /// runs --list-encoders synchronously).
    sw_lookup_pending: HashSet<String>,
    /// Watchdog: last tick duration over threshold already
    /// logged at (dedupe), and worst tick seen this session.
    tick_warn_at: Option<std::time::Instant>,
}
