//! GPUI native UI: 1:1 layout reproduction of docs/ui-prototype/App.tsx.
//! Colors/sizes come from docs/ui-prototype/index.css (see docs/LAYOUT.md).
//! No live preview anywhere: cards and app entries show icon + status only.

use crate::apps::{self, UserApp};
use crate::config::{self, AppConfig, CardKind, Params, WindowCard, APP_TITLE};
use crate::device::{explain_error_zh, fmt_kb, Adb, Device, DeviceInfo};
use crate::scrcpy::{self, ProcessManager, Runtime};
use crate::{display_pin, volume, window_state};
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

#[derive(Clone, Copy, PartialEq, Eq)]
enum LogLevel {
    Cmd,
    Ok,
    Warn,
    Err,
    Info,
}

#[derive(Clone)]
struct LogLine {
    time: String,
    level: LogLevel,
    text: String,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Field {
    Wifi,
    Search,
    ParamResW,
    ParamResH,
    ParamDpi,
    ParamFps,
    ParamBitrate,
    ParamAudioBitrate,
    ParamTitle,
    ShellCmd,
}

/// Draft state for the 「修改默认参数」 popup: numeric fields are
/// edited as text and parsed/clamped on save; toggles/cycles edit
/// `params` directly. Cancel discards the whole draft.
struct ParamsDraft {
    params: Params,
    res_w: String,
    res_h: String,
    dpi: String,
    fps: String,
    bitrate: String,
    audio_bitrate: String,
    title: String,
    encoder_limit: u32,
    pin_force_restart: bool,
}

enum UiEvent {
    RunningApps(
        HashSet<String>,
        Vec<(String, u32)>,
        HashMap<String, u64>,
        String,
    ),
    DeviceInfo(DeviceInfo, String),
    AppShell(Result<String, String>),
    PinLog(Option<u64>, String, bool), // (card_id, message, is_error); empty message = guard done
    DisplayPinned(u64, u32), // card_id, virtual display id
    Devices(Result<Vec<Device>, String>),
    WifiConnected(Result<String, String>, String),
    Wireless(Result<(String, Vec<String>), String>),
    Apps(Result<(Vec<UserApp>, Vec<String>), String>, String, Vec<String>),
    Icons(Vec<(String, Arc<Image>)>, Vec<String>),
    ShellOutput(String),
    VolumeLog(String),
}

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

pub struct AppView {
    cfg: AppConfig,
    runtime: Runtime,
    adb: Adb,
    procs: ProcessManager,
    devices: Vec<Device>,
    wifi_connected: bool,
    apps: Vec<UserApp>,
    apps_fetched_for: Option<String>,
    fetching_apps: bool,
    refreshing: bool,
    selected_app: Option<String>, // package
    search: String,
    logs: Vec<LogLine>,
    status: String,
    focus: FocusHandle,
    focused_field: Option<Field>,
    tx: Sender<UiEvent>,
    rx: Receiver<UiEvent>,
    proc_log_tx: Sender<(u64, String)>,
    proc_log_rx: Receiver<(u64, String)>,
    tick_count: u64,
    scrcpy_version_label: String,
    adb_version_label: String,
    dirty_config: bool,
    /// Packages with a live process on the designated device
    /// (green-dot running state in the app grid).
    running_packages: HashSet<String>,
    /// package -> display ids its task(s) live on (0 = 主屏, >0 = 虚拟屏),
    /// from the same dumpsys poll; drives the per-app status badge.
    app_displays: HashMap<String, Vec<u32>>,
    fetching_running: bool,
    log_expanded: bool,
    /// card_id -> virtual display id discovered after start; the
    /// guard poll keeps the card's app pinned to it.
    pinned_displays: HashMap<u64, u32>,
    pin_check_in_flight: bool,
    /// card_id -> earliest next pull-back attempt after a verified
    /// failure, so a ROM that refuses every mechanism is retried
    /// every ~5s instead of spamming dumpsys/log every guard tick.
    pin_cooldown: HashMap<u64, std::time::Instant>,
    /// Volume worker: UI only enqueues (pid, volume); a background
    /// thread coalesces and applies via one WASAPI enumeration.
    vol_tx: Sender<(u32, u8)>,
    /// Session-only in-memory icon cache: "serial|package" -> icon.
    /// Icons are never written to disk (single-file constraint).
    icon_cache: HashMap<String, Arc<Image>>,
    /// Left-column device facts (RAM/storage/size/density).
    device_info: Option<DeviceInfo>,
    device_info_for: Option<String>,
    fetching_device_info: bool,
    /// package -> RSS KB for running apps (memory badge, ~3s poll).
    app_memory_kb: HashMap<String, u64>,
    /// Device recent-use order (usagestats/recents), most recent
    /// first; merged with cfg.recent_apps for grid ordering.
    recent_order: Vec<String>,
    /// 「修改默认参数」 popup draft, None when closed.
    params_draft: Option<ParamsDraft>,
    /// Bottom adb-shell window: command input + output lines.
    shell_cmd: String,
    shell_output: Vec<String>,
    shell_expanded: bool,
    /// Last volume-worker message shown (dedupe 5s lock retries).
    last_vol_msg: String,
}

impl AppView {
    pub fn new(
        window: &mut Window,
        cx: &mut Context<Self>,
        mut cfg: AppConfig,
        runtime: Runtime,
        startup_logs: Vec<String>,
    ) -> Self {
        // Migrate the old landscape default (1920x1080/240) to the
        // portrait default (1080x1920/320, window height = screen
        // height). Only when params are exactly the old default, so
        // user-customised params are untouched.
        if cfg.params.res_w == 1920 && cfg.params.res_h == 1080 && cfg.params.dpi == 240 {
            cfg.params.res_w = 1080;
            cfg.params.res_h = 1920;
            cfg.params.dpi = 320;
        }
        let adb = Adb::new(runtime.adb.clone());
        let procs = ProcessManager::new(runtime.scrcpy.clone());
        let scrcpy_version_label = scrcpy::scrcpy_version(&runtime.scrcpy)
            .map(|(_, label)| label)
            .unwrap_or_else(|| "scrcpy 未找到".into());
        let adb_version_label = adb
            .version()
            .unwrap_or_else(|| "adb 未找到".into());
        let (tx, rx) = channel();
        // Volume worker thread: coalesce bursts (slider drags) for
        // 60ms, keep only the latest value per PID, then apply all
        // with a single WASAPI session enumeration off the UI thread.
        let (vol_tx, vol_rx) = channel::<(u32, u8)>();
        let vol_log_tx = tx.clone();
        std::thread::spawn(move || {
            while let Ok(first) = vol_rx.recv() {
                let mut latest: HashMap<u32, u8> = HashMap::new();
                latest.insert(first.0, first.1);
                let deadline = std::time::Instant::now() + Duration::from_millis(60);
                loop {
                    let remain = deadline.saturating_duration_since(std::time::Instant::now());
                    if remain.is_zero() {
                        break;
                    }
                    match vol_rx.recv_timeout(remain) {
                        Ok((pid, vol)) => {
                            latest.insert(pid, vol);
                        }
                        Err(_) => break,
                    }
                }
                let targets: Vec<(u32, u8)> = latest.into_iter().collect();
                // Report result for the UI log (deduped there):
                // discarding it hid every lock failure.
                match volume::set_process_volumes(&targets) {
                    Ok(n) => {
                        let _ = vol_log_tx.send(UiEvent::VolumeLog(format!(
                            "音量已应用到 {n} 个音频会话"
                        )));
                    }
                    Err(e) => {
                        let _ = vol_log_tx.send(UiEvent::VolumeLog(e));
                    }
                }
            }
        });
        let (proc_log_tx, proc_log_rx) = channel();
        let mut view = Self {
            cfg,
            runtime,
            adb,
            procs,
            devices: Vec::new(),
            wifi_connected: false,
            apps: Vec::new(),
            apps_fetched_for: None,
            fetching_apps: false,
            refreshing: false,
            selected_app: None,
            search: String::new(),
            logs: Vec::new(),
            status: "就绪".into(),
            focus: cx.focus_handle(),
            focused_field: None,
            tx,
            rx,
            proc_log_tx,
            proc_log_rx,
            tick_count: 0,
            scrcpy_version_label,
            adb_version_label,
            dirty_config: false,
            running_packages: HashSet::new(),
            app_displays: HashMap::new(),
            fetching_running: false,
            log_expanded: false,
            pinned_displays: HashMap::new(),
            pin_check_in_flight: false,
            pin_cooldown: HashMap::new(),
            vol_tx,
            icon_cache: HashMap::new(),
            device_info: None,
            device_info_for: None,
            fetching_device_info: false,
            app_memory_kb: HashMap::new(),
            recent_order: Vec::new(),
            params_draft: None,
            shell_cmd: String::new(),
            shell_output: Vec::new(),
            shell_expanded: false,
            last_vol_msg: String::new(),
        };
        for line in startup_logs {
            view.log(LogLevel::Warn, line);
        }
        view.log(LogLevel::Info, format!("临时运行时目录（退出删除）：{}", view.runtime.dir.display()));
        view.log(LogLevel::Info, view.scrcpy_version_label.clone());
        if view
            .procs
            .version
            .map(|v| !v.supports_new_display())
            .unwrap_or(true)
        {
            view.log(
                LogLevel::Warn,
                "当前 scrcpy 不支持 --new-display/--start-app（需 ≥ 3.0），虚拟屏功能不可用。".into(),
            );
        }
        let _ = window; // bounds are tracked in render(); cleanup in shutdown()
        // Periodic tick: drain background events, reap processes, track
        // window rects, enforce locked volume.
        cx.spawn(async move |this, cx| loop {
            cx.background_executor()
                .timer(Duration::from_millis(500))
                .await;
            if this
                .update(cx, |view, cx| {
                    view.tick();
                    cx.notify();
                })
                .is_err()
            {
                break;
            }
        })
        .detach();
        view.refresh_devices();
        view
    }

    pub fn shutdown(&mut self) {
        self.procs.kill_all();
        scrcpy::kill_adb_server(&self.runtime.adb);
        self.save_config();
        // Single-file constraint: remove the temp runtime extraction.
        self.runtime.cleanup();
    }

    fn log(&mut self, level: LogLevel, text: String) {
        self.logs.push(LogLine {
            time: now_hms(),
            level,
            text,
        });
        if self.logs.len() > 121 {
            let excess = self.logs.len() - 121;
            self.logs.drain(..excess);
        }
    }

    fn save_config(&mut self) {
        if let Err(e) = config::save(&self.cfg) {
            self.log(LogLevel::Err, format!("保存配置失败：{e}"));
        }
        self.dirty_config = false;
    }

    fn mark_dirty(&mut self) {
        self.dirty_config = true;
    }

    fn designated_serial(&self) -> Option<String> {
        if self.wifi_connected {
            Some(self.cfg.wifi_addr.clone())
        } else {
            self.cfg.selected_serial.clone()
        }
    }

    fn designated_name(&self) -> String {
        if self.wifi_connected {
            return self.cfg.wifi_addr.clone();
        }
        match &self.cfg.selected_serial {
            Some(serial) => self
                .devices
                .iter()
                .find(|d| &d.serial == serial)
                .map(|d| d.model.clone())
                .unwrap_or_else(|| serial.clone()),
            None => "未指定设备".into(),
        }
    }

    fn connected(&self) -> bool {
        self.wifi_connected
            || self
                .cfg
                .selected_serial
                .as_ref()
                .map(|s| {
                    self.devices
                        .iter()
                        .any(|d| &d.serial == s && d.state.usable())
                })
                .unwrap_or(false)
    }

    fn running_count(&self) -> usize {
        self.procs.running_ids().len()
    }

    // ---------- background actions ----------
    fn refresh_devices(&mut self) {
        if self.refreshing {
            return;
        }
        self.refreshing = true;
        let adb = Adb::new(self.runtime.adb.clone());
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(UiEvent::Devices(adb.list_devices()));
        });
    }

    fn fetch_apps(&mut self) {
        let Some(serial) = self.designated_serial() else {
            self.log(LogLevel::Warn, "请先在左侧指定一台设备，再获取用户 App。".into());
            self.status = "未指定设备".into();
            return;
        };
        if self.fetching_apps {
            return;
        }
        self.fetching_apps = true;
        let adb = Adb::new(self.runtime.adb.clone());
        let scrcpy_exe = self.runtime.scrcpy.clone();
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let result = apps::fetch_user_apps(&adb, &scrcpy_exe, &serial);
            let recent = apps::fetch_recent_order(&adb, &serial);
            let _ = tx.send(UiEvent::Apps(result, serial, recent));
        });
    }

    fn wifi_toggle(&mut self) {
        let addr = self.cfg.wifi_addr.trim().to_string();
        if addr.is_empty() {
            self.log(LogLevel::Warn, "请先填写设备地址 IP:端口（默认端口 5555）。".into());
            return;
        }
        let adb = Adb::new(self.runtime.adb.clone());
        let tx = self.tx.clone();
        if self.wifi_connected {
            self.log(LogLevel::Cmd, format!("$ adb disconnect {addr}"));
            std::thread::spawn(move || {
                let result = adb.disconnect(&addr).map(|_| addr.clone());
                let _ = tx.send(UiEvent::WifiConnected(
                    result.map(|_| "disconnected".to_string()),
                    addr,
                ));
            });
        } else {
            self.log(LogLevel::Cmd, format!("$ adb connect {addr}"));
            std::thread::spawn(move || {
                let result = adb.connect(&addr);
                let _ = tx.send(UiEvent::WifiConnected(result, addr));
            });
        }
    }

    fn wireless_debug(&mut self) {
        let Some(serial) = self
            .devices
            .iter()
            .find(|d| !d.is_wifi && d.state.usable())
            .map(|d| d.serial.clone())
            .or_else(|| self.cfg.selected_serial.clone())
        else {
            self.log(
                LogLevel::Warn,
                "一键无线调试需要先用 USB 连接一台已授权设备。".into(),
            );
            return;
        };
        self.log(LogLevel::Cmd, format!("$ adb -s {serial} tcpip 5555"));
        let adb = Adb::new(self.runtime.adb.clone());
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(UiEvent::Wireless(adb.enable_wireless(&serial, 5555)));
        });
    }

    // ---------- card actions ----------
    fn alloc_card_id(&mut self) -> u64 {
        let id = self.cfg.next_card_id;
        self.cfg.next_card_id += 1;
        id
    }

    /// Encoder sessions currently running on one device. Every running
    /// scrcpy window (main mirror or virtual display) holds one hardware
    /// MediaCodec encoder slot on the phone; those slots are the scarce
    /// resource this lock protects. Default limit is 2, the guaranteed
    /// floor of two virtual displays each playing a video app.
    fn encoder_used(&self, serial: &str, exclude_id: u64) -> usize {
        self.cfg
            .cards
            .iter()
            .filter(|c| c.id != exclude_id && c.serial == serial)
            .filter(|c| self.procs.pid_of(c.id).is_some())
            .count()
    }

    fn encoder_limit(&self) -> usize {
        (self.cfg.encoder_limit.max(1)) as usize
    }

    /// Safe two-stream combo, applied ONLY to the card that is about to
    /// start (never to an already-running, encoder-locked instance):
    /// height capped (width scaled proportionally), bitrate and fps capped,
    /// so two video apps stay within the phone's codec budget.
    fn apply_safe_encoder_params(&mut self, card_id: u64) {
        // Pixel-area budget (1920 * encoder_max_height): portrait
        // 1080x1920 has the same area as landscape 1920x1080 and
        // passes untouched; only larger frames scale down.
        let max_pixels = 1920u64 * (self.cfg.encoder_max_height.max(360) as u64);
        let cap_mbps = self.cfg.encoder_bitrate_cap_mbps.max(1);
        let Some(card) = self.cfg.cards.iter_mut().find(|c| c.id == card_id) else {
            return;
        };
        let p = &mut card.params;
        let mut notes = Vec::new();
        let pixels = p.res_w as u64 * p.res_h as u64;
        if pixels > max_pixels {
            let scale = (max_pixels as f64 / pixels as f64).sqrt();
            let w = ((p.res_w as f64 * scale) as u32).max(320);
            let h = ((p.res_h as f64 * scale) as u32).max(320);
            notes.push(format!("分辨率 {}x{}->{w}x{h}", p.res_w, p.res_h));
            p.res_w = w;
            p.res_h = h;
        }
        if p.bitrate_mbps > cap_mbps {
            notes.push(format!("码率 {}M->{cap_mbps}M", p.bitrate_mbps));
            p.bitrate_mbps = cap_mbps;
        }
        if p.fps > 60 {
            notes.push(format!("帧率 {}->60", p.fps));
            p.fps = 60;
        }
        let title = card.title.clone();
        if !notes.is_empty() {
            self.log(
                LogLevel::Warn,
                format!(
                    "编码器保底：{title} 与已运行窗口共享设备编码器，自动降参（{}），已运行窗口参数锁定不变。",
                    notes.join("，")
                ),
            );
        }
    }

    /// Start queued cards (FIFO) whose device now has a free encoder slot.
    fn promote_encoder_queue(&mut self) {
        let queued: Vec<u64> = self
            .cfg
            .cards
            .iter()
            .filter(|c| c.encoder_queued && self.procs.pid_of(c.id).is_none())
            .map(|c| c.id)
            .collect();
        for id in queued {
            let Some(serial) = self
                .cfg
                .cards
                .iter()
                .find(|c| c.id == id)
                .map(|c| c.serial.clone())
            else {
                continue;
            };
            if self.encoder_used(&serial, id) < self.encoder_limit() {
                if let Some(card) = self.cfg.cards.iter_mut().find(|c| c.id == id) {
                    card.encoder_queued = false;
                }
                self.log(LogLevel::Info, "编码器空位释放，排队窗口自动启动。".into());
                self.start_card(id);
            }
        }
    }

    fn start_card(&mut self, card_id: u64) {
        self.start_card_inner(card_id, false);
    }

    /// `own_slot` is true only for restarting a card that was already
    /// running: it reuses its own locked encoder slot and its exact
    /// locked params, so a restart can never preempt another instance.
    fn start_card_inner(&mut self, card_id: u64, own_slot: bool) {
        let Some(card) = self.cfg.cards.iter().find(|c| c.id == card_id).cloned() else {
            return;
        };
        if self.procs.pid_of(card_id).is_some() {
            return; // already running; its encoder params stay locked
        }
        let used = self.encoder_used(&card.serial, card_id);
        let limit = self.encoder_limit();
        if !own_slot && used >= limit {
            if let Some(slot) = self.cfg.cards.iter_mut().find(|c| c.id == card_id) {
                slot.encoder_queued = true;
            }
            self.log(
                LogLevel::Warn,
                format!(
                    "编码器已满：设备 {} 已有 {used}/{limit} 路占用（保底两路视频播放），{} 已排队，有空位自动启动，不抢占已运行窗口。",
                    card.serial, card.title
                ),
            );
            self.status = format!("{} 排队等待编码器（{used}/{limit}）", card.title);
            self.mark_dirty();
            return;
        }
        if let Some(slot) = self.cfg.cards.iter_mut().find(|c| c.id == card_id) {
            slot.encoder_queued = false;
        }
        // Second stream on the same device: cap the NEW card only.
        if used >= 1 {
            self.apply_safe_encoder_params(card_id);
        }
        let Some(card) = self.cfg.cards.iter().find(|c| c.id == card_id).cloned() else {
            return;
        };
        self.log(
            LogLevel::Cmd,
            format!("$ {}", scrcpy::command_preview(&card, self.procs.version)),
        );
        // Snapshot display ids BEFORE scrcpy creates the virtual
        // display, so the new id can be identified and pinned.
        let pin_target = if card.kind == CardKind::Virtual && card.package.is_some() {
            let adb = Adb::new(self.runtime.adb.clone());
            Some(display_pin::list_display_ids(&adb, &card.serial))
        } else {
            None
        };
        match self.procs.start(&card, self.proc_log_tx.clone()) {
            Ok(pid) => {
                self.log(LogLevel::Ok, format!("{} 已启动，PID {pid}", card.title));
                self.status = format!("{} 运行中", card.title);
                self.apply_volume_to(card_id);
                if let (Some(before), Some(package)) = (pin_target, card.package.clone()) {
                    let taken: HashSet<u32> =
                        self.pinned_displays.values().copied().collect();
                    self.spawn_display_pin(
                        card_id,
                        card.serial.clone(),
                        package,
                        before,
                        taken,
                    );
                }
                // scrcpy < 3.0 fallback: launch the app via monkey.
                if let Some(pkg) = &card.package {
                    if !self
                        .procs
                        .version
                        .map(|v| v.supports_new_display())
                        .unwrap_or(false)
                    {
                        match scrcpy::launch_app_monkey(&self.adb, &card.serial, pkg, None) {
                            Ok(text) => self.log(LogLevel::Info, text),
                            Err(e) => self.log(LogLevel::Err, e),
                        }
                    }
                }
            }
            Err(e) => {
                if let Some(hint) = explain_error_zh(&e) {
                    self.log(LogLevel::Err, hint.into());
                }
                self.log(LogLevel::Err, e);
                self.status = format!("{} 启动失败", card.title);
            }
        }
        self.mark_dirty();
    }

    /// Background: identify the new virtual display, bind it to the
    /// card immediately, and pull the app onto it if it landed
    /// elsewhere. Identification prefers the fresh display the app's
    /// task actually lives on (concurrent launches / system displays
    /// made the old "max fresh id" pick wrong), then a single fresh
    /// candidate, then the app task's non-zero display (reused id /
    /// unparsable `dumpsys activity displays` on some ROMs).
    fn spawn_display_pin(
        &mut self,
        card_id: u64,
        serial: String,
        package: String,
        before: HashSet<u32>,
        taken: HashSet<u32>,
    ) {
        let allow_force_restart = self.cfg.pin_force_restart;
        let adb = Adb::new(self.runtime.adb.clone());
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            // ~150ms polls for up to ~15s: bind as soon as the
            // display exists (tighter binding = less jump window).
            for attempt in 0..100 {
                std::thread::sleep(Duration::from_millis(150));
                let now = display_pin::list_display_ids(&adb, &serial);
                let tasks = display_pin::fetch_tasks(&adb, &serial);
                let app_displays: Vec<u32> = tasks
                    .iter()
                    .filter(|t| t.package == package && t.display_id != 0)
                    .map(|t| t.display_id)
                    .collect();
                let fresh: Vec<u32> = now
                    .difference(&before)
                    .copied()
                    .filter(|id| *id != 0 && !taken.contains(id))
                    .collect();
                let chosen = fresh
                    .iter()
                    .find(|id| app_displays.contains(id))
                    .copied()
                    .or_else(|| {
                        // Single fresh candidate: bind even before
                        // the app task appears on it.
                        if fresh.len() == 1 && attempt >= 3 {
                            Some(fresh[0])
                        } else {
                            None
                        }
                    })
                    .or_else(|| {
                        // Fallback after ~2s: the app task's own
                        // non-zero display not owned by another card.
                        if attempt >= 7 {
                            app_displays
                                .iter()
                                .find(|id| !taken.contains(id))
                                .copied()
                        } else {
                            None
                        }
                    });
                let Some(display_id) = chosen else {
                    continue;
                };
                let _ = tx.send(UiEvent::DisplayPinned(card_id, display_id));
                let stray = display_pin::stray_tasks(&tasks, &package, display_id);
                if stray.is_empty()
                    && tasks
                        .iter()
                        .any(|t| t.package == package && t.display_id == display_id)
                {
                    let _ = tx.send(UiEvent::PinLog(
                        Some(card_id),
                        format!("{package} 已固定在虚拟屏 display {display_id}，守护中（约 0.5 秒轮询，跳回主屏将无损拉回，不重启 App）"),
                        false,
                    ));
                } else {
                    let mut task_ids: Vec<u32> =
                        stray.iter().filter_map(|t| t.task_id).collect();
                    if task_ids.is_empty() {
                        if let Some(id) = tasks
                            .iter()
                            .find(|t| t.package == package)
                            .and_then(|t| t.task_id)
                        {
                            task_ids.push(id);
                        }
                    }
                    match display_pin::pull_back(
                        &adb,
                        &serial,
                        &package,
                        &task_ids,
                        display_id,
                        allow_force_restart,
                    )
                    {
                        Ok(how) => {
                            let _ = tx.send(UiEvent::PinLog(
                                Some(card_id),
                                format!(
                                    "已固定 {package} 到虚拟屏 display {display_id}（{how}）"
                                ),
                                false,
                            ));
                        }
                        Err(e) => {
                            let _ = tx.send(UiEvent::PinLog(Some(card_id), e, true));
                        }
                    }
                }
                return;
            }
            let _ = tx.send(UiEvent::PinLog(
                Some(card_id),
                format!("未能识别 {package} 的虚拟屏 display id，守护未启动（App 仍由 --start-app=+ 启动在虚拟屏；若发生跳转请展开日志反馈）"),
                true,
            ));
        });
    }

    /// Guard poll (background, ~0.5s): every pinned card's app must
    /// stay on its virtual display. A foreground task of the package
    /// on any other display counts as a jump — including a second
    /// task opened on the main display while the old task remains on
    /// the virtual display (the old guard missed that). Every jump
    /// and pull-back result is logged; verified failures cool down
    /// ~5s before retrying.
    fn spawn_pin_guard(&mut self) {
        if self.pin_check_in_flight || self.pinned_displays.is_empty() {
            return;
        }
        let now = std::time::Instant::now();
        let targets: Vec<(u64, String, String, u32)> = self
            .pinned_displays
            .iter()
            .filter_map(|(card_id, display_id)| {
                if self
                    .pin_cooldown
                    .get(card_id)
                    .map(|until| *until > now)
                    .unwrap_or(false)
                {
                    return None;
                }
                let card = self.cfg.cards.iter().find(|c| c.id == *card_id)?;
                if self.procs.pid_of(*card_id).is_none() {
                    return None;
                }
                Some((
                    *card_id,
                    card.serial.clone(),
                    card.package.clone()?,
                    *display_id,
                ))
            })
            .collect();
        if targets.is_empty() {
            return;
        }
        self.pin_check_in_flight = true;
        let allow_force_restart = self.cfg.pin_force_restart;
        let adb = Adb::new(self.runtime.adb.clone());
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            // Group by serial: one dumpsys pair per device.
            let mut serials: Vec<String> = targets.iter().map(|t| t.1.clone()).collect();
            serials.sort();
            serials.dedup();
            for serial in serials {
                let display_ids = display_pin::list_display_ids(&adb, &serial);
                let tasks = display_pin::fetch_tasks(&adb, &serial);
                for (card_id, _, package, display_id) in
                    targets.iter().filter(|t| t.1 == serial)
                {
                    let mine: Vec<_> =
                        tasks.iter().filter(|t| &t.package == package).collect();
                    if mine.is_empty() {
                        continue; // app closed; nothing to pin
                    }
                    // Virtual display vanished (scrcpy recreated it
                    // with a new id) and the app now lives on another
                    // non-zero display: rebind instead of pulling
                    // back to a dead display forever. Only trust a
                    // non-empty id list that contains display 0.
                    if display_ids.contains(&0) && !display_ids.contains(display_id) {
                        if let Some(other) = mine
                            .iter()
                            .find(|t| t.display_id != 0 && t.is_foreground())
                            .or_else(|| mine.iter().find(|t| t.display_id != 0))
                            .map(|t| t.display_id)
                        {
                            let _ = tx.send(UiEvent::DisplayPinned(*card_id, other));
                            let _ = tx.send(UiEvent::PinLog(
                                Some(*card_id),
                                format!(
                                    "虚拟屏 display {display_id} 已消失，{package} 现位于 display {other}，守护已重新绑定"
                                ),
                                false,
                            ));
                            continue;
                        }
                        let _ = tx.send(UiEvent::PinLog(
                            Some(*card_id),
                            format!(
                                "虚拟屏 display {display_id} 已消失且 {package} 不在其他虚拟屏，无法拉回（请关闭该窗口后双击 App 重新启动）"
                            ),
                            true,
                        ));
                        continue;
                    }
                    let stray = display_pin::stray_tasks(&tasks, package, *display_id);
                    if stray.is_empty() {
                        continue; // still pinned
                    }
                    let from: Vec<String> = {
                        let mut v: Vec<u32> = stray.iter().map(|t| t.display_id).collect();
                        v.sort();
                        v.dedup();
                        v.iter().map(|d| d.to_string()).collect()
                    };
                    let task_ids: Vec<u32> =
                        stray.iter().filter_map(|t| t.task_id).collect();
                    match display_pin::pull_back(
                        &adb,
                        &serial,
                        package,
                        &task_ids,
                        *display_id,
                        allow_force_restart,
                    )
                    {
                        Ok(how) => {
                            let _ = tx.send(UiEvent::PinLog(
                                Some(*card_id),
                                format!(
                                    "检测到 {package} 跳到 display {}，已拉回虚拟屏 display {display_id}（{how}）",
                                    from.join("/")
                                ),
                                false,
                            ));
                        }
                        Err(e) => {
                            let _ = tx.send(UiEvent::PinLog(
                                Some(*card_id),
                                format!(
                                    "检测到 {package} 跳到 display {}，拉回失败：{e}（约 5 秒后重试）",
                                    from.join("/")
                                ),
                                true,
                            ));
                        }
                    }
                }
            }
            let _ = tx.send(UiEvent::PinLog(None, String::new(), false)); // guard done marker
        });
    }

    fn stop_card(&mut self, card_id: u64) {
        self.pinned_displays.remove(&card_id);
        self.pin_cooldown.remove(&card_id);
        if let Some(card) = self.cfg.cards.iter_mut().find(|c| c.id == card_id) {
            card.encoder_queued = false;
        }
        if self.procs.stop(card_id) {
            if let Some(title) = self
                .cfg
                .cards
                .iter()
                .find(|c| c.id == card_id)
                .map(|c| c.title.clone())
            {
                self.log(LogLevel::Info, format!("{title} 已停止"));
                self.status = format!("{title} 已停止");
            }
        }
    }

    fn add_card(&mut self, mut card: WindowCard, autostart: bool) -> u64 {
        card.id = self.alloc_card_id();
        if self.cfg.volume_locked {
            card.volume = self.cfg.global_volume;
        }
        let id = card.id;
        self.cfg.cards.push(card);
        self.mark_dirty();
        if autostart {
            self.start_card(id);
        }
        id
    }

    /// Popup window size for a virtual display: height = Windows
    /// screen height (user default), width follows the display
    /// aspect (portrait by default).
    fn portrait_window_size(params: &Params) -> (i32, i32) {
        let screen_h = window_state::screen_height().max(480);
        let w = (screen_h as i64 * params.res_w.max(1) as i64 / params.res_h.max(1) as i64) as i32;
        (w.clamp(240, 1920), screen_h)
    }

    /// 新虚拟屏启动: new virtual display with the default params
    /// (portrait 1080x1920/320), pinned + encoder-gated as before.
    fn launch_app_virtual(&mut self, package: &str) {
        let Some(app) = self.apps.iter().find(|a| a.package == package).cloned() else {
            return;
        };
        let Some(serial) = self.designated_serial() else {
            self.log(LogLevel::Warn, "请先在左侧指定一台设备。".into());
            return;
        };
        let params = self.cfg.params.clone();
        let (win_w, win_h) = Self::portrait_window_size(&params);
        let card = WindowCard {
            kind: CardKind::Virtual,
            title: app.name.clone(),
            serial,
            device_name: self.designated_name(),
            app_name: Some(app.name.clone()),
            package: Some(app.package.clone()),
            borderless: params.borderless,
            pinned: params.always_on_top,
            x: 700,
            y: 0,
            w: win_w,
            h: win_h,
            params,
            ..WindowCard::default()
        };
        self.record_recent_launch(package);
        self.add_card(card, true);
    }

    /// Remember this tool's own launches (most recent first) as the
    /// recent-use ordering fallback; persisted in the registry.
    fn record_recent_launch(&mut self, package: &str) {
        self.cfg.recent_apps.retain(|p| p != package);
        self.cfg.recent_apps.insert(0, package.to_string());
        self.cfg.recent_apps.truncate(100);
        self.mark_dirty();
    }

    /// Toggle an app's pinned state (📌 button at the cell's
    /// top-right corner). Pinned apps sort ahead of running /
    /// recent-use ordering; the list is persisted immediately to
    /// the registry `ConfigJson` value (no file is created).
    fn toggle_pinned_app(&mut self, package: &str) {
        if self.cfg.pinned_apps.iter().any(|p| p == package) {
            self.cfg.pinned_apps.retain(|p| p != package);
            self.status = format!("已取消置顶 {package}");
        } else {
            self.cfg.pinned_apps.insert(0, package.to_string());
            self.status = format!("已置顶 {package}");
        }
        self.save_config();
    }

    /// True when the main-screen mirror for the designated device
    /// is running (drives the header button's synced state).
    fn main_mirror_running(&self) -> bool {
        let Some(serial) = self.designated_serial() else {
            return false;
        };
        self.cfg.cards.iter().any(|c| {
            c.kind == CardKind::Main
                && c.serial == serial
                && self.procs.pid_of(c.id).is_some()
        })
    }

    /// 顶栏主屏幕按钮（状态同步切换）: not running -> start the
    /// main-screen mirror (borderless, global params); running ->
    /// stop it, releasing its encoder slot. Button label/style in
    /// render_header follow `main_mirror_running()` every tick.
    fn launch_main_screen(&mut self) {
        let Some(serial) = self.designated_serial() else {
            self.log(LogLevel::Warn, "请先在左侧指定一台设备。".into());
            return;
        };
        if let Some(card) = self
            .cfg
            .cards
            .iter()
            .find(|c| c.kind == CardKind::Main && c.serial == serial)
            .cloned()
        {
            if self.procs.pid_of(card.id).is_some() {
                self.stop_card(card.id);
                self.log(
                    LogLevel::Info,
                    "主屏幕镜像已关闭，编码器已释放".into(),
                );
                self.status = "主屏幕镜像已关闭".into();
                self.promote_encoder_queue();
                return;
            }
            // Refresh params from the global defaults before start.
            if let Some(slot) = self.cfg.cards.iter_mut().find(|c| c.id == card.id) {
                slot.params = self.cfg.params.clone();
                slot.borderless = self.cfg.params.borderless;
                slot.encoder_queued = false;
            }
            self.start_card(card.id);
            return;
        }
        let params = self.cfg.params.clone();
        let (win_w, win_h) = Self::portrait_window_size(&params);
        let card = WindowCard {
            kind: CardKind::Main,
            title: "主屏幕".into(),
            serial,
            device_name: self.designated_name(),
            app_name: None,
            package: None,
            borderless: params.borderless,
            pinned: params.always_on_top,
            x: 700,
            y: 0,
            w: win_w,
            h: win_h,
            params,
            ..WindowCard::default()
        };
        self.add_card(card, true);
    }

    // ---------- 修改默认参数 popup ----------
    fn open_params_popup(&mut self) {
        let p = self.cfg.params.clone();
        self.params_draft = Some(ParamsDraft {
            res_w: p.res_w.to_string(),
            res_h: p.res_h.to_string(),
            dpi: p.dpi.to_string(),
            fps: p.fps.to_string(),
            bitrate: p.bitrate_mbps.to_string(),
            audio_bitrate: p.audio_bitrate_kbps.to_string(),
            title: p.title.clone(),
            encoder_limit: self.cfg.encoder_limit,
            pin_force_restart: self.cfg.pin_force_restart,
            params: p,
        });
    }

    fn save_params_popup(&mut self) {
        let Some(draft) = self.params_draft.take() else {
            return;
        };
        let parse = |text: &str, fallback: u32, lo: u32, hi: u32| {
            text.trim()
                .parse::<u32>()
                .unwrap_or(fallback)
                .clamp(lo, hi)
        };
        let mut p = draft.params;
        p.res_w = parse(&draft.res_w, p.res_w, 320, 3840);
        p.res_h = parse(&draft.res_h, p.res_h, 320, 3840);
        p.dpi = parse(&draft.dpi, p.dpi, 120, 640);
        p.fps = parse(&draft.fps, p.fps, 15, 240);
        p.bitrate_mbps = parse(&draft.bitrate, p.bitrate_mbps, 1, 100);
        p.audio_bitrate_kbps = parse(&draft.audio_bitrate, p.audio_bitrate_kbps, 32, 512);
        if !draft.title.trim().is_empty() {
            p.title = draft.title.trim().to_string();
        }
        self.cfg.params = p;
        self.cfg.encoder_limit = draft.encoder_limit.clamp(1, 8);
        self.cfg.pin_force_restart = draft.pin_force_restart;
        self.focused_field = None;
        self.save_config();
        self.log(
            LogLevel::Ok,
            format!(
                "默认参数已保存（注册表）：{}x{}/{}dpi · {}fps · {}M · {} · 音频{} · 无边框{} · 编码器上限 {} 路。后续启动统一使用，已运行窗口参数锁定不变。",
                self.cfg.params.res_w,
                self.cfg.params.res_h,
                self.cfg.params.dpi,
                self.cfg.params.fps,
                self.cfg.params.bitrate_mbps,
                self.cfg.params.codec,
                if self.cfg.params.audio { "开" } else { "关" },
                if self.cfg.params.borderless { "开" } else { "关" },
                self.cfg.encoder_limit,
            ),
        );
        self.status = "默认参数已保存".into();
    }

    /// Left-column device facts refresh (background).
    fn refresh_device_info(&mut self) {
        if self.fetching_device_info {
            return;
        }
        let Some(serial) = self.designated_serial() else {
            return;
        };
        if !self.connected() {
            return;
        }
        self.fetching_device_info = true;
        let adb = Adb::new(self.runtime.adb.clone());
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let info = adb.device_info(&serial);
            let _ = tx.send(UiEvent::DeviceInfo(info, serial));
        });
    }

    // ---------- per-app status + actions (放大条目) ----------

    /// Status badge for one app: (label, bg, text, dot). Priority:
    /// queued for encoder > running virtual card > main mirror >
    /// task on virtual display > task on main screen > process only
    /// (background) > not running.
    fn app_status(&self, package: &str) -> (String, u32, u32, u32) {
        let serial = self.designated_serial();
        let cards: Vec<&WindowCard> = self
            .cfg
            .cards
            .iter()
            .filter(|c| {
                c.package.as_deref() == Some(package)
                    && serial.as_deref() == Some(c.serial.as_str())
            })
            .collect();
        if cards.iter().any(|c| c.encoder_queued) {
            return (
                format!(
                    "排队等待编码器 {}/{}",
                    self.encoder_used(serial.as_deref().unwrap_or_default(), 0),
                    self.encoder_limit()
                ),
                0x2e2a1c,
                0xe8c98a,
                AMBER,
            );
        }
        if let Some(card) = cards
            .iter()
            .find(|c| c.kind == CardKind::Virtual && self.procs.pid_of(c.id).is_some())
        {
            let label = match self.pinned_displays.get(&card.id) {
                Some(display_id) => format!("虚拟屏运行中 · display {display_id}"),
                None => "虚拟屏运行中".into(),
            };
            return (label, 0x241f3d, PURPLE, PURPLE);
        }
        if cards
            .iter()
            .any(|c| c.kind == CardKind::Main && self.procs.pid_of(c.id).is_some())
        {
            return ("主镜像运行中".into(), ACCENT_DIM, 0xbcd8ff, ACCENT);
        }
        let displays = self.app_displays.get(package);
        let running = self.running_packages.contains(package);
        if let Some(displays) = displays {
            if let Some(display_id) = displays.iter().find(|d| **d != 0) {
                return (
                    format!("虚拟屏运行中 · display {display_id}"),
                    0x241f3d,
                    PURPLE,
                    PURPLE,
                );
            }
            if displays.contains(&0) {
                return ("主屏运行中".into(), 0x1c2b23, 0x8fd6ae, GREEN);
            }
        }
        if running {
            return ("运行中 · 后台".into(), 0x1c2b23, 0x8fd6ae, GREEN);
        }
        ("未运行".into(), 0x2a2e36, MUTED, 0x5b6472)
    }

    fn app_is_running(&self, package: &str) -> bool {
        self.running_packages.contains(package)
            || self.app_displays.contains_key(package)
            || self.cfg.cards.iter().any(|c| {
                c.package.as_deref() == Some(package)
                    && (self.procs.pid_of(c.id).is_some() || c.encoder_queued)
            })
    }

    /// Async `am force-stop`.
    fn spawn_force_stop(&mut self, package: &str) {
        let Some(serial) = self.designated_serial() else {
            self.log(LogLevel::Warn, "请先在左侧指定一台设备。".into());
            return;
        };
        self.log(
            LogLevel::Cmd,
            format!("$ adb -s {serial} shell am force-stop {package}"),
        );
        let adb = Adb::new(self.runtime.adb.clone());
        let tx = self.tx.clone();
        let package = package.to_string();
        std::thread::spawn(move || {
            let result = display_pin::force_stop(&adb, &serial, &package);
            let _ = tx.send(UiEvent::AppShell(result));
        });
    }

    /// 终止 (task-list double-click): stop its scrcpy window(s)
    /// first (releases the encoder slot and the pin guard), remove
    /// the card(s) from the task list, then force-stop the app.
    fn terminate_app(&mut self, package: &str) {
        let card_ids: Vec<u64> = self
            .cfg
            .cards
            .iter()
            .filter(|c| c.package.as_deref() == Some(package))
            .map(|c| c.id)
            .collect();
        for id in &card_ids {
            self.stop_card(*id);
        }
        // Remove from the task list immediately (double-click 终止
        // semantics); the force-stop below ends the app itself.
        self.cfg.cards.retain(|c| !card_ids.contains(&c.id));
        self.running_packages.remove(package);
        self.app_displays.remove(package);
        self.spawn_force_stop(package);
        self.status = format!("正在终止 {package}");
        self.mark_dirty();
    }

    /// Task-list double-click on one entry. A card entry stops and
    /// removes just that window; the app is force-stopped only when
    /// no other running/queued card for the same package remains
    /// (a queued card never launched the app, so removing it alone
    /// must not kill an app running elsewhere). An entry without a
    /// card (task started outside this tool) is force-stopped.
    fn terminate_task(&mut self, card_id: Option<u64>, package: Option<&str>) {
        match card_id {
            Some(id) => {
                let was_running = self.procs.pid_of(id).is_some();
                let title = self
                    .cfg
                    .cards
                    .iter()
                    .find(|c| c.id == id)
                    .map(|c| c.title.clone())
                    .unwrap_or_default();
                self.stop_card(id);
                self.cfg.cards.retain(|c| c.id != id);
                self.log(LogLevel::Info, format!("{title} 已从任务列表移除"));
                if was_running {
                    if let Some(pkg) = package {
                        let still = self.cfg.cards.iter().any(|c| {
                            c.package.as_deref() == Some(pkg)
                                && (self.procs.pid_of(c.id).is_some() || c.encoder_queued)
                        });
                        if !still {
                            self.running_packages.remove(pkg);
                            self.app_displays.remove(pkg);
                            self.spawn_force_stop(pkg);
                        }
                    }
                }
                self.status = format!("{title} 已终止并移除");
                self.mark_dirty();
            }
            None => {
                if let Some(pkg) = package {
                    self.terminate_app(pkg);
                }
            }
        }
    }

    /// Send the typed command to the designated device via
    /// `adb shell <cmd>`; output lands in the shell window.
    fn send_shell_cmd(&mut self) {
        let cmd = self.shell_cmd.trim().to_string();
        if cmd.is_empty() {
            return;
        }
        self.shell_output.push(format!("$ adb shell {cmd}"));
        self.shell_cmd.clear();
        let Some(serial) = self.designated_serial() else {
            self.shell_output
                .push("未指定设备：请先在左侧指定一台设备。".into());
            return;
        };
        let adb = Adb::new(self.runtime.adb.clone());
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let text = match adb.shell_command(&serial, &cmd) {
                Ok(out) => out,
                Err(e) => e,
            };
            let _ = tx.send(UiEvent::ShellOutput(text));
        });
    }

    /// 复制日志到剪贴板 (plain text). No file is created; the user
    /// pastes it wherever they want (single-file constraint).
    fn copy_log_to_clipboard(&mut self, cx: &mut Context<Self>) {
        let text = self
            .logs
            .iter()
            .map(|l| format!("[{}] {}", l.time, l.text))
            .collect::<Vec<_>>()
            .join("\n");
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        self.status = "日志已复制到剪贴板".into();
        self.log(LogLevel::Ok, "日志纯文本已复制到剪贴板（未创建文件）".into());
    }

    // ---------- volume ----------
    fn apply_volume_to(&mut self, card_id: u64) {
        let (Some(pid), Some(card)) = (
            self.procs.pid_of(card_id),
            self.cfg.cards.iter().find(|c| c.id == card_id),
        ) else {
            return;
        };
        let vol = if self.cfg.volume_locked {
            self.cfg.global_volume
        } else {
            card.volume
        };
        // Enqueue only: the volume worker coalesces bursts and
        // applies off-thread with one WASAPI enumeration, so slider
        // drags never block the UI. Session may not exist until
        // audio starts; tick() retries periodically.
        let _ = self.vol_tx.send((pid, vol));
    }

    fn on_global_volume(&mut self, v: u8) {
        self.cfg.global_volume = v;
        if self.cfg.volume_locked {
            for card in &mut self.cfg.cards {
                card.volume = v;
            }
            for id in self.procs.running_ids() {
                self.apply_volume_to(id);
            }
        }
        self.mark_dirty();
    }

    fn on_toggle_lock(&mut self) {
        self.cfg.volume_locked = !self.cfg.volume_locked;
        if self.cfg.volume_locked {
            let v = self.cfg.global_volume;
            for card in &mut self.cfg.cards {
                card.volume = v;
            }
            for id in self.procs.running_ids() {
                self.apply_volume_to(id);
            }
            self.log(
                LogLevel::Info,
                format!("全局音量锁定已开启，全部窗口同步为 {v}"),
            );
        } else {
            self.log(
                LogLevel::Info,
                "全局音量锁定已关闭，各窗口可单独调节音量".into(),
            );
        }
        self.mark_dirty();
    }

    fn refresh_running_apps(&mut self) {
        if self.fetching_running || self.apps.is_empty() {
            return;
        }
        let Some(serial) = self.designated_serial() else {
            return;
        };
        if self.apps_fetched_for.as_deref() != Some(serial.as_str()) {
            return;
        }
        self.fetching_running = true;
        let adb = Adb::new(self.runtime.adb.clone());
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let running = display_pin::running_packages(&adb, &serial);
            let tasks = display_pin::fetch_tasks(&adb, &serial)
                .into_iter()
                .map(|t| (t.package, t.display_id))
                .collect();
            let memory = adb.process_memory_kb(&serial);
            let _ = tx.send(UiEvent::RunningApps(running, tasks, memory, serial));
        });
    }

    // ---------- tick ----------
    fn tick(&mut self) {
        self.tick_count += 1;
        while let Ok(event) = self.rx.try_recv() {
            self.handle_event(event);
        }
        while let Ok((card_id, line)) = self.proc_log_rx.try_recv() {
            let title = self
                .cfg
                .cards
                .iter()
                .find(|c| c.id == card_id)
                .map(|c| c.title.clone())
                .unwrap_or_else(|| format!("窗口 {card_id}"));
            let level = if line.to_ascii_lowercase().contains("error") {
                LogLevel::Err
            } else {
                LogLevel::Info
            };
            self.log(level, format!("[{title}] {line}"));
        }
        for card_id in self.procs.poll_exited() {
            self.pinned_displays.remove(&card_id);
            self.pin_cooldown.remove(&card_id);
            if let Some(title) = self
                .cfg
                .cards
                .iter()
                .find(|c| c.id == card_id)
                .map(|c| c.title.clone())
            {
                self.log(
                    LogLevel::Warn,
                    format!("{title} 的 scrcpy 进程已退出（窗口关闭或设备断开）"),
                );
                self.status = format!("{title} 已停止");
            }
        }
        self.promote_encoder_queue();
        // Mouse isolation: non-focused scrcpy windows swallow the
        // first click (focus only) so clicks never pass through to
        // the wrong display.
        let scrcpy_pids: Vec<u32> = self
            .procs
            .running_ids()
            .into_iter()
            .filter_map(|id| self.procs.pid_of(id))
            .collect();
        window_state::update_scrcpy_pids(&scrcpy_pids);
        // Track scrcpy window rects (position memory) every tick.
        let mut rects: HashMap<u64, window_state::WindowRect> = HashMap::new();
        for card in &self.cfg.cards {
            if let Some(rect) =
                window_state::rect_for_pid_or_title(self.procs.pid_of(card.id), &card.title)
            {
                rects.insert(card.id, rect);
            }
        }
        for card in &mut self.cfg.cards {
            if let Some(rect) = rects.get(&card.id) {
                if (card.x, card.y, card.w, card.h) != (rect.x, rect.y, rect.w, rect.h) {
                    card.x = rect.x;
                    card.y = rect.y;
                    card.w = rect.w;
                    card.h = rect.h;
                    card.maximized = rect.maximized;
                    self.dirty_config = true;
                }
            }
        }
        // Virtual-display pin guard (~every 0.5s tick, background
        // thread; in-flight flag prevents overlapping dumpsys runs,
        // so the effective interval is max(0.5s, dumpsys time)).
        self.spawn_pin_guard();
        // Left-column device facts (~every 15s, or when the
        // designated device changed).
        if self.tick_count % 30 == 0
            || self.device_info_for != self.designated_serial()
        {
            self.refresh_device_info();
        }
        // Running-app dots refresh (~every 3s, background thread).
        if self.tick_count % 6 == 0 {
            self.refresh_running_apps();
        }
        // Re-apply locked volume periodically (sessions appear late).
        if self.cfg.volume_locked && self.tick_count % 10 == 0 {
            for id in self.procs.running_ids() {
                self.apply_volume_to(id);
            }
        }
        if self.dirty_config && self.tick_count % 4 == 0 {
            self.save_config();
        }
    }

    fn handle_event(&mut self, event: UiEvent) {
        match event {
            UiEvent::Devices(result) => {
                self.refreshing = false;
                match result {
                    Ok(devices) => {
                        for d in &devices {
                            self.log(
                                LogLevel::Info,
                                format!("{}    {:?}    {}", d.serial, d.state, d.model),
                            );
                        }
                        let usable = devices.iter().filter(|d| d.state.usable()).count();
                        let unauthorized = devices.len() - usable;
                        self.devices = devices;
                        // Auto-designate the first usable USB device.
                        if self.cfg.selected_serial.is_none() {
                            if let Some(d) = self
                                .devices
                                .iter()
                                .find(|d| !d.is_wifi && d.state.usable())
                            {
                                self.cfg.selected_serial = Some(d.serial.clone());
                            }
                        }
                        self.status = format!(
                            "设备列表已刷新：{usable} 台可用{}",
                            if unauthorized > 0 {
                                format!("，{unauthorized} 台未授权/离线")
                            } else {
                                String::new()
                            }
                        );
                    }
                    Err(e) => {
                        if let Some(hint) = explain_error_zh(&e) {
                            self.log(LogLevel::Err, hint.into());
                        }
                        self.log(LogLevel::Err, e);
                    }
                }
            }
            UiEvent::WifiConnected(result, addr) => match result {
                Ok(text) if text == "disconnected" => {
                    self.wifi_connected = false;
                    self.log(LogLevel::Info, format!("已断开 WiFi 连接 {addr}"));
                    self.status = "WiFi 已断开".into();
                    self.refresh_devices();
                }
                Ok(text) => {
                    self.wifi_connected = true;
                    self.cfg.wifi_addr = addr.clone();
                    self.apps_fetched_for = None;
                    self.log(LogLevel::Ok, format!("{text}，已设为指定设备，请重新获取用户 App"));
                    self.status = format!("已通过 WiFi 连接 {addr}");
                    self.mark_dirty();
                    self.refresh_devices();
                }
                Err(e) => {
                    if let Some(hint) = explain_error_zh(&e) {
                        self.log(LogLevel::Err, hint.into());
                    }
                    self.log(LogLevel::Err, e);
                    self.status = "WiFi 连接失败".into();
                }
            },
            UiEvent::Wireless(result) => match result {
                Ok((addr, lines)) => {
                    for line in lines {
                        self.log(LogLevel::Info, line);
                    }
                    self.wifi_connected = true;
                    self.cfg.wifi_addr = addr.clone();
                    self.log(
                        LogLevel::Ok,
                        format!("无线调试已开启并连接 {addr}，现在可拔掉 USB 线"),
                    );
                    self.status = format!("无线调试已连接 {addr}");
                    self.mark_dirty();
                    self.refresh_devices();
                }
                Err(e) => {
                    if let Some(hint) = explain_error_zh(&e) {
                        self.log(LogLevel::Err, hint.into());
                    }
                    self.log(LogLevel::Err, e);
                }
            },
            UiEvent::Apps(result, serial, recent) => {
                if !recent.is_empty() {
                    self.recent_order = recent;
                }
                self.fetching_apps = false;
                match result {
                    Ok((apps, lines)) => {
                        for line in lines {
                            let level = if line.starts_with('$') {
                                LogLevel::Cmd
                            } else {
                                LogLevel::Warn
                            };
                            self.log(level, line);
                        }
                        self.log(
                            LogLevel::Ok,
                            format!("已获取 {} 的 {} 个用户 App", self.designated_name(), apps.len()),
                        );
                        self.status = format!("{}：{} 个用户 App", self.designated_name(), apps.len());
                        if self.selected_app.is_none() {
                            self.selected_app = apps.first().map(|a| a.package.clone());
                        }
                        self.apps = apps;
                        self.apps_fetched_for = Some(serial.clone());
                        // Fill icons from the in-memory cache; extract
                        // the rest in background (APK streamed into
                        // memory, nothing written to disk).
                        for app in self.apps.iter_mut() {
                            let key = format!("{serial}|{}", app.package);
                            if let Some(icon) = self.icon_cache.get(&key) {
                                app.icon = Some(icon.clone());
                            }
                        }
                        let missing: Vec<UserApp> = self
                            .apps
                            .iter()
                            .filter(|a| a.icon.is_none())
                            .cloned()
                            .collect();
                        if !missing.is_empty() {
                            let adb = Adb::new(self.runtime.adb.clone());
                            let tx = self.tx.clone();
                            std::thread::spawn(move || {
                                // Dex first (system-rendered),
                                // APK extraction fallback.
                                let (done, log) =
                                    apps::ensure_icons_all(&adb, &serial, &missing);
                                let _ = tx.send(UiEvent::Icons(done, log));
                            });
                        }
                    }
                    Err(e) => {
                        if let Some(hint) = explain_error_zh(&e) {
                            self.log(LogLevel::Err, hint.into());
                        }
                        self.log(LogLevel::Err, format!("获取用户 App 失败：{e}"));
                    }
                }
            }
            UiEvent::Icons(done, log) => {
                for line in log {
                    self.log(LogLevel::Info, line);
                }
                if !done.is_empty() {
                    self.log(
                        LogLevel::Ok,
                        format!("已在内存缓存 {} 个 App 图标（不落盘）", done.len()),
                    );
                }
                let serial = self.apps_fetched_for.clone().unwrap_or_default();
                for (package, icon) in done {
                    self.icon_cache
                        .insert(format!("{serial}|{package}"), icon.clone());
                    if let Some(app) = self.apps.iter_mut().find(|a| a.package == package) {
                        app.icon = Some(icon);
                    }
                }
            }
            UiEvent::RunningApps(running, tasks, memory, serial) => {
                self.fetching_running = false;
                if self.designated_serial().as_deref() == Some(serial.as_str()) {
                    self.running_packages = running;
                    let mut displays: HashMap<String, Vec<u32>> = HashMap::new();
                    for (package, display_id) in tasks {
                        let entry = displays.entry(package).or_default();
                        if !entry.contains(&display_id) {
                            entry.push(display_id);
                        }
                    }
                    self.app_displays = displays;
                    self.app_memory_kb = memory;
                }
            }
            UiEvent::DeviceInfo(info, serial) => {
                self.fetching_device_info = false;
                if self.designated_serial().as_deref() == Some(serial.as_str()) {
                    self.device_info = Some(info);
                    self.device_info_for = Some(serial);
                }
            }
            UiEvent::AppShell(result) => {
                match result {
                    Ok(text) => self.log(LogLevel::Ok, text),
                    Err(e) => self.log(LogLevel::Err, e),
                }
                // Refresh status badges promptly after an action.
                self.refresh_running_apps();
            }
            UiEvent::ShellOutput(text) => {
                for line in text.lines() {
                    self.shell_output.push(line.to_string());
                }
                if self.shell_output.len() > 200 {
                    let excess = self.shell_output.len() - 200;
                    self.shell_output.drain(..excess);
                }
            }
            UiEvent::VolumeLog(msg) => {
                if msg != self.last_vol_msg {
                    let level = if msg.starts_with("音量已应用") {
                        LogLevel::Ok
                    } else {
                        LogLevel::Warn
                    };
                    self.log(level, msg.clone());
                    self.last_vol_msg = msg;
                }
            }
            UiEvent::DisplayPinned(card_id, display_id) => {
                if self.procs.pid_of(card_id).is_some() {
                    self.pinned_displays.insert(card_id, display_id);
                }
            }
            UiEvent::PinLog(card_id, message, is_error) => {
                if message.is_empty() {
                    self.pin_check_in_flight = false;
                } else {
                    if let Some(id) = card_id {
                        if is_error {
                            self.pin_cooldown.insert(
                                id,
                                std::time::Instant::now() + Duration::from_secs(5),
                            );
                        } else {
                            self.pin_cooldown.remove(&id);
                        }
                    }
                    self.log(
                        if is_error { LogLevel::Warn } else { LogLevel::Ok },
                        message,
                    );
                }
            }
        }
    }

    fn on_key(&mut self, event: &KeyDownEvent) {
        let Some(field) = self.focused_field else {
            return;
        };
        let key = event.keystroke.key.as_str();
        let buf: &mut String = match field {
            Field::Wifi => &mut self.cfg.wifi_addr,
            Field::Search => &mut self.search,
            Field::ParamResW => match &mut self.params_draft {
                Some(d) => &mut d.res_w,
                None => return,
            },
            Field::ParamResH => match &mut self.params_draft {
                Some(d) => &mut d.res_h,
                None => return,
            },
            Field::ParamDpi => match &mut self.params_draft {
                Some(d) => &mut d.dpi,
                None => return,
            },
            Field::ParamFps => match &mut self.params_draft {
                Some(d) => &mut d.fps,
                None => return,
            },
            Field::ParamBitrate => match &mut self.params_draft {
                Some(d) => &mut d.bitrate,
                None => return,
            },
            Field::ParamAudioBitrate => match &mut self.params_draft {
                Some(d) => &mut d.audio_bitrate,
                None => return,
            },
            Field::ParamTitle => match &mut self.params_draft {
                Some(d) => &mut d.title,
                None => return,
            },
            Field::ShellCmd => &mut self.shell_cmd,
        };
        match key {
            "backspace" => {
                buf.pop();
            }
            "escape" => {
                self.focused_field = None;
                return;
            }
            "enter" => {
                if field == Field::ShellCmd {
                    self.send_shell_cmd();
                } else {
                    self.focused_field = None;
                }
                return;
            }
            _ => {
                if let Some(ch) = &event.keystroke.key_char {
                    if !event.keystroke.modifiers.control && !event.keystroke.modifiers.platform {
                        buf.push_str(ch);
                    }
                }
            }
        }
        self.mark_dirty();
    }
}

// ---------- small components (prototype Btn / Toggle / Field / AppIcon) ----------

#[derive(Clone, Copy, PartialEq)]
enum BtnVariant {
    Default,
    Primary,
    Danger,
    Ghost,
}

fn btn_style(variant: BtnVariant) -> (u32, u32, u32) {
    // (bg, border, text)
    match variant {
        BtnVariant::Default => (PANEL2, BORDER, TEXT),
        BtnVariant::Primary => (PRIMARY, PRIMARY_BORDER, 0xffffff),
        BtnVariant::Danger => (0x3a2326, 0x5c3138, 0xf0a3a3),
        BtnVariant::Ghost => (TITLEBAR, TITLEBAR, MUTED),
    }
}

fn base_btn(label: impl Into<SharedString>, variant: BtnVariant) -> Div {
    let (bg, border, text) = btn_style(variant);
    div()
        .flex()
        .items_center()
        .justify_center()
        .flex_shrink_0()
        .min_h(px(28.))
        .gap_1()
        .px_2()
        .py_1()
        .rounded_md()
        .border_1()
        .border_color(rgb(border))
        .bg(rgb(bg))
        .text_size(px(12.))
        .text_center()
        .whitespace_nowrap()
        .overflow_hidden()
        .text_color(rgb(text))
        .cursor_pointer()
        .hover(|s| s.bg(rgb(0x2b303a)))
        .child(label.into())
}

fn section_title(title: &str) -> Div {
    div()
        .px_3()
        .pt_2()
        .pb_1()
        .text_size(px(12.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(MUTED))
        .child(title.to_string())
}

fn field_label(label: &str) -> Div {
    div()
        .mb_1()
        .text_size(px(11.5))
        .text_color(rgb(MUTED))
        .child(label.to_string())
}

fn app_icon(name: &str, color: u32, size_px: f32, icon: Option<&Arc<Image>>) -> Div {
    if let Some(icon) = icon {
        return div()
            .w(px(size_px))
            .h(px(size_px))
            .flex_shrink_0()
            .rounded(px(size_px * 0.24))
            .overflow_hidden()
            .flex()
            .items_center()
            .justify_center()
            .child(
                img(icon.clone())
                    .w(px(size_px))
                    .h(px(size_px))
                    .object_fit(ObjectFit::Cover),
            );
    }
    let initial: String = name.chars().take(1).collect();
    div()
        .w(px(size_px))
        .h(px(size_px))
        .flex_shrink_0()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(size_px * 0.24))
        .bg(rgb(color))
        .text_size(px((size_px * 0.44).round()))
        .text_center()
        .overflow_hidden()
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(0xffffff))
        .child(initial)
}

fn dot(color: u32, size_px: f32) -> Div {
    div()
        .w(px(size_px))
        .h(px(size_px))
        .flex_shrink_0()
        .rounded_full()
        .bg(rgb(color))
}

fn badge(label: String, bg: u32, text: u32) -> Div {
    div()
        .flex()
        .items_center()
        .justify_center()
        .flex_shrink_0()
        .min_h(px(18.))
        .gap_1()
        .px_2()
        .py_0()
        .rounded_full()
        .whitespace_nowrap()
        .bg(rgb(bg))
        .text_size(px(11.))
        .text_color(rgb(text))
        .child(label)
}

/// Segmented slider: 20 clickable segments rendering as track + fill +
/// thumb position, matching the prototype range input's look/density.
fn slider_segments<F>(value: u8, width: f32, locked_glow: bool, on_pick: F) -> Vec<Div>
where
    F: Fn(u8) -> Div,
{
    let filled = ((value as f32 / 100.0) * 20.0).round() as usize;
    (0..20)
        .map(|i| {
            let seg_value = ((i + 1) * 5) as u8;
            let color = if i < filled {
                if locked_glow { ACCENT } else { 0x8a94a3 }
            } else {
                0x343b46
            };
            on_pick(seg_value)
                .w(px(width / 20.0))
                .child(div().w_full().h(px(4.)).bg(rgb(color)))
        })
        .collect()
}

impl AppView {
    fn slider(
        &self,
        cx: &mut Context<Self>,
        value: u8,
        width: f32,
        locked_glow: bool,
        disabled: bool,
        apply: fn(&mut Self, u8),
    ) -> Div {
        // Draggable: pressing on any segment sets the value, and
        // moving with the left button held keeps updating as the
        // pointer crosses segments, so the thumb follows the drag.
        // The thumb is absolutely positioned by value (it used to be
        // appended after the track, pinned at the far end).
        let segments = slider_segments(value, width, locked_glow, |seg_value| {
            if disabled {
                div()
            } else {
                div()
                    .cursor_pointer()
                    .h(px(14.))
                    .flex()
                    .items_center()
                    .on_mouse_down(
                        gpui::MouseButton::Left,
                        cx.listener(move |this, _: &gpui::MouseDownEvent, _, cx| {
                            apply(this, seg_value);
                            cx.notify();
                        }),
                    )
                    .on_mouse_move(cx.listener(
                        move |this, event: &gpui::MouseMoveEvent, _, cx| {
                            if event.pressed_button == Some(gpui::MouseButton::Left) {
                                apply(this, seg_value);
                                cx.notify();
                            }
                        },
                    ))
            }
        });
        let thumb_x = (width * value as f32 / 100.0 - 6.0).clamp(0.0, width - 12.0);
        div()
            .relative()
            .flex()
            .items_center()
            .w(px(width))
            .h(px(14.))
            .opacity(if disabled { 0.45 } else { 1.0 })
            .children(segments)
            .child(
                div()
                    .absolute()
                    .left(px(thumb_x))
                    .top(px(1.))
                    .w(px(12.))
                    .h(px(12.))
                    .rounded_full()
                    .bg(rgb(if locked_glow { 0xffffff } else { 0xd7dde6 }))
                    .border_2()
                    .border_color(rgb(if locked_glow { ACCENT } else { 0x4a5361 })),
            )
    }

    fn text_input(
        &self,
        cx: &mut Context<Self>,
        field: Field,
        value: &str,
        placeholder: &str,
        mono: bool,
    ) -> Div {
        let focused = self.focused_field == Some(field);
        let shown = if value.is_empty() {
            placeholder.to_string()
        } else if focused {
            format!("{value}▏")
        } else {
            value.to_string()
        };
        div()
            .w_full()
            .px_2()
            .py_1()
            .rounded_md()
            .border_1()
            .border_color(rgb(if focused { ACCENT } else { BORDER }))
            .bg(rgb(INSET))
            .text_size(px(12.5))
            .text_color(rgb(if value.is_empty() { FAINT } else { TEXT }))
            .cursor_pointer()
            .truncate()
            .when(mono, |d| d)
            .on_mouse_down(gpui::MouseButton::Left, cx.listener(move |this, _: &gpui::MouseDownEvent, window, cx| {
                this.focused_field = Some(field);
                window.focus(&this.focus, cx);
                cx.notify();
            }))
            .child(shown)
    }

    // ---------- header ----------
    fn render_header(&mut self, cx: &mut Context<Self>) -> Div {
        let locked = self.cfg.volume_locked;
        let global_vol = self.cfg.global_volume;
        div()
            .flex_shrink_0()
            .border_b_1()
            .border_color(rgb(BORDER))
            .bg(rgb(TITLEBAR))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_3()
                    .px_3()
                    .py_2()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .w(px(28.))
                                    .h(px(28.))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .rounded_md()
                                    .bg(rgb(PRIMARY))
                                    .text_color(rgb(0xffffff))
                                    .text_size(px(15.))
                                    .text_center()
                                    .child("▣"),
                            )
                            .child(
                                div()
                                    .text_size(px(14.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(APP_TITLE),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .ml_1()
                                    .px_2()
                                    .py_0()
                                    .rounded_full()
                                    .border_1()
                                    .border_color(rgb(0x2c4a3a))
                                    .bg(rgb(0x1c2b23))
                                    .text_size(px(11.))
                                    .text_color(rgb(0x8fd6ae))
                                    .child(dot(GREEN, 7.))
                                    .child(format!("{}个App运行中", self.apps.iter().filter(|a| self.app_is_running(&a.package)).count())),
                            ),
                    )
                    .child(div().w(px(1.)).h(px(24.)).bg(rgb(BORDER)))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .px_2()
                            .py_1()
                            .rounded_md()
                            .border_1()
                            .border_color(rgb(if locked { ACCENT } else { BORDER_SOFT }))
                            .bg(rgb(if locked { ACCENT_DIM } else { PANEL3 }))
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .text_color(rgb(MUTED))
                                    .child("全局音量"),
                            )
                            .child(self.slider(
                                cx,
                                global_vol,
                                128.0,
                                locked,
                                false,
                                |this, v| this.on_global_volume(v),
                            ))
                            .child(
                                div()
                                    .w(px(32.))
                                    .text_size(px(13.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(if locked { 0xbcd8ff } else { TEXT }))
                                    .child(format!("{global_vol}")),
                            )
                            .child(
                                base_btn(
                                    if locked { "🔒 已锁定" } else { "未锁定" },
                                    if locked {
                                        BtnVariant::Primary
                                    } else {
                                        BtnVariant::Default
                                    },
                                )
                                .on_mouse_down(gpui::MouseButton::Left, cx.listener(|this, _: &gpui::MouseDownEvent, _, cx| {
                                    this.on_toggle_lock();
                                    cx.notify();
                                })),
                            ),
                    )
                    .child(div().flex_1())
                    .child({
                        let main_running = self.main_mirror_running();
                        base_btn(
                            if main_running {
                                "■ 关闭主屏幕 · 运行中"
                            } else {
                                "▶ 启动主屏幕"
                            },
                            if main_running {
                                BtnVariant::Danger
                            } else {
                                BtnVariant::Primary
                            },
                        )
                        .on_mouse_down(gpui::MouseButton::Left, cx.listener(
                            |this, _: &gpui::MouseDownEvent, _, cx| {
                                this.launch_main_screen();
                                cx.notify();
                            },
                        ))
                    })
                    .child(
                        base_btn("⚙ 修改默认参数", BtnVariant::Default).on_mouse_down(gpui::MouseButton::Left, cx.listener(
                            |this, _: &gpui::MouseDownEvent, _, cx| {
                                this.open_params_popup();
                                cx.notify();
                            },
                        )),
                    ),
            )
    }

    // ---------- left column ----------
    fn render_left(&mut self, cx: &mut Context<Self>) -> gpui::Stateful<Div> {
        let tab_wifi = self.cfg.tab_wifi;
        let connected = self.connected();
        let mut col = div()
            .w(px(232.))
            .flex_shrink_0()
            .h_full()
            .id("left-scroll")
            .overflow_y_scroll()
            .border_r_1()
            .border_color(rgb(BORDER))
            .bg(rgb(PANEL))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(section_title("设备与连接"))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .px_3()
                            .text_size(px(11.))
                            .text_color(rgb(MUTED))
                            .child(dot(if connected { GREEN } else { RED }, 8.))
                            .child(if connected { "已连接" } else { "未连接" }),
                    ),
            )
            .child(
                div()
                    .px_3()
                    .child(
                        div()
                            .flex()
                            .rounded_md()
                            .border_1()
                            .border_color(rgb(BORDER))
                            .bg(rgb(INSET))
                            .p(px(3.))
                            .child(self.tab_button(cx, "USB", !tab_wifi, false))
                            .child(self.tab_button(cx, "WiFi", tab_wifi, true)),
                    ),
            );
        if tab_wifi {
            col = col.child(self.render_wifi_tab(cx));
        } else {
            col = col.child(self.render_usb_tab(cx));
        }
        // Device facts box (总内存 / 存储 / size / density). The old
        // 「当前指定设备」 box was removed; the designated device is
        // the highlighted card above, fetching apps lives in the
        // center header.
        col = col.child(self.render_device_info(cx));
        col
    }

    fn render_device_info(&mut self, cx: &mut Context<Self>) -> Div {
        let info = self.device_info.clone().unwrap_or_default();
        let row = |label: &str, value: String| {
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    div()
                        .flex_shrink_0()
                        .text_size(px(11.5))
                        .text_color(rgb(MUTED))
                        .child(label.to_string()),
                )
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_size(px(12.))
                        .font_weight(FontWeight::MEDIUM)
                        .child(value),
                )
        };
        let mem = match (info.mem_total_kb, info.mem_avail_kb) {
            (Some(total), Some(avail)) => {
                format!("{} · 可用 {}", fmt_kb(total), fmt_kb(avail))
            }
            (Some(total), None) => fmt_kb(total),
            _ => "读取中…".into(),
        };
        let storage = match (info.storage_total_kb, info.storage_avail_kb) {
            (Some(total), Some(avail)) => {
                format!("{} · 可用 {}", fmt_kb(total), fmt_kb(avail))
            }
            (Some(total), None) => fmt_kb(total),
            _ => "读取中…".into(),
        };
        let size = info
            .display_size
            .clone()
            .unwrap_or_else(|| "读取中…".into());
        let density = info
            .density_dpi
            .map(|d| format!("{d} dpi"))
            .unwrap_or_else(|| "读取中…".into());
        let box_ = div()
            .mx_3()
            .mb_3()
            .rounded_md()
            .border_1()
            .border_color(rgb(BORDER_SOFT))
            .bg(rgb(PANEL3))
            .px_2()
            .py_2()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(11.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(MUTED))
                            .child("设备信息"),
                    )
                    .child(
                        base_btn("刷新", BtnVariant::Ghost).on_mouse_down(
                            gpui::MouseButton::Left,
                            cx.listener(|this, _: &gpui::MouseDownEvent, _, cx| {
                                this.device_info_for = None;
                                this.refresh_device_info();
                                cx.notify();
                            }),
                        ),
                    ),
            )
            .child(row("总内存", mem))
            .child(row("存储", storage))
            .child(row("屏幕 size", size))
            .child(row("density", density));
        box_
    }

    fn tab_button(&self, cx: &mut Context<Self>, label: &str, active: bool, wifi: bool) -> Div {
        div()
            .flex_1()
            .flex()
            .items_center()
            .justify_center()
            .gap_1()
            .py_1()
            .rounded_md()
            .bg(rgb(if active { 0x2b303a } else { INSET }))
            .text_size(px(12.5))
            .font_weight(if active {
                FontWeight::SEMIBOLD
            } else {
                FontWeight::NORMAL
            })
            .text_color(rgb(if active { 0xffffff } else { MUTED }))
            .cursor_pointer()
            .when(wifi && self.wifi_connected, |d| d.child(dot(GREEN, 6.)))
            .on_mouse_down(gpui::MouseButton::Left, cx.listener(move |this, _: &gpui::MouseDownEvent, _, cx| {
                this.cfg.tab_wifi = wifi;
                this.mark_dirty();
                cx.notify();
            }))
            .child(label.to_string())
    }

    fn render_usb_tab(&mut self, cx: &mut Context<Self>) -> Div {
        let mut list = div().px_3().pt_2().pb_3().flex().flex_col().gap_2();
        if self.devices.is_empty() {
            list = list.child(
                div()
                    .rounded_md()
                    .border_1()
                    .border_color(rgb(BORDER_SOFT))
                    .bg(rgb(PANEL3))
                    .px_2()
                    .py_2()
                    .text_size(px(12.))
                    .text_color(rgb(MUTED))
                    .child("未发现设备。连接 USB 并开启 USB 调试后点刷新。"),
            );
        }
        for device in self.devices.clone() {
            let selected = self.cfg.selected_serial.as_deref() == Some(device.serial.as_str())
                && !self.wifi_connected;
            let ok = device.state.usable();
            let serial = device.serial.clone();
            let model = device.model.clone();
            list = list.child(
                div()
                    .rounded_md()
                    .border_1()
                    .border_color(rgb(if selected && ok { ACCENT } else { BORDER_SOFT }))
                    .bg(rgb(if selected && ok { ACCENT_DIM } else { PANEL3 }))
                    .px_2()
                    .py_2()
                    .cursor_pointer()
                    .opacity(if ok { 1.0 } else { 0.75 })
                    .on_mouse_down(gpui::MouseButton::Left, cx.listener(move |this, _: &gpui::MouseDownEvent, _, cx| {
                        if ok {
                            this.cfg.selected_serial = Some(serial.clone());
                            this.wifi_connected = false;
                            this.status = format!("指定设备：{model}（USB）");
                            this.log(
                                LogLevel::Info,
                                format!("指定设备切换为 {model}（{serial}）"),
                            );
                            this.mark_dirty();
                        }
                        cx.notify();
                    }))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(dot(
                                if ok {
                                    GREEN
                                } else if device.state == crate::device::DeviceState::Unauthorized {
                                    AMBER
                                } else {
                                    RED
                                },
                                8.,
                            ))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(px(13.))
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(device.model.clone()),
                            )
                            .when(selected && ok, |d| {
                                d.child(badge("指定设备".into(), PRIMARY, 0xffffff))
                            }),
                    )
                    .child(
                        div()
                            .mt_1()
                            .pl_4()
                            .text_size(px(11.))
                            .text_color(rgb(FAINT))
                            .truncate()
                            .child(device.serial.clone()),
                    )
                    .child(
                        div()
                            .pl_4()
                            .text_size(px(11.5))
                            .text_color(rgb(if ok { 0x8fd6ae } else { AMBER }))
                            .child(format!(
                                "{}{}",
                                if device.is_wifi { "WiFi · " } else { "USB · " },
                                device.state.label_zh()
                            )),
                    ),
            );
        }
        list.child(
            base_btn(
                if self.refreshing {
                    "刷新中…"
                } else {
                    "刷新设备列表"
                },
                BtnVariant::Default,
            )
            .w_full()
            .mt_1()
            .on_mouse_down(gpui::MouseButton::Left, cx.listener(|this, _: &gpui::MouseDownEvent, _, cx| {
                this.refresh_devices();
                cx.notify();
            })),
        )
    }

    fn render_wifi_tab(&mut self, cx: &mut Context<Self>) -> Div {
        let wifi_addr = self.cfg.wifi_addr.clone();
        div()
            .px_3()
            .pt_2()
            .pb_3()
            .flex()
            .flex_col()
            .child(field_label("设备地址 IP:端口"))
            .child(self.text_input(cx, Field::Wifi, &wifi_addr, "192.168.1.100:5555", true))
            .child(
                div()
                    .flex()
                    .gap_2()
                    .mt_2()
                    .child(
                        base_btn(
                            if self.wifi_connected { "断开" } else { "连接" },
                            if self.wifi_connected {
                                BtnVariant::Danger
                            } else {
                                BtnVariant::Primary
                            },
                        )
                        .flex_1()
                        .on_mouse_down(gpui::MouseButton::Left, cx.listener(|this, _: &gpui::MouseDownEvent, _, cx| {
                            this.wifi_toggle();
                            cx.notify();
                        })),
                    )
                    .child(
                        base_btn("填入上次地址", BtnVariant::Default)
                            .flex_1()
                            .on_mouse_down(gpui::MouseButton::Left, cx.listener(|this, _: &gpui::MouseDownEvent, _, cx| {
                                let addr = this.cfg.wifi_addr.clone();
                                this.log(LogLevel::Info, format!("上次的 WiFi 地址：{addr}"));
                                cx.notify();
                            })),
                    ),
            )
            .child(
                base_btn("⚡ 一键开启无线调试", BtnVariant::Default)
                    .w_full()
                    .mt_2()
                    .on_mouse_down(gpui::MouseButton::Left, cx.listener(|this, _: &gpui::MouseDownEvent, _, cx| {
                        this.wireless_debug();
                        cx.notify();
                    })),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .mt_2()
                    .rounded_md()
                    .border_1()
                    .border_color(rgb(BORDER_SOFT))
                    .bg(rgb(PANEL3))
                    .px_2()
                    .py_2()
                    .text_size(px(12.))
                    .child(dot(
                        if self.wifi_connected { GREEN } else { 0x4a5361 },
                        8.,
                    ))
                    .child(if self.wifi_connected {
                        format!("WiFi 已连接 {wifi_addr}")
                    } else {
                        "WiFi 未连接（需与电脑同一局域网）".into()
                    }),
            )
            .child(
                div()
                    .mt_2()
                    .text_size(px(10.5))
                    .text_color(rgb(FAINT))
                    .child(format!("$ adb tcpip 5555\n$ adb connect {wifi_addr}")),
            )
    }
}

impl AppView {
    // ---------- center: apps ----------
    fn render_apps(&mut self, cx: &mut Context<Self>) -> Div {
        let fetched = self.apps_fetched_for.is_some()
            && self.apps_fetched_for == self.designated_serial();
        let running_n = self
            .apps
            .iter()
            .filter(|a| self.app_is_running(&a.package))
            .count();
        let section = div()
            .bg(rgb(PANEL))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .px_4()
                    .pt_3()
                    .pb_2()
                    .child(
                        div()
                            .text_size(px(16.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("已安装的App"),
                    )
                    .child(
                        div()
                            .text_size(px(12.5))
                            .text_color(rgb(MUTED))
                            .child(format!(
                                "{} · {}",
                                self.designated_name(),
                                if fetched {
                                    format!("{} 个", self.apps.len())
                                } else {
                                    "尚未获取".into()
                                }
                            )),
                    )
                    .when(fetched && running_n > 0, |d| {
                        d.child(badge(
                            format!("{running_n} 个运行中"),
                            0x1c2b23,
                            0x8fd6ae,
                        ))
                    })
                    .child(div().flex_1())
                    .child(
                        base_btn(
                            if self.fetching_apps {
                                "获取中…"
                            } else if fetched {
                                "重新获取"
                            } else {
                                "获取已安装的App"
                            },
                            BtnVariant::Default,
                        )
                        .min_h(px(32.))
                        .px_3()
                        .text_size(px(12.5))
                        .on_mouse_down(gpui::MouseButton::Left, cx.listener(|this, _: &gpui::MouseDownEvent, _, cx| {
                            this.fetch_apps();
                            cx.notify();
                        })),
                    ),
            );
        if !fetched {
            return section.child(
                div()
                    .px_4()
                    .pb_4()
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap_3()
                            .rounded(px(10.))
                            .border_1()
                            .border_color(rgb(BORDER))
                            .bg(rgb(PANEL3))
                            .px_4()
                            .py_4()
                            .text_size(px(13.))
                            .text_color(rgb(MUTED))
                            .child(format!(
                                "尚未获取 {} 的已安装 App。",
                                self.designated_name()
                            ))
                            .child(
                                base_btn("获取已安装的App", BtnVariant::Primary)
                                    .min_h(px(34.))
                                    .px_4()
                                    .text_size(px(13.))
                                    .on_mouse_down(gpui::MouseButton::Left,
                                    cx.listener(|this, _: &gpui::MouseDownEvent, _, cx| {
                                        this.fetch_apps();
                                        cx.notify();
                                    }),
                                ),
                            )
                            .child(
                                div()
                                    .text_size(px(11.))
                                    .text_color(rgb(FAINT))
                                    .child("pm list packages -3"),
                            ),
                    ),
            );
        }
        // search + status legend
        let search = self.search.clone();
        let legend = |label: &str, color: u32| {
            div()
                .flex()
                .items_center()
                .gap_1()
                .text_size(px(11.5))
                .text_color(rgb(MUTED))
                .child(dot(color, 8.))
                .child(label.to_string())
        };
        let controls = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_3()
            .child(
                div()
                    .w(px(320.))
                    .child(self.text_input(cx, Field::Search, &search, "搜索 App 名 / 包名", false)),
            )
            .child(legend("主屏运行", GREEN))
            .child(legend("虚拟屏运行", PURPLE))
            .child(legend("排队等待编码器", AMBER))
            .child(legend("未运行", 0x5b6472))
            .child(div().flex_1())
            .child(
                div()
                    .text_size(px(11.5))
                    .text_color(rgb(FAINT))
                    .child("运行中优先 · 最近使用排序 · 单击选中 · 双击新虚拟屏启动"),
            );
        // grid: enlarged entries, no internal scroll / height cap,
        // the center column scrolls as a whole.
        let query = search.trim().to_lowercase();
        let filtered: Vec<UserApp> = self
            .apps
            .iter()
            .filter(|a| {
                query.is_empty()
                    || a.name.to_lowercase().contains(&query)
                    || a.package.to_lowercase().contains(&query)
            })
            .cloned()
            .collect();
        // Order: pinned first (most recently pinned first), then
        // running, then recent use (this tool's own launch record
        // first, then device usagestats/recents), then name.
        // Stable within equal ranks.
        let mut filtered = filtered;
        let rank = |package: &str| -> usize {
            if let Some(i) = self.cfg.recent_apps.iter().position(|p| p == package) {
                i
            } else if let Some(i) = self.recent_order.iter().position(|p| p == package) {
                1000 + i
            } else {
                usize::MAX
            }
        };
        let pin_rank = |package: &str| -> usize {
            self.cfg
                .pinned_apps
                .iter()
                .position(|p| p == package)
                .unwrap_or(usize::MAX)
        };
        filtered.sort_by(|a, b| {
            pin_rank(&a.package)
                .cmp(&pin_rank(&b.package))
                .then(
                    (!self.app_is_running(&a.package))
                        .cmp(&!self.app_is_running(&b.package)),
                )
                .then(rank(&a.package).cmp(&rank(&b.package)))
                .then(a.name.cmp(&b.name))
        });
        // Equal spacing on all four sides: uniform 12px gap between
        // entries and the same 12px inset around the grid (the
        // section container below uses px_3/pb_3, controls sit 12px
        // above the grid).
        // Responsive: fill the center column width exactly.
        // Root cause of the old layout leaving a large blank strip:
        // cells got a fixed pixel width computed from the estimated
        // window width, but their min-content (status pill + memory
        // badge, both nowrap / flex_shrink_0) was wider than that
        // width, so flex_wrap wrapped early and the badges overflowed
        // the card. Now the grid itself stretches cells:
        // grid_cols(n) is repeat(n, minmax(0, 1fr)), so every row
        // fills the container width exactly at any window size, and
        // minmax(0, ...) lets cell content truncate instead of
        // forcing the cell wider. The width estimate below only
        // picks the column count (min cell ~300px), never a fixed
        // cell width.
        let avail = (self.cfg.main_w - 232.0 - 300.0 - 24.0).max(280.0);
        let cols = (((avail + 12.0) / 312.0).floor() as usize).max(1);
        let mut grid = div()
            .w_full()
            .grid()
            .grid_cols(cols.min(u16::MAX as usize) as u16)
            .gap_3()
            .mt_3();
        if filtered.is_empty() {
            grid = div().w_full().mt_3().child(
                div()
                    .w_full()
                    .py_6()
                    .text_size(px(13.))
                    .text_color(rgb(MUTED))
                    .child(format!("没有匹配「{search}」的 App。")),
            );
        }
        for app in filtered {
            grid = grid.child(self.render_app_cell(cx, &app));
        }
        section.child(div().px_3().pb_3().child(controls).child(grid))
    }

    /// One enlarged app entry: big icon, name/package, status badge.
    /// Single-click selects, double-click launches on a new virtual
    /// display (the four action buttons were removed; termination
    /// lives in the right-hand task list).
    fn render_app_cell(&mut self, cx: &mut Context<Self>, app: &UserApp) -> Div {
        let selected = self.selected_app.as_deref() == Some(app.package.as_str());
        let pinned_app = self.cfg.pinned_apps.iter().any(|p| p == &app.package);
        let running = self.app_is_running(&app.package);
        let (status_label, status_bg, status_text, status_dot) =
            self.app_status(&app.package);
        let package = app.package.clone();
        let pin_package = app.package.clone();
        div()
            // No fixed width: the grid column (minmax(0, 1fr))
            // stretches the card to fill its share of the container.
            // min_w_0 + overflow_hidden keep long names / badges
            // truncating inside the card at any width.
            .relative()
            .min_w_0()
            .overflow_hidden()
            .flex()
            .flex_col()
            .gap_2()
            .rounded(px(10.))
            .border_1()
            .border_color(rgb(if selected {
                ACCENT
            } else if running {
                0x2c4a3a
            } else {
                BORDER_SOFT
            }))
            .bg(rgb(if selected {
                ACCENT_DIM
            } else if running {
                0x1a2620
            } else {
                PANEL3
            }))
            .p_3()
            .cursor_pointer()
            .hover(|s| s.bg(rgb(PANEL2)).border_color(rgb(0x3d4654)))
            .on_mouse_down(gpui::MouseButton::Left, cx.listener(move |this, event: &gpui::MouseDownEvent, _, cx| {
                this.selected_app = Some(package.clone());
                if event.click_count >= 2 {
                    this.launch_app_virtual(&package);
                }
                cx.notify();
            }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(
                        div()
                            .relative()
                            .flex_shrink_0()
                            .child(app_icon(&app.name, app.color, 56., app.icon.as_ref()))
                            .when(running, |d| {
                                d.child(
                                    div()
                                        .absolute()
                                        .bottom(px(-2.))
                                        .right(px(-2.))
                                        .w(px(14.))
                                        .h(px(14.))
                                        .rounded_full()
                                        .border_2()
                                        .border_color(rgb(PANEL))
                                        .bg(rgb(status_dot)),
                                )
                            }),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            // Reserve the top-right corner for the pin button.
                            .pr(px(28.))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .truncate()
                                            .text_size(px(15.))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .child(app.name.clone()),
                                    )
                                    .when(selected, |d| {
                                        d.child(
                                            div()
                                                .flex_shrink_0()
                                                .text_size(px(15.))
                                                .text_color(rgb(ACCENT))
                                                .child("✓"),
                                        )
                                    }),
                            )
                            .child(
                                div()
                                    .truncate()
                                    .text_size(px(11.5))
                                    .text_color(rgb(FAINT))
                                    .child(app.package.clone()),
                            )
                            .child(
                                div()
                                    .mt_1()
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap_1()
                                            .flex_1()
                                            .min_w_0()
                                            .overflow_hidden()
                                            .min_h(px(20.))
                                            .px_2()
                                            .rounded_full()
                                            .bg(rgb(status_bg))
                                            .text_size(px(11.5))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(rgb(status_text))
                                            .child(dot(status_dot, 7.))
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .min_w_0()
                                                    .truncate()
                                                    .child(status_label),
                                            ),
                                    )
                                    .when_some(
                                        running
                                            .then(|| self.app_memory_kb.get(&app.package).copied())
                                            .flatten(),
                                        |d, mem_kb| {
                                            // Value + unit only (e.g. "256 MB"),
                                            // no 「内存」label text.
                                            d.child(badge(fmt_kb(mem_kb), 0x23272f, MUTED))
                                        },
                                    ),
                            ),
                    ),
            )
            // Pin toggle: small icon at the cell's top-right corner.
            // Highlighted when pinned, faint otherwise. Clicking it
            // must not select the cell or trigger double-click launch:
            // stop_propagation keeps the cell's mouse-down handler
            // from firing, and click_count > 1 is ignored so a
            // double-click does not toggle twice.
            .child(
                div()
                    .absolute()
                    .top(px(4.))
                    .right(px(4.))
                    .w(px(24.))
                    .h(px(24.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_full()
                    .border_1()
                    .border_color(rgb(if pinned_app { ACCENT } else { BORDER_SOFT }))
                    .bg(rgb(if pinned_app { ACCENT } else { 0x23272f }))
                    .text_size(px(11.))
                    .text_color(rgb(if pinned_app { 0xffffff } else { FAINT }))
                    .opacity(if pinned_app { 1.0 } else { 0.65 })
                    .cursor_pointer()
                    .hover(|s| s.opacity(1.0).border_color(rgb(ACCENT)))
                    .on_mouse_down(
                        gpui::MouseButton::Left,
                        cx.listener(move |this, event: &gpui::MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            if event.click_count == 1 {
                                this.toggle_pinned_app(&pin_package);
                            }
                            cx.notify();
                        }),
                    )
                    .child("📌"),
            )
    }


    // ---------- right column: current launched-app task list ----------
    /// 当前启动App任务列表: every running/queued window card on the
    /// designated device, plus apps with a live activity task that
    /// were started outside this tool. Single-click selects (and
    /// brings the scrcpy window to front); double-click terminates
    /// the entry and removes it from the list.
    fn render_right_tasks(&mut self, cx: &mut Context<Self>) -> Div {
        struct Entry {
            card_id: Option<u64>,
            package: Option<String>,
            name: String,
            detail: String,
            status: String,
            status_bg: u32,
            status_text: u32,
            status_dot: u32,
            icon_name: String,
            icon_color: u32,
            icon: Option<Arc<Image>>,
            pid: Option<u32>,
            title: String,
        }
        let serial = self.designated_serial();
        let mut entries: Vec<Entry> = Vec::new();
        let mut card_packages: HashSet<String> = HashSet::new();
        for card in &self.cfg.cards {
            if serial.as_deref() != Some(card.serial.as_str()) {
                continue;
            }
            let pid = self.procs.pid_of(card.id);
            if pid.is_none() && !card.encoder_queued {
                continue;
            }
            if let Some(pkg) = &card.package {
                card_packages.insert(pkg.clone());
            }
            let (status, status_bg, status_text, status_dot) = if card.encoder_queued {
                (
                    format!(
                        "排队等待编码器 {}/{}",
                        self.encoder_used(&card.serial, 0),
                        self.encoder_limit()
                    ),
                    0x2e2a1c,
                    0xe8c98a,
                    AMBER,
                )
            } else if card.kind == CardKind::Virtual {
                let label = match self.pinned_displays.get(&card.id) {
                    Some(d) => format!("虚拟屏运行中 · display {d}"),
                    None => "虚拟屏运行中".into(),
                };
                (label, 0x241f3d, PURPLE, PURPLE)
            } else {
                ("主镜像运行中".into(), ACCENT_DIM, 0xbcd8ff, ACCENT)
            };
            let app = card
                .package
                .as_ref()
                .and_then(|pkg| self.apps.iter().find(|a| &a.package == pkg));
            entries.push(Entry {
                card_id: Some(card.id),
                package: card.package.clone(),
                name: card
                    .app_name
                    .clone()
                    .unwrap_or_else(|| card.title.clone()),
                detail: card
                    .package
                    .clone()
                    .unwrap_or_else(|| card.serial.clone()),
                status,
                status_bg,
                status_text,
                status_dot,
                icon_name: app.map(|a| a.name.clone()).unwrap_or_else(|| card.title.clone()),
                icon_color: app.map(|a| a.color).unwrap_or(ACCENT),
                icon: app.and_then(|a| a.icon.clone()),
                pid,
                title: card.title.clone(),
            });
        }
        // Apps with a live task but no card here (started on the
        // phone / main screen outside this tool).
        for app in &self.apps {
            if card_packages.contains(&app.package)
                || !self.app_displays.contains_key(&app.package)
            {
                continue;
            }
            let (status, status_bg, status_text, status_dot) =
                self.app_status(&app.package);
            entries.push(Entry {
                card_id: None,
                package: Some(app.package.clone()),
                name: app.name.clone(),
                detail: app.package.clone(),
                status,
                status_bg,
                status_text,
                status_dot,
                icon_name: app.name.clone(),
                icon_color: app.color,
                icon: app.icon.clone(),
                pid: None,
                title: app.name.clone(),
            });
        }
        let count = entries.len();
        let encoder_line = format!(
            "编码器占用 {}/{} 路",
            serial
                .as_deref()
                .map(|s| self.encoder_used(s, 0))
                .unwrap_or(0),
            self.encoder_limit()
        );
        let mut list = div()
            .flex_1()
            .min_h_0()
            .id("tasks-scroll")
            .overflow_y_scroll()
            .px_3()
            .pb_3()
            .flex()
            .flex_col()
            .gap_2();
        if entries.is_empty() {
            list = list.child(
                div()
                    .rounded(px(10.))
                    .border_1()
                    .border_color(rgb(BORDER_SOFT))
                    .bg(rgb(PANEL3))
                    .px_3()
                    .py_4()
                    .text_size(px(12.5))
                    .text_color(rgb(MUTED))
                    .child("暂无启动中的 App。双击中间的 App 条目，在新虚拟屏启动后会出现在这里。"),
            );
        }
        for entry in entries {
            let selected = entry.package.is_some()
                && self.selected_app.as_deref() == entry.package.as_deref();
            let card_id = entry.card_id;
            let package = entry.package.clone();
            let pid = entry.pid;
            let title = entry.title.clone();
            list = list.child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .rounded(px(10.))
                    .border_1()
                    .border_color(rgb(if selected { ACCENT } else { BORDER_SOFT }))
                    .bg(rgb(if selected { ACCENT_DIM } else { PANEL3 }))
                    .px_2()
                    .py_2()
                    .cursor_pointer()
                    .hover(|s| s.bg(rgb(PANEL2)).border_color(rgb(0x3d4654)))
                    .on_mouse_down(
                        gpui::MouseButton::Left,
                        cx.listener(move |this, event: &gpui::MouseDownEvent, _, cx| {
                            if let Some(pkg) = &package {
                                this.selected_app = Some(pkg.clone());
                            }
                            if event.click_count >= 2 {
                                this.terminate_task(card_id, package.as_deref());
                            } else if let Some(pid) = pid {
                                window_state::bring_to_front(Some(pid), &title);
                            }
                            cx.notify();
                        }),
                    )
                    .child(app_icon(&entry.icon_name, entry.icon_color, 40., entry.icon.as_ref()))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .truncate()
                                    .text_size(px(13.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(entry.name.clone()),
                            )
                            .child(
                                div()
                                    .truncate()
                                    .text_size(px(11.))
                                    .text_color(rgb(FAINT))
                                    .child(entry.detail.clone()),
                            )
                            .child(
                                div()
                                    .mt_1()
                                    .flex()
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap_1()
                                            .min_h(px(18.))
                                            .px_2()
                                            .rounded_full()
                                            .bg(rgb(entry.status_bg))
                                            .text_size(px(11.))
                                            .text_color(rgb(entry.status_text))
                                            .child(dot(entry.status_dot, 6.))
                                            .child(entry.status.clone()),
                                    ),
                            ),
                    ),
            );
        }
        div()
            .w(px(300.))
            .flex_shrink_0()
            .h_full()
            .flex()
            .flex_col()
            .border_l_1()
            .border_color(rgb(BORDER))
            .bg(rgb(PANEL))
            .child(
                div()
                    .px_3()
                    .pt_3()
                    .pb_2()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .text_size(px(15.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child("当前启动App"),
                            )
                            .when(count > 0, |d| {
                                d.child(badge(format!("{count} 个任务"), 0x1c2b23, 0x8fd6ae))
                            }),
                    )
                    .child(
                        div()
                            .mt_1()
                            .text_size(px(11.5))
                            .text_color(rgb(FAINT))
                            .child(format!("{encoder_line} · 单击选中/置前 · 双击终止并移除")),
                    ),
            )
            .child(list)
    }


    // ---------- 修改默认参数 popup ----------
    /// Modal overlay editing the global default params. Save writes
    /// the registry config; every subsequent launch (virtual
    /// display / main mirror) uses them, running windows keep
    /// their locked params.
    fn render_params_popup(&mut self, cx: &mut Context<Self>) -> Div {
        let Some(draft) = &self.params_draft else {
            return div();
        };
        let (res_w, res_h, dpi, fps, bitrate, audio_bitrate, title) = (
            draft.res_w.clone(),
            draft.res_h.clone(),
            draft.dpi.clone(),
            draft.fps.clone(),
            draft.bitrate.clone(),
            draft.audio_bitrate.clone(),
            draft.title.clone(),
        );
        let p = draft.params.clone();
        let encoder_limit = draft.encoder_limit;
        let pin_force_restart = draft.pin_force_restart;

        let num_field = |this: &mut Self,
                         cx: &mut Context<Self>,
                         label: &str,
                         field: Field,
                         value: &str,
                         hint: &str|
         -> Div {
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .w(px(96.))
                        .flex_shrink_0()
                        .text_size(px(12.5))
                        .text_color(rgb(MUTED))
                        .child(label.to_string()),
                )
                .child(div().w(px(110.)).child(
                    this.text_input(cx, field, value, hint, true),
                ))
                .child(
                    div()
                        .text_size(px(11.))
                        .text_color(rgb(FAINT))
                        .child(hint.to_string()),
                )
        };
        let toggle = |cx: &mut Context<Self>,
                      label: &str,
                      on: bool,
                      apply: fn(&mut ParamsDraft)|
         -> Div {
            div()
                .flex()
                .items_center()
                .gap_2()
                .cursor_pointer()
                .on_mouse_down(
                    gpui::MouseButton::Left,
                    cx.listener(move |this, _: &gpui::MouseDownEvent, _, cx| {
                        if let Some(d) = &mut this.params_draft {
                            apply(d);
                        }
                        cx.notify();
                    }),
                )
                .child(
                    div()
                        .w(px(36.))
                        .h(px(20.))
                        .flex_shrink_0()
                        .rounded_full()
                        .bg(rgb(if on { PRIMARY } else { 0x343b46 }))
                        .child(
                            div()
                                .w(px(16.))
                                .h(px(16.))
                                .mt(px(2.))
                                .ml(px(if on { 18. } else { 2. }))
                                .rounded_full()
                                .bg(rgb(0xffffff)),
                        ),
                )
                .child(div().text_size(px(12.5)).child(label.to_string()))
        };
        let cycle = |cx: &mut Context<Self>,
                     label: &str,
                     value: String,
                     apply: fn(&mut ParamsDraft)|
         -> Div {
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .w(px(96.))
                        .flex_shrink_0()
                        .text_size(px(12.5))
                        .text_color(rgb(MUTED))
                        .child(label.to_string()),
                )
                .child(
                    base_btn(format!("{value} ⇄"), BtnVariant::Default).on_mouse_down(
                        gpui::MouseButton::Left,
                        cx.listener(move |this, _: &gpui::MouseDownEvent, _, cx| {
                            if let Some(d) = &mut this.params_draft {
                                apply(d);
                            }
                            cx.notify();
                        }),
                    ),
                )
        };

        let panel = div()
            .occlude()
            .w(px(520.))
            .max_h(px(720.))
            .id("params-popup-scroll")
            .overflow_y_scroll()
            .rounded(px(12.))
            .border_1()
            .border_color(rgb(BORDER))
            .bg(rgb(PANEL))
            .p_4()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(16.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("修改默认参数"),
                    )
                    .child(badge("全局使用 · 保存到注册表".into(), ACCENT_DIM, 0xbcd8ff)),
            )
            .child(
                div()
                    .text_size(px(11.5))
                    .text_color(rgb(FAINT))
                    .child("后续启动虚拟屏/主屏幕统一使用；已运行窗口参数锁定不变。"),
            )
            .child(num_field(self, cx, "分辨率宽", Field::ParamResW, &res_w, "320-3840"))
            .child(num_field(self, cx, "分辨率高", Field::ParamResH, &res_h, "320-3840"))
            .child(num_field(self, cx, "DPI", Field::ParamDpi, &dpi, "120-640"))
            .child(num_field(self, cx, "帧率 fps", Field::ParamFps, &fps, "15-240"))
            .child(num_field(self, cx, "码率 Mbps", Field::ParamBitrate, &bitrate, "1-100"))
            .child(cycle(cx, "视频编码", p.codec.clone(), |d| {
                d.params.codec = match d.params.codec.as_str() {
                    "h264" => "h265".into(),
                    "h265" => "av1".into(),
                    _ => "h264".into(),
                };
            }))
            .child(toggle(cx, "音频转发", p.audio, |d| d.params.audio = !d.params.audio))
            .child(cycle(cx, "音频编码", p.audio_codec.clone(), |d| {
                d.params.audio_codec = match d.params.audio_codec.as_str() {
                    "opus" => "aac".into(),
                    "aac" => "flac".into(),
                    "flac" => "raw".into(),
                    _ => "opus".into(),
                };
            }))
            .child(num_field(
                self,
                cx,
                "音频码率 Kbps",
                Field::ParamAudioBitrate,
                &audio_bitrate,
                "32-512",
            ))
            .child(num_field(self, cx, "窗口标题", Field::ParamTitle, &title, "虚拟屏"))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_3()
                    .pt_1()
                    .child(toggle(cx, "无边框", p.borderless, |d| {
                        d.params.borderless = !d.params.borderless
                    }))
                    .child(toggle(cx, "保持常亮", p.stay_awake, |d| {
                        d.params.stay_awake = !d.params.stay_awake
                    }))
                    .child(toggle(cx, "启动熄屏", p.turn_screen_off, |d| {
                        d.params.turn_screen_off = !d.params.turn_screen_off
                    }))
                    .child(toggle(cx, "窗口置顶", p.always_on_top, |d| {
                        d.params.always_on_top = !d.params.always_on_top
                    }))
                    .child(toggle(cx, "全屏", p.fullscreen, |d| {
                        d.params.fullscreen = !d.params.fullscreen
                    }))
                    .child(toggle(cx, "禁止控制", p.no_control, |d| {
                        d.params.no_control = !d.params.no_control
                    }))
                    .child(toggle(cx, "记住位置", p.remember_pos, |d| {
                        d.params.remember_pos = !d.params.remember_pos
                    })),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .pt_1()
                    .child(
                        div()
                            .w(px(96.))
                            .flex_shrink_0()
                            .text_size(px(12.5))
                            .text_color(rgb(MUTED))
                            .child("编码器上限"),
                    )
                    .child(base_btn("−", BtnVariant::Default).on_mouse_down(
                        gpui::MouseButton::Left,
                        cx.listener(|this, _: &gpui::MouseDownEvent, _, cx| {
                            if let Some(d) = &mut this.params_draft {
                                d.encoder_limit = d.encoder_limit.saturating_sub(1).max(1);
                            }
                            cx.notify();
                        }),
                    ))
                    .child(
                        div()
                            .w(px(64.))
                            .text_center()
                            .text_size(px(13.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(format!("{encoder_limit} 路")),
                    )
                    .child(base_btn("+", BtnVariant::Default).on_mouse_down(
                        gpui::MouseButton::Left,
                        cx.listener(|this, _: &gpui::MouseDownEvent, _, cx| {
                            if let Some(d) = &mut this.params_draft {
                                d.encoder_limit = (d.encoder_limit + 1).min(8);
                            }
                            cx.notify();
                        }),
                    ))
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(rgb(FAINT))
                            .child("默认 2 路保底两视频"),
                    ),
            )
            .child(toggle(
                cx,
                "跳转拉回最后手段：强制重启 App（默认关，开启会重置 App 状态）",
                pin_force_restart,
                |d| d.pin_force_restart = !d.pin_force_restart,
            ))
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap_2()
                    .pt_2()
                    .child(base_btn("取消", BtnVariant::Default).on_mouse_down(
                        gpui::MouseButton::Left,
                        cx.listener(|this, _: &gpui::MouseDownEvent, _, cx| {
                            this.params_draft = None;
                            this.focused_field = None;
                            cx.notify();
                        }),
                    ))
                    .child(base_btn("保存参数", BtnVariant::Primary).on_mouse_down(
                        gpui::MouseButton::Left,
                        cx.listener(|this, _: &gpui::MouseDownEvent, _, cx| {
                            this.save_params_popup();
                            cx.notify();
                        }),
                    )),
            );
        // Modal: occlude() blocks mouse events from reaching the
        // UI below (click-through bug: overlay had no hit
        // blocking, so clicks landed on app cells/buttons behind).
        div()
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .occlude()
            .flex()
            .items_center()
            .justify_center()
            .bg(gpui::rgba(0x00000099))
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(|_, _: &gpui::MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                }),
            )
            .child(panel)
    }

    // ---------- footer: log drawer + status ----------
    // Only the log remains: clicking it expands the drawer upward
    // to 1/3 of the window height, clicking again folds it away.
    // (投屏窗口 / 会话 tabs were removed; their stats live in the
    // status bar. Header has 启动主屏幕 / 修改默认参数.)
    fn render_footer(&mut self, cx: &mut Context<Self>) -> Div {
        let drawer_h = (self.cfg.main_h / 3.0).clamp(220.0, 560.0);
        let mut footer = div()
            .flex_shrink_0()
            .border_t_1()
            .border_color(rgb(BORDER))
            .bg(rgb(TITLEBAR));
        if self.log_expanded {
            footer = footer.child(
                div()
                    .h(px(drawer_h))
                    .border_b_1()
                    .border_color(rgb(BORDER_SOFT))
                    .child(self.render_log_tab(cx)),
            );
        }
        if self.shell_expanded {
            footer = footer.child(
                div()
                    .h(px(drawer_h))
                    .border_b_1()
                    .border_color(rgb(BORDER_SOFT))
                    .child(self.render_shell_tab(cx)),
            );
        }
        let active = self.log_expanded;
        let shell_active = self.shell_expanded;
        footer.child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_3()
                .px_3()
                .pt_1()
                .pb_1()
                .text_size(px(12.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1()
                        .min_h(px(30.))
                        .px_3()
                        .rounded_t(px(8.))
                        .border_1()
                        .border_color(rgb(if active { BORDER } else { BORDER_SOFT }))
                        .bg(rgb(if active { LOG_BG } else { PANEL3 }))
                        .text_size(px(12.5))
                        .font_weight(if active {
                            FontWeight::SEMIBOLD
                        } else {
                            FontWeight::NORMAL
                        })
                        .text_color(rgb(if active { TEXT } else { MUTED }))
                        .cursor_pointer()
                        .hover(|s| s.bg(rgb(PANEL2)).text_color(rgb(TEXT)))
                        .on_mouse_down(gpui::MouseButton::Left, cx.listener(|this, _: &gpui::MouseDownEvent, _, cx| {
                            this.log_expanded = !this.log_expanded;
                            if this.log_expanded {
                                this.shell_expanded = false;
                            }
                            cx.notify();
                        }))
                        .child(format!("日志 ({})", self.logs.len()))
                        .child(if active { "▾" } else { "▴" }),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1()
                        .min_h(px(30.))
                        .px_3()
                        .rounded_t(px(8.))
                        .border_1()
                        .border_color(rgb(if shell_active { BORDER } else { BORDER_SOFT }))
                        .bg(rgb(if shell_active { LOG_BG } else { PANEL3 }))
                        .text_size(px(12.5))
                        .font_weight(if shell_active {
                            FontWeight::SEMIBOLD
                        } else {
                            FontWeight::NORMAL
                        })
                        .text_color(rgb(if shell_active { TEXT } else { MUTED }))
                        .cursor_pointer()
                        .hover(|s| s.bg(rgb(PANEL2)).text_color(rgb(TEXT)))
                        .on_mouse_down(gpui::MouseButton::Left, cx.listener(|this, _: &gpui::MouseDownEvent, _, cx| {
                            this.shell_expanded = !this.shell_expanded;
                            if this.shell_expanded {
                                this.log_expanded = false;
                            }
                            cx.notify();
                        }))
                        .child("adb shell")
                        .child(if shell_active { "▾" } else { "▴" }),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1()
                        .min_w_0()
                        .child(dot(if self.connected() { GREEN } else { RED }, 8.))
                        .child(div().truncate().child(self.status.clone())),
                )
                .child(
                    div()
                        .text_color(rgb(MUTED))
                        .child(format!(
                            "投屏窗口 {}/{} · 编码器 {}/{} 路 · 全局音量 {}{}",
                            self.running_count(),
                            self.cfg.cards.len(),
                            self.designated_serial()
                                .map(|serial| self.encoder_used(&serial, 0))
                                .unwrap_or(0),
                            self.encoder_limit(),
                            self.cfg.global_volume,
                            if self.cfg.volume_locked { " 🔒" } else { "" }
                        )),
                )
                .child(
                    div()
                        .text_size(px(11.))
                        .text_color(rgb(FAINT))
                        .child(format!(
                            "{} · {}",
                            self.adb_version_label, self.scrcpy_version_label
                        )),
                )
                .child(div().flex_1())
                .when(active, |d| {
                    d.child(
                        base_btn("📋 复制日志", BtnVariant::Ghost).on_mouse_down(gpui::MouseButton::Left, cx.listener(
                            |this, _: &gpui::MouseDownEvent, _, cx| {
                                this.copy_log_to_clipboard(cx);
                                cx.notify();
                            },
                        )),
                    )
                    .child(base_btn("清空日志", BtnVariant::Ghost).on_mouse_down(gpui::MouseButton::Left, cx.listener(
                        |this, _: &gpui::MouseDownEvent, _, cx| {
                            this.logs.clear();
                            cx.notify();
                        },
                    )))
                }),
        )
    }

    /// Bottom adb-shell window: type a command, Enter/发送 runs
    /// `adb -s <designated> shell <cmd>`, output shown above.
    fn render_shell_tab(&mut self, cx: &mut Context<Self>) -> Div {
        let cmd = self.shell_cmd.clone();
        let mut output = div()
            .flex_1()
            .min_h_0()
            .id("shell-scroll")
            .overflow_y_scroll()
            .px_3()
            .py_2()
            .flex()
            .flex_col();
        if self.shell_output.is_empty() {
            output = output.child(
                div()
                    .py_4()
                    .text_size(px(12.5))
                    .text_color(rgb(FAINT))
                    .child(format!(
                        "向指定设备（{}）发送 adb shell 命令，如 wm size / dumpsys activity activities / pm list packages -3",
                        self.designated_name()
                    )),
            );
        }
        for line in self.shell_output.clone() {
            let is_cmd = line.starts_with("$ adb shell");
            output = output.child(
                div()
                    .text_size(px(12.))
                    .text_color(rgb(if is_cmd { 0xa9c6ea } else { MUTED }))
                    .child(if line.is_empty() { " ".to_string() } else { line }),
            );
        }
        div()
            .h_full()
            .flex()
            .flex_col()
            .bg(rgb(LOG_BG))
            .child(output)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_3()
                    .py_2()
                    .border_t_1()
                    .border_color(rgb(BORDER_SOFT))
                    .child(
                        div()
                            .text_size(px(12.5))
                            .text_color(rgb(FAINT))
                            .child("adb shell"),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(self.text_input(
                                cx,
                                Field::ShellCmd,
                                &cmd,
                                "输入命令后回车，如 wm size",
                                true,
                            )),
                    )
                    .child(base_btn("发送", BtnVariant::Primary).on_mouse_down(
                        gpui::MouseButton::Left,
                        cx.listener(|this, _: &gpui::MouseDownEvent, _, cx| {
                            this.send_shell_cmd();
                            cx.notify();
                        }),
                    ))
                    .child(base_btn("清空", BtnVariant::Ghost).on_mouse_down(
                        gpui::MouseButton::Left,
                        cx.listener(|this, _: &gpui::MouseDownEvent, _, cx| {
                            this.shell_output.clear();
                            cx.notify();
                        }),
                    )),
            )
    }

    fn render_log_tab(&mut self, cx: &mut Context<Self>) -> gpui::Stateful<Div> {
        let mut log_area = div()
            .h_full()
            .id("log-scroll")
            .overflow_y_scroll()
            .bg(rgb(LOG_BG))
            .px_3()
            .py_2()
            .flex()
            .flex_col();
        if self.logs.is_empty() {
            log_area = log_area.child(
                div()
                    .py_4()
                    .text_size(px(12.5))
                    .text_color(rgb(FAINT))
                    .child("暂无日志。"),
            );
        }
        for line in self.logs.clone() {
            let (icon, color) = match line.level {
                LogLevel::Ok => ("✓", 0x8fd6ae),
                LogLevel::Warn => ("⚠", 0xe8c98a),
                LogLevel::Err => ("✕", 0xf0a3a3),
                LogLevel::Cmd => ("$", 0xa9c6ea),
                LogLevel::Info => ("i", MUTED),
            };
            let text = line.text.clone();
            log_area = log_area.child(
                div()
                    .flex()
                    .gap_2()
                    .py_0()
                    .rounded_md()
                    .px_1()
                    .text_size(px(12.))
                    .cursor_pointer()
                    .hover(|s| s.bg(rgb(PANEL3)))
                    .on_mouse_down(gpui::MouseButton::Left, cx.listener(move |this, _: &gpui::MouseDownEvent, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
                        this.status = "日志行已复制到剪贴板".into();
                        cx.notify();
                    }))
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_color(rgb(FAINT))
                            .child(format!("[{}]", line.time)),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .w(px(14.))
                            .text_center()
                            .text_color(rgb(color))
                            .child(icon),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_color(rgb(color))
                            .truncate()
                            .child(line.text),
                    ),
            );
        }
        log_area
    }
}

impl Render for AppView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl gpui::IntoElement {
        // Remember main-window bounds for the next launch.
        let bounds = window.bounds();
        let (x, y) = (f32::from(bounds.origin.x), f32::from(bounds.origin.y));
        let (w, h) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
        if self.cfg.main_x != Some(x)
            || self.cfg.main_y != Some(y)
            || (self.cfg.main_w - w).abs() > 1.0
            || (self.cfg.main_h - h).abs() > 1.0
        {
            self.cfg.main_x = Some(x);
            self.cfg.main_y = Some(y);
            self.cfg.main_w = w;
            self.cfg.main_h = h;
            self.dirty_config = true;
        }
        div()
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(BG))
            .text_color(rgb(TEXT))
            .text_size(px(13.))
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                this.on_key(event);
                cx.notify();
            }))
            .child(self.render_header(cx))
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .child(self.render_left(cx))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .id("center-scroll")
                            .overflow_y_scroll()
                            .bg(rgb(BG))
                            .child(self.render_apps(cx)),
                    )
                    .child(self.render_right_tasks(cx))
            )
            .child(self.render_footer(cx))
            .when(self.params_draft.is_some(), |d| {
                d.child(self.render_params_popup(cx))
            })
    }
}



