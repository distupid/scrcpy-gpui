//! GPUI native UI: 1:1 layout reproduction of docs/ui-prototype/App.tsx.
//! Colors/sizes come from docs/ui-prototype/index.css (see docs/LAYOUT.md).
//! No live preview anywhere: cards and app entries show icon + status only.

use crate::apps::{self, UserApp};
use crate::config::{self, AppConfig, CardKind, Params, WindowCard, APP_TITLE};
use crate::device::{explain_error_zh, Adb, Device};
use crate::scrcpy::{self, ProcessManager, Runtime};
use crate::{display_pin, volume, window_state};
use gpui::{
    div, img, prelude::*, px, rgb, ClipboardItem, Context, Div, FocusHandle,
    FontWeight, KeyDownEvent, ObjectFit, SharedString, Window,
};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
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
const PURPLE_BG: u32 = 0x1d1a2b;
const PURPLE_BORDER: u32 = 0x3a3358;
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
    Title,
    ResW,
    ResH,
}

/// Bottom drawer tabs (向上折叠标签页).
#[derive(Clone, Copy, PartialEq, Eq)]
enum LogTab {
    Log,
    Windows,
    Session,
}

/// What to do after an async app shell action (force-stop) finishes.
enum AppFollow {
    None,
    LaunchVirtual(String),
    LaunchMainScreen(String),
}

enum UiEvent {
    RunningApps(HashSet<String>, Vec<(String, u32)>, String),
    AppShell(Result<String, String>, AppFollow),
    PinLog(String, bool), // (message, is_error)
    DisplayPinned(u64, u32), // card_id, virtual display id
    Devices(Result<Vec<Device>, String>),
    WifiConnected(Result<String, String>, String),
    Wireless(Result<(String, Vec<String>), String>),
    Apps(Result<(Vec<UserApp>, Vec<String>), String>, String),
    Icons(Vec<(String, PathBuf)>),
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
    cfg_path: PathBuf,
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
    res_w_text: String,
    res_h_text: String,
    tx: Sender<UiEvent>,
    rx: Receiver<UiEvent>,
    proc_log_tx: Sender<(u64, String)>,
    proc_log_rx: Receiver<(u64, String)>,
    tick_count: u64,
    snapshot: Option<Vec<WindowCard>>,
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
    /// Right column: false = 默认参数 summary (user HTML), true = editor.
    params_expanded: bool,
    /// Bottom drawer: tab + expanded (height = 1/3 of the window).
    log_tab: LogTab,
    log_expanded: bool,
    /// card_id -> virtual display id discovered after start; the
    /// guard poll keeps the card's app pinned to it.
    pinned_displays: HashMap<u64, u32>,
    pin_check_in_flight: bool,
    /// Volume worker: UI only enqueues (pid, volume); a background
    /// thread coalesces and applies via one WASAPI enumeration.
    vol_tx: Sender<(u32, u8)>,
}

impl AppView {
    pub fn new(
        window: &mut Window,
        cx: &mut Context<Self>,
        mut cfg: AppConfig,
        cfg_path: PathBuf,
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
                let _ = volume::set_process_volumes(&targets);
            }
        });
        let (proc_log_tx, proc_log_rx) = channel();
        let res_w_text = cfg.params.res_w.to_string();
        let res_h_text = cfg.params.res_h.to_string();
        let mut view = Self {
            cfg,
            cfg_path,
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
            res_w_text,
            res_h_text,
            tx,
            rx,
            proc_log_tx,
            proc_log_rx,
            tick_count: 0,
            snapshot: None,
            scrcpy_version_label,
            adb_version_label,
            dirty_config: false,
            running_packages: HashSet::new(),
            app_displays: HashMap::new(),
            fetching_running: false,
            params_expanded: false,
            log_tab: LogTab::Log,
            log_expanded: false,
            pinned_displays: HashMap::new(),
            pin_check_in_flight: false,
            vol_tx,
        };
        for line in startup_logs {
            view.log(LogLevel::Warn, line);
        }
        view.log(LogLevel::Info, format!("运行时目录：{}", view.runtime.dir.display()));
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
        if let Err(e) = config::save(&self.cfg, &self.cfg_path) {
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
        self.log(LogLevel::Cmd, "$ adb devices -l".into());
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
            let _ = tx.send(UiEvent::Apps(result, serial));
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

    fn encoder_status_text(&self, card: &WindowCard) -> String {
        let used = self.encoder_used(&card.serial, card.id)
            + usize::from(self.procs.pid_of(card.id).is_some());
        let limit = self.encoder_limit();
        if self.procs.pid_of(card.id).is_some() {
            format!("占用中 {used}/{limit} · 参数已锁定")
        } else if card.encoder_queued {
            format!("排队等待 {used}/{limit}")
        } else {
            format!("未占用 {used}/{limit}")
        }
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
                    self.spawn_display_pin(card_id, card.serial.clone(), package, before);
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

    /// Background: wait for the new virtual display to appear,
    /// record its id for the guard, and make sure the app is on it
    /// (am start --display) even if --start-app raced.
    fn spawn_display_pin(
        &mut self,
        card_id: u64,
        serial: String,
        package: String,
        before: HashSet<u32>,
    ) {
        let adb = Adb::new(self.runtime.adb.clone());
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            for _ in 0..20 {
                std::thread::sleep(Duration::from_millis(500));
                let now = display_pin::list_display_ids(&adb, &serial);
                let fresh: Vec<u32> = now
                    .difference(&before)
                    .copied()
                    .filter(|id| *id != 0)
                    .collect();
                if let Some(display_id) = fresh.into_iter().max() {
                    let _ = tx.send(UiEvent::DisplayPinned(card_id, display_id));
                    // Ensure the app task sits on this display.
                    let tasks = display_pin::fetch_tasks(&adb, &serial);
                    let on_it = tasks
                        .iter()
                        .any(|t| t.package == package && t.display_id == display_id);
                    if !on_it {
                        let task_id = tasks
                            .iter()
                            .find(|t| t.package == package)
                            .and_then(|t| t.task_id);
                        match display_pin::pull_back(&adb, &serial, &package, task_id, display_id)
                        {
                            Ok(how) => {
                                let _ = tx.send(UiEvent::PinLog(
                                    format!(
                                        "已固定 {package} 到虚拟屏 display {display_id}（{how}）"
                                    ),
                                    false,
                                ));
                            }
                            Err(e) => {
                                let _ = tx.send(UiEvent::PinLog(e, true));
                            }
                        }
                    } else {
                        let _ = tx.send(UiEvent::PinLog(
                            format!("{package} 已固定在虚拟屏 display {display_id}，守护中（跳回主屏将自动拉回）"),
                            false,
                        ));
                    }
                    return;
                }
            }
            let _ = tx.send(UiEvent::PinLog(
                format!("未能识别 {package} 的虚拟屏 display id，守护未启动（App 仍由 --start-app=+ 启动在虚拟屏）"),
                true,
            ));
        });
    }

    /// Guard poll (background): every pinned card's app must stay on
    /// its virtual display; if it migrated, pull it back.
    fn spawn_pin_guard(&mut self) {
        if self.pin_check_in_flight || self.pinned_displays.is_empty() {
            return;
        }
        let targets: Vec<(u64, String, String, u32)> = self
            .pinned_displays
            .iter()
            .filter_map(|(card_id, display_id)| {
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
        let adb = Adb::new(self.runtime.adb.clone());
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            // Group by serial: one dumpsys per device.
            let mut serials: Vec<String> = targets.iter().map(|t| t.1.clone()).collect();
            serials.sort();
            serials.dedup();
            for serial in serials {
                let tasks = display_pin::fetch_tasks(&adb, &serial);
                for (_, _, package, display_id) in
                    targets.iter().filter(|t| t.1 == serial)
                {
                    let mine: Vec<_> =
                        tasks.iter().filter(|t| &t.package == package).collect();
                    if mine.is_empty() {
                        continue; // app closed; nothing to pin
                    }
                    if mine.iter().any(|t| t.display_id == *display_id) {
                        continue; // still pinned
                    }
                    let task_id = mine.first().and_then(|t| t.task_id);
                    let from = mine.first().map(|t| t.display_id).unwrap_or(0);
                    match display_pin::pull_back(&adb, &serial, package, task_id, *display_id) {
                        Ok(how) => {
                            let _ = tx.send(UiEvent::PinLog(
                                format!(
                                    "检测到 {package} 跳到 display {from}，已拉回虚拟屏 display {display_id}（{how}）"
                                ),
                                false,
                            ));
                        }
                        Err(e) => {
                            let _ = tx.send(UiEvent::PinLog(e, true));
                        }
                    }
                }
            }
            let _ = tx.send(UiEvent::PinLog(String::new(), false)); // guard done marker
        });
    }

    fn stop_card(&mut self, card_id: u64) {
        self.pinned_displays.remove(&card_id);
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

    fn restart_card(&mut self, card_id: u64) {
        // A running card restarts with its locked params in its own
        // encoder slot; a stopped card goes through the normal gate
        // (and queues if the device is already at the limit).
        let was_running = self.procs.pid_of(card_id).is_some();
        self.stop_card(card_id);
        self.start_card_inner(card_id, was_running);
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

    fn new_virtual(&mut self, params: Params, source: &str) {
        let Some(serial) = self.designated_serial() else {
            self.log(LogLevel::Warn, "请先在左侧指定一台设备。".into());
            return;
        };
        let n = self
            .cfg
            .cards
            .iter()
            .filter(|c| c.kind == CardKind::Virtual)
            .count()
            + 1;
        let title = if params.title.trim().is_empty() || params.title.trim() == "虚拟屏" {
            format!("虚拟屏 {n}")
        } else {
            params.title.trim().to_string()
        };
        let cascade = (n % 3) as i32 * 40;
        let (win_w, win_h) = Self::portrait_window_size(&params);
        let card = WindowCard {
            kind: CardKind::Virtual,
            title: title.clone(),
            serial,
            device_name: self.designated_name(),
            borderless: params.borderless,
            pinned: params.always_on_top,
            x: 700 + cascade,
            y: 0,
            w: win_w,
            h: win_h,
            params,
            ..WindowCard::default()
        };
        self.log(LogLevel::Info, format!("新建虚拟屏（{source}）：{title}"));
        self.add_card(card, true);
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
            icon_path: app.icon_path.map(|p| p.to_string_lossy().into_owned()),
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

    /// Async `am force-stop`, then an optional follow-up launch.
    fn spawn_force_stop(&mut self, package: &str, follow: AppFollow) {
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
            let _ = tx.send(UiEvent::AppShell(result, follow));
        });
    }

    /// 终止: stop its scrcpy window(s) first (releases the encoder
    /// slot and the pin guard), then force-stop the app itself.
    fn terminate_app(&mut self, package: &str) {
        let card_ids: Vec<u64> = self
            .cfg
            .cards
            .iter()
            .filter(|c| c.package.as_deref() == Some(package))
            .map(|c| c.id)
            .collect();
        for id in card_ids {
            self.stop_card(id);
        }
        self.spawn_force_stop(package, AppFollow::None);
        self.status = format!("正在终止 {package}");
    }

    /// 重启: a running virtual card restarts in its own locked
    /// encoder slot (--start-app=+ force-stops first); an app on the
    /// main screen restarts there; otherwise force-stop then launch
    /// on a fresh virtual display.
    fn restart_app(&mut self, package: &str) {
        if let Some(card) = self
            .cfg
            .cards
            .iter()
            .find(|c| {
                c.package.as_deref() == Some(package)
                    && self.procs.pid_of(c.id).is_some()
            })
            .cloned()
        {
            self.log(
                LogLevel::Info,
                format!("重启 {}（复用原窗口与锁定参数）", card.title),
            );
            self.restart_card(card.id);
            return;
        }
        let on_main = self
            .app_displays
            .get(package)
            .map(|d| d.contains(&0))
            .unwrap_or(false);
        if on_main {
            self.spawn_force_stop(
                package,
                AppFollow::LaunchMainScreen(package.to_string()),
            );
        } else {
            // Clear queued/stopped cards for this app so the fresh
            // launch is the single source of truth.
            let card_ids: Vec<u64> = self
                .cfg
                .cards
                .iter()
                .filter(|c| c.package.as_deref() == Some(package))
                .map(|c| c.id)
                .collect();
            for id in card_ids {
                self.stop_card(id);
            }
            self.spawn_force_stop(package, AppFollow::LaunchVirtual(package.to_string()));
        }
        self.status = format!("正在重启 {package}");
    }

    /// 在主屏幕启动: `am start --display 0`. Any virtual-display pin
    /// for this app is released first, otherwise the guard would
    /// pull it straight back; the empty virtual window keeps its
    /// encoder slot until stopped (logged, not hidden).
    fn launch_app_main_screen(&mut self, package: &str) {
        let pinned_cards: Vec<u64> = self
            .cfg
            .cards
            .iter()
            .filter(|c| {
                c.package.as_deref() == Some(package)
                    && self.pinned_displays.contains_key(&c.id)
            })
            .map(|c| c.id)
            .collect();
        for id in &pinned_cards {
            self.pinned_displays.remove(id);
        }
        if !pinned_cards.is_empty() {
            self.log(
                LogLevel::Warn,
                "已解除虚拟屏固定守护，App 将移到主屏幕；空虚拟屏窗口仍占用编码器，可在底部「投屏窗口」标签停止。".into(),
            );
        }
        self.spawn_start_on_main_screen(package);
    }

    fn spawn_start_on_main_screen(&mut self, package: &str) {
        let Some(serial) = self.designated_serial() else {
            self.log(LogLevel::Warn, "请先在左侧指定一台设备。".into());
            return;
        };
        self.log(
            LogLevel::Cmd,
            format!("$ adb -s {serial} shell am start --display 0 -n {package}/<launcher>"),
        );
        let adb = Adb::new(self.runtime.adb.clone());
        let tx = self.tx.clone();
        self.status = format!("正在主屏幕启动 {package}");
        let package = package.to_string();
        std::thread::spawn(move || {
            let result = display_pin::start_on_display(&adb, &serial, &package, 0);
            let _ = tx.send(UiEvent::AppShell(result, AppFollow::None));
        });
    }

    fn stop_all(&mut self) {
        self.snapshot = Some(self.cfg.cards.clone());
        let n = self.running_count();
        self.procs.kill_all();
        self.log(LogLevel::Warn, format!("已停止全部窗口（{n} 个进程）"));
        self.status = "全部窗口已停止".into();
        self.save_config();
    }

    fn restore_session(&mut self) {
        // Restore device selection, params and the window-card list with
        // their positions. Per spec this does NOT auto-start mirroring;
        // the user presses 启动 on each card (or 新建) when ready.
        if let Some(snapshot) = self.snapshot.take() {
            self.cfg.cards = snapshot;
            self.log(
                LogLevel::Ok,
                format!(
                    "已恢复上次会话：{} 个窗口卡片（未自动投屏，点卡片「启动」开始）",
                    self.cfg.cards.len()
                ),
            );
        } else if self.cfg.cards.is_empty() {
            self.log(
                LogLevel::Warn,
                "没有可恢复的上次会话记录（config.json 中无窗口卡片）。".into(),
            );
        } else {
            self.log(
                LogLevel::Ok,
                format!(
                    "已按 config.json 恢复上次会话：{} 个窗口卡片、指定设备与参数（未自动投屏）",
                    self.cfg.cards.len()
                ),
            );
        }
        self.status = "已恢复上次会话".into();
        self.mark_dirty();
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
            let _ = tx.send(UiEvent::RunningApps(running, tasks, serial));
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
        // Virtual-display pin guard (~every 2s, background thread).
        if self.tick_count % 4 == 0 {
            self.spawn_pin_guard();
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
            UiEvent::Apps(result, serial) => {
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
                        // Background icon extraction for cache misses.
                        let missing: Vec<UserApp> = self
                            .apps
                            .iter()
                            .filter(|a| a.icon_path.is_none())
                            .cloned()
                            .collect();
                        if !missing.is_empty() {
                            let adb = Adb::new(self.runtime.adb.clone());
                            let tx = self.tx.clone();
                            std::thread::spawn(move || {
                                let done = apps::ensure_icons(&adb, &serial, &missing);
                                let _ = tx.send(UiEvent::Icons(done));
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
            UiEvent::Icons(done) => {
                if !done.is_empty() {
                    self.log(
                        LogLevel::Ok,
                        format!("已缓存 {} 个 App 图标到本地", done.len()),
                    );
                }
                for (package, path) in done {
                    if let Some(app) = self.apps.iter_mut().find(|a| a.package == package) {
                        app.icon_path = Some(path);
                    }
                }
            }
            UiEvent::RunningApps(running, tasks, serial) => {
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
                }
            }
            UiEvent::AppShell(result, follow) => {
                match result {
                    Ok(text) => {
                        self.log(LogLevel::Ok, text);
                        match follow {
                            AppFollow::None => {}
                            AppFollow::LaunchVirtual(package) => {
                                self.selected_app = Some(package.clone());
                                self.launch_app_virtual(&package);
                            }
                            AppFollow::LaunchMainScreen(package) => {
                                self.spawn_start_on_main_screen(&package);
                            }
                        }
                    }
                    Err(e) => self.log(LogLevel::Err, e),
                }
                // Refresh status badges promptly after an action.
                self.refresh_running_apps();
            }
            UiEvent::DisplayPinned(card_id, display_id) => {
                if self.procs.pid_of(card_id).is_some() {
                    self.pinned_displays.insert(card_id, display_id);
                }
            }
            UiEvent::PinLog(message, is_error) => {
                if message.is_empty() {
                    self.pin_check_in_flight = false;
                } else {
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
            Field::Title => &mut self.cfg.params.title,
            Field::ResW => &mut self.res_w_text,
            Field::ResH => &mut self.res_h_text,
        };
        match key {
            "backspace" => {
                buf.pop();
            }
            "escape" | "enter" => {
                self.focused_field = None;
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
        match field {
            Field::ResW => {
                if let Ok(v) = self.res_w_text.parse::<u32>() {
                    self.cfg.params.res_w = v.clamp(320, 7680);
                }
            }
            Field::ResH => {
                if let Ok(v) = self.res_h_text.parse::<u32>() {
                    self.cfg.params.res_h = v.clamp(240, 4320);
                }
            }
            _ => {}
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
    Active,
}

fn btn_style(variant: BtnVariant) -> (u32, u32, u32) {
    // (bg, border, text)
    match variant {
        BtnVariant::Default => (PANEL2, BORDER, TEXT),
        BtnVariant::Primary => (PRIMARY, PRIMARY_BORDER, 0xffffff),
        BtnVariant::Danger => (0x3a2326, 0x5c3138, 0xf0a3a3),
        BtnVariant::Ghost => (TITLEBAR, TITLEBAR, MUTED),
        BtnVariant::Active => (ACCENT_DIM, ACCENT, 0xbcd8ff),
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

fn app_icon(name: &str, color: u32, size_px: f32, icon_path: Option<&PathBuf>) -> Div {
    if let Some(path) = icon_path {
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
                img(path.clone())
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
                .h(px(4.))
                .bg(rgb(color))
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
        let segments = slider_segments(value, width, locked_glow, |seg_value| {
            if disabled {
                div()
            } else {
                div().cursor_pointer().on_mouse_down(gpui::MouseButton::Left, cx.listener(
                    move |this, _: &gpui::MouseDownEvent, _, cx| {
                        apply(this, seg_value);
                        cx.notify();
                    },
                ))
            }
        });
        div()
            .flex()
            .items_center()
            .w(px(width))
            .h(px(14.))
            .opacity(if disabled { 0.45 } else { 1.0 })
            .children(segments)
            .child(
                div()
                    .w(px(12.))
                    .h(px(12.))
                    .rounded_full()
                    .bg(rgb(if locked_glow { 0xffffff } else { 0xd7dde6 }))
                    .border_2()
                    .border_color(rgb(if locked_glow { ACCENT } else { 0x4a5361 })),
            )
    }

    fn card_slider(&self, cx: &mut Context<Self>, card_id: u64, value: u8) -> Div {
        let disabled = self.cfg.volume_locked;
        let segments = slider_segments(value, 112.0, false, |seg_value| {
            if disabled {
                div()
            } else {
                div().cursor_pointer().on_mouse_down(gpui::MouseButton::Left, cx.listener(
                    move |this, _: &gpui::MouseDownEvent, _, cx| {
                        if let Some(card) =
                            this.cfg.cards.iter_mut().find(|c| c.id == card_id)
                        {
                            card.volume = seg_value;
                        }
                        this.apply_volume_to(card_id);
                        this.mark_dirty();
                        cx.notify();
                    },
                ))
            }
        });
        div()
            .flex()
            .items_center()
            .w(px(112.))
            .h(px(14.))
            .opacity(if disabled { 0.45 } else { 1.0 })
            .children(segments)
    }

    fn toggle(
        &self,
        cx: &mut Context<Self>,
        label: &str,
        mono: Option<String>,
        on: bool,
        apply: fn(&mut Self, bool),
    ) -> Div {
        let mut left = div()
            .flex_1()
            .min_w_0()
            .child(div().text_size(px(12.5)).truncate().child(label.to_string()));
        if let Some(mono) = mono {
            left = left.child(
                div()
                    .text_size(px(10.5))
                    .text_color(rgb(FAINT))
                    .truncate()
                    .child(mono),
            );
        }
        div()
            .flex()
            .items_center()
            .justify_between()
            .gap_2()
            .px_1()
            .py_1()
            .rounded_md()
            .cursor_pointer()
            .hover(|s| s.bg(rgb(PANEL2)))
            .on_mouse_down(gpui::MouseButton::Left, cx.listener(move |this, _: &gpui::MouseDownEvent, _, cx| {
                apply(this, !on);
                this.mark_dirty();
                cx.notify();
            }))
            .child(left)
            .child(
                div()
                    .w(px(34.))
                    .h(px(18.))
                    .flex_shrink_0()
                    .rounded_full()
                    .bg(rgb(if on { PRIMARY } else { 0x39404c }))
                    .flex()
                    .items_center()
                    .when(on, |d| d.justify_end())
                    .child(
                        div()
                            .w(px(14.))
                            .h(px(14.))
                            .mx(px(2.))
                            .rounded_full()
                            .bg(rgb(0xffffff)),
                    ),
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

    fn cycle_select(
        &self,
        cx: &mut Context<Self>,
        label: String,
        apply: fn(&mut Self),
    ) -> Div {
        div()
            .w_full()
            .px_1()
            .py_1()
            .rounded_md()
            .border_1()
            .border_color(rgb(BORDER))
            .bg(rgb(INSET))
            .text_size(px(12.5))
            .text_color(rgb(TEXT))
            .truncate()
            .cursor_pointer()
            .hover(|s| s.border_color(rgb(ACCENT)))
            .on_mouse_down(gpui::MouseButton::Left, cx.listener(move |this, _: &gpui::MouseDownEvent, _, cx| {
                apply(this);
                this.mark_dirty();
                cx.notify();
            }))
            .child(format!("{label} ▾"))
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
                    .child(
                        base_btn("■ 全部停止", BtnVariant::Danger).on_mouse_down(gpui::MouseButton::Left, cx.listener(
                            |this, _: &gpui::MouseDownEvent, _, cx| {
                                this.stop_all();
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
        // Designated device box
        let serial_label = self
            .designated_serial()
            .unwrap_or_else(|| "—".into());
        col = col.child(
            div()
                .mx_3()
                .mb_3()
                .rounded_md()
                .border_1()
                .border_color(rgb(ACCENT))
                .bg(rgb(ACCENT_DIM))
                .px_2()
                .py_2()
                .child(
                    div()
                        .text_size(px(11.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(0xbcd8ff))
                        .child("当前指定设备"),
                )
                .child(
                    div()
                        .mt_1()
                        .text_size(px(13.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .truncate()
                        .child(self.designated_name()),
                )
                .child(
                    div()
                        .text_size(px(11.))
                        .text_color(rgb(MUTED))
                        .truncate()
                        .child(format!(
                            "{} · {}",
                            serial_label,
                            if self.wifi_connected { "WiFi / TCP" } else { "USB" }
                        )),
                )
                .child(
                    base_btn(
                        if self.fetching_apps {
                            "获取中…"
                        } else {
                            "获取该设备用户 App"
                        },
                        BtnVariant::Primary,
                    )
                    .w_full()
                    .mt_2()
                    .on_mouse_down(gpui::MouseButton::Left, cx.listener(|this, _: &gpui::MouseDownEvent, _, cx| {
                        this.fetch_apps();
                        cx.notify();
                    })),
                )
                .child(
                    div()
                        .mt_1()
                        .text_size(px(10.))
                        .text_color(rgb(FAINT))
                        .truncate()
                        .child(format!(
                            "$ adb -s {serial_label} shell pm list packages -3"
                        )),
                ),
        );
        col
    }

    fn stat_row(&self, label: &str, value: String) -> Div {
        div()
            .flex()
            .justify_between()
            .mt_1()
            .text_size(px(11.5))
            .text_color(rgb(MUTED))
            .child(label.to_string())
            .child(div().text_color(rgb(TEXT)).child(value))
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
        .child(
            div()
                .mt_2()
                .text_size(px(10.5))
                .text_color(rgb(FAINT))
                .child("$ adb devices -l"),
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
                    .child("单击选中 · 双击新虚拟屏启动"),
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
        let mut grid = div().flex().flex_wrap().gap_2().mt_3();
        if filtered.is_empty() {
            grid = grid.child(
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
        section.child(div().px_4().pb_4().child(controls).child(grid))
    }

    /// One enlarged app entry: big icon, name/package, status badge,
    /// and an always-visible action row wired to real adb/scrcpy
    /// operations (新虚拟屏 / 主屏幕 / 重启 / 终止).
    fn render_app_cell(&mut self, cx: &mut Context<Self>, app: &UserApp) -> Div {
        let selected = self.selected_app.as_deref() == Some(app.package.as_str());
        let running = self.app_is_running(&app.package);
        let (status_label, status_bg, status_text, status_dot) =
            self.app_status(&app.package);
        let package = app.package.clone();
        let pkg_virtual = package.clone();
        let pkg_main = package.clone();
        let pkg_restart = package.clone();
        let pkg_terminate = package.clone();
        let action_btn = |label: &str, variant: BtnVariant, enabled: bool| {
            base_btn(label.to_string(), variant)
                .flex_1()
                .min_h(px(32.))
                .px_1()
                .text_size(px(12.5))
                .opacity(if enabled { 1.0 } else { 0.45 })
        };
        div()
            .w(px(344.))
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
            .px_3()
            .py_3()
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
                            .child(app_icon(&app.name, app.color, 56., app.icon_path.as_ref()))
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
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap_1()
                                            .min_h(px(20.))
                                            .px_2()
                                            .rounded_full()
                                            .bg(rgb(status_bg))
                                            .text_size(px(11.5))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(rgb(status_text))
                                            .child(dot(status_dot, 7.))
                                            .child(status_label),
                                    ),
                            ),
                    ),
            )
            .child(
                div()
                    .flex()
                    .gap_1()
                    .child(
                        action_btn("▶ 新虚拟屏", BtnVariant::Primary, true)
                            .on_mouse_down(gpui::MouseButton::Left, cx.listener(move |this, _: &gpui::MouseDownEvent, _, cx| {
                                cx.stop_propagation();
                                this.selected_app = Some(pkg_virtual.clone());
                                this.launch_app_virtual(&pkg_virtual);
                                cx.notify();
                            })),
                    )
                    .child(
                        action_btn("主屏幕启动", BtnVariant::Default, true)
                            .on_mouse_down(gpui::MouseButton::Left, cx.listener(move |this, _: &gpui::MouseDownEvent, _, cx| {
                                cx.stop_propagation();
                                this.selected_app = Some(pkg_main.clone());
                                this.launch_app_main_screen(&pkg_main);
                                cx.notify();
                            })),
                    )
                    .child(
                        action_btn("⟲ 重启", BtnVariant::Default, running)
                            .on_mouse_down(gpui::MouseButton::Left, cx.listener(move |this, _: &gpui::MouseDownEvent, _, cx| {
                                cx.stop_propagation();
                                this.selected_app = Some(pkg_restart.clone());
                                this.restart_app(&pkg_restart);
                                cx.notify();
                            })),
                    )
                    .child(
                        action_btn("■ 终止", BtnVariant::Danger, running)
                            .on_mouse_down(gpui::MouseButton::Left, cx.listener(move |this, _: &gpui::MouseDownEvent, _, cx| {
                                cx.stop_propagation();
                                this.selected_app = Some(pkg_terminate.clone());
                                this.terminate_app(&pkg_terminate);
                                cx.notify();
                            })),
                    ),
            )
    }

    // ---------- center: window cards ----------
    fn render_cards(&mut self, cx: &mut Context<Self>) -> Div {
        let mut wrap = div()
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .px_3()
                    .pt_2()
                    .pb_2()
                    .child(
                        div()
                            .text_size(px(14.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("投屏窗口管理"),
                    )
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(rgb(MUTED))
                            .child(format!(
                                "{} 个运行中 · 共 {} 个窗口",
                                self.running_count(),
                                self.cfg.cards.len()
                            )),
                    )
                    .child(
                        div()
                            .text_size(px(10.5))
                            .text_color(rgb(FAINT))
                            .child("卡片只显示图标与状态，不渲染画面"),
                    )
                    .child(div().flex_1())
            );
        let mut list = div().px_3().pb_3().flex().flex_col().gap_2();
        if self.cfg.cards.is_empty() {
            list = list.child(
                div()
                    .rounded_md()
                    .border_1()
                    .border_color(rgb(BORDER))
                    .px_4()
                    .py_8()
                    .text_size(px(13.))
                    .text_color(rgb(MUTED))
                    .child("没有窗口。选中上方 App 启动，或用右侧参数「用此参数启动」。"),
            );
        }
        for card in self.cfg.cards.clone() {
            list = list.child(self.render_card(cx, &card));
        }
        wrap = wrap.child(list);
        wrap
    }

    fn render_card(&mut self, cx: &mut Context<Self>, card: &WindowCard) -> Div {
        let pid = self.procs.pid_of(card.id);
        let running = pid.is_some();
        let p = &card.params;
        let icon_path = card.icon_path.as_ref().map(PathBuf::from);
        let icon = match &card.app_name {
            Some(name) => app_icon(name, 0x3a4250, 48., icon_path.as_ref()),
            None => div()
                .w(px(48.))
                .h(px(48.))
                .flex_shrink_0()
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(12.))
                .border_1()
                .border_color(rgb(if card.kind == CardKind::Main {
                    ACCENT
                } else {
                    BORDER
                }))
                .bg(rgb(if card.kind == CardKind::Main {
                    ACCENT_DIM
                } else {
                    PANEL3
                }))
                .text_size(px(21.))
                .text_center()
                .child(if card.kind == CardKind::Main { "▣" } else { "▭" }),
        };
        let id = card.id;
        let mut header = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_2()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_size(px(13.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .truncate()
                    .child(card.title.clone()),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .px_2()
                    .rounded_full()
                    .bg(rgb(if running { 0x1c2b23 } else { 0x2a2e36 }))
                    .text_size(px(11.))
                    .text_color(rgb(if running { 0x8fd6ae } else { MUTED }))
                    .child(dot(if running { GREEN } else { 0x5b6472 }, 6.))
                    .child(if running { "运行中" } else { "已停止" }),
            );
        if card.kind == CardKind::Virtual {
            header = header.child(badge(
                if card.borderless {
                    "无边框".into()
                } else {
                    "有边框".into()
                },
                if card.borderless { PURPLE_BG } else { 0x2a2e36 },
                if card.borderless { PURPLE } else { MUTED },
            ));
        }
        if card.pinned {
            header = header.child(badge("已置顶".into(), ACCENT_DIM, 0xbcd8ff));
        }
        header = header
            .child(div().flex_1())
            .child(
                div()
                    .text_size(px(11.5))
                    .text_color(rgb(FAINT))
                    .child(match pid {
                        Some(pid) => format!("PID {pid}"),
                        None => "PID —".into(),
                    }),
            );
        let subline = format!(
            "{}{}（{}）{}",
            card.package
                .as_ref()
                .map(|pkg| format!("{pkg} · "))
                .unwrap_or_default(),
            card.device_name,
            card.serial,
            if card.kind == CardKind::Virtual {
                format!(" · --new-display={}x{}/{}", p.res_w, p.res_h, p.dpi)
            } else {
                " · 主镜像".into()
            }
        );
        let stat = |label: &str, value: String| {
            div()
                .flex_1()
                .min_w(px(110.))
                .child(
                    div()
                        .text_size(px(11.5))
                        .text_color(rgb(FAINT))
                        .truncate()
                        .child(label.to_string()),
                )
                .child(div().text_size(px(11.5)).truncate().child(value))
        };
        let mut actions = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_1()
            .border_t_1()
            .border_color(rgb(BORDER_SOFT))
            .px_3()
            .py_2();
        if card.kind == CardKind::Virtual && running {
            actions = actions.child(
                base_btn("弹出无边框窗口", BtnVariant::Active).on_mouse_down(gpui::MouseButton::Left, cx.listener(
                    move |this, _: &gpui::MouseDownEvent, _, cx| {
                        if let Some(pid) = this.procs.pid_of(id) {
                            window_state::bring_to_front(pid);
                            this.log(LogLevel::Info, "无边框窗口已置于最前".into());
                        }
                        cx.notify();
                    },
                )),
            );
        }
        let pinned = card.pinned;
        actions = actions
            .child(
                base_btn(
                    if pinned { "取消置顶" } else { "置顶" },
                    if pinned {
                        BtnVariant::Active
                    } else {
                        BtnVariant::Default
                    },
                )
                .on_mouse_down(gpui::MouseButton::Left, cx.listener(move |this, _: &gpui::MouseDownEvent, _, cx| {
                    let mut new_pinned = false;
                    if let Some(c) = this.cfg.cards.iter_mut().find(|c| c.id == id) {
                        c.pinned = !c.pinned;
                        new_pinned = c.pinned;
                    }
                    if let Some(pid) = this.procs.pid_of(id) {
                        window_state::set_topmost(pid, new_pinned);
                    }
                    this.log(
                        LogLevel::Info,
                        if new_pinned {
                            "已置顶（always-on-top）".into()
                        } else {
                            "已取消置顶".into()
                        },
                    );
                    this.mark_dirty();
                    cx.notify();
                })),
            )
            .child(if running {
                base_btn("■ 停止", BtnVariant::Danger).on_mouse_down(gpui::MouseButton::Left, cx.listener(
                    move |this, _: &gpui::MouseDownEvent, _, cx| {
                        this.stop_card(id);
                        cx.notify();
                    },
                ))
            } else {
                base_btn("▶ 启动", BtnVariant::Primary).on_mouse_down(gpui::MouseButton::Left, cx.listener(
                    move |this, _: &gpui::MouseDownEvent, _, cx| {
                        this.start_card(id);
                        cx.notify();
                    },
                ))
            })
            .child(base_btn("重启", BtnVariant::Default).on_mouse_down(gpui::MouseButton::Left, cx.listener(
                move |this, _: &gpui::MouseDownEvent, _, cx| {
                    this.restart_card(id);
                    cx.notify();
                },
            )))
            .child(div().w(px(1.)).h(px(20.)).bg(rgb(BORDER_SOFT)))
            .child(
                base_btn("复制参数新建", BtnVariant::Ghost).on_mouse_down(gpui::MouseButton::Left, cx.listener(
                    move |this, _: &gpui::MouseDownEvent, _, cx| {
                        if let Some(mut copy) =
                            this.cfg.cards.iter().find(|c| c.id == id).cloned()
                        {
                            copy.kind = CardKind::Virtual;
                            if copy.app_name.is_none() {
                                copy.title = format!("{} 副本", copy.title);
                            }
                            copy.x += 40;
                            copy.y += 40;
                            this.add_card(copy, true);
                        }
                        cx.notify();
                    },
                )),
            )
            .child(div().flex_1())
            .child(base_btn("删除", BtnVariant::Ghost).on_mouse_down(gpui::MouseButton::Left, cx.listener(
                move |this, _: &gpui::MouseDownEvent, _, cx| {
                    this.procs.stop(id);
                    this.cfg.cards.retain(|c| c.id != id);
                    this.log(LogLevel::Warn, "窗口卡片已删除".into());
                    this.mark_dirty();
                    cx.notify();
                },
            )));
        div()
            .rounded_md()
            .border_1()
            .border_color(rgb(if running { BORDER } else { BORDER_SOFT }))
            .bg(rgb(PANEL))
            .opacity(if running { 1.0 } else { 0.9 })
            .child(
                div()
                    .flex()
                    .items_start()
                    .gap_2()
                    .px_3()
                    .pt_2()
                    .child(icon)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(header)
                            .child(
                                div()
                                    .mt_0()
                                    .truncate()
                                    .text_size(px(11.))
                                    .text_color(rgb(MUTED))
                                    .child(subline),
                            ),
                    ),
            )
            .child(
                div()
                    .px_3()
                    .pt_2()
                    .pb_2()
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap_3()
                            .child(stat("弹出位置 x / y", format!("{} , {}", card.x, card.y)))
                            .child(stat("窗口 w × h", format!("{} × {}", card.w, card.h)))
                            .child(stat(
                                "分辨率 / DPI",
                                format!("{}×{} / {}", p.res_w, p.res_h, p.dpi),
                            ))
                            .child(stat(
                                "帧率 / 码率",
                                format!("{}fps · {}M · {}", p.fps, p.bitrate_mbps, p.codec),
                            ))
                            .child(stat("编码器占用", self.encoder_status_text(card))),
                    )
                    .child(
                        div()
                            .mt_2()
                            .rounded_md()
                            .bg(rgb(INSET))
                            .px_2()
                            .py_1()
                            .truncate()
                            .text_size(px(10.5))
                            .text_color(rgb(MUTED))
                            .child(format!(
                                "$ {}",
                                scrcpy::command_preview(card, self.procs.version)
                            )),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap_2()
                            .mt_2()
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .text_color(rgb(MUTED))
                                    .child("窗口音量"),
                            )
                            .child(self.card_slider(cx, card.id, card.volume))
                            .child(
                                div()
                                    .w(px(28.))
                                    .text_size(px(12.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(format!("{}", card.volume)),
                            )
                            .when(self.cfg.volume_locked, |d| {
                                d.child(badge(
                                    "🔒 已锁定 · 跟随全局".into(),
                                    ACCENT_DIM,
                                    0xbcd8ff,
                                ))
                            }),
                    ),
            )
            .child(actions)
    }

    // ---------- right column: params ----------
    /// Right column per the user's HTML: 默认参数 summary + command
    /// preview + 修改默认参数; the full editor expands in place.
    fn render_params(&mut self, cx: &mut Context<Self>) -> gpui::Stateful<Div> {
        if self.params_expanded {
            return self.render_params_editor(cx);
        }
        let p = self.cfg.params.clone();
        let serial = self.designated_serial().unwrap_or_else(|| "—".into());
        let preview = scrcpy::params_preview(
            &serial,
            &p,
            self.selected_app.as_deref(),
            self.procs.version,
        );
        let chip = |label: String| {
            div()
                .px_2()
                .py_1()
                .rounded_full()
                .border_1()
                .border_color(rgb(BORDER_SOFT))
                .bg(rgb(PANEL3))
                .text_size(px(11.5))
                .text_color(rgb(MUTED))
                .whitespace_nowrap()
                .child(label)
        };
        let used = self
            .designated_serial()
            .map(|serial| self.encoder_used(&serial, 0))
            .unwrap_or(0);
        div()
            .w(px(284.))
            .flex_shrink_0()
            .h_full()
            .id("right-scroll")
            .overflow_y_scroll()
            .border_l_1()
            .border_color(rgb(BORDER))
            .bg(rgb(PANEL))
            .child(section_title("默认参数"))
            .child(
                div()
                    .px_3()
                    .pb_3()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap_1()
                            .child(chip(format!("{}×{} / {}dpi", p.res_w, p.res_h, p.dpi)))
                            .child(chip(format!("{}fps · {}M", p.fps, p.bitrate_mbps)))
                            .child(chip(p.codec.clone()))
                            .child(chip(if p.audio {
                                format!("{} {}K", p.audio_codec, p.audio_bitrate_kbps)
                            } else {
                                "无音频".into()
                            }))
                            .child(chip(if p.borderless {
                                "无边框窗口".into()
                            } else {
                                "有边框窗口".into()
                            }))
                            .child(chip("窗口高 = 屏幕高".into())),
                    )
                    .child(
                        div()
                            .rounded(px(8.))
                            .border_1()
                            .border_color(rgb(BORDER_SOFT))
                            .bg(rgb(INSET))
                            .px_2()
                            .py_2()
                            .overflow_hidden()
                            .text_size(px(10.5))
                            .text_color(rgb(0xa9c6ea))
                            .line_clamp(5)
                            .child(preview),
                    )
                    .child(
                        base_btn("修改默认参数", BtnVariant::Primary)
                            .w_full()
                            .min_h(px(36.))
                            .py_2()
                            .text_size(px(13.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .on_mouse_down(gpui::MouseButton::Left, cx.listener(|this, _: &gpui::MouseDownEvent, _, cx| {
                                this.params_expanded = true;
                                cx.notify();
                            })),
                    )
                    .child(
                        div()
                            .rounded(px(8.))
                            .border_1()
                            .border_color(rgb(BORDER_SOFT))
                            .bg(rgb(PANEL3))
                            .px_3()
                            .py_2()
                            .child(
                                div()
                                    .text_size(px(11.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(MUTED))
                                    .child("编码器保底"),
                            )
                            .child(self.stat_row(
                                "占用",
                                format!("{used} / {} 路", self.encoder_limit()),
                            ))
                            .child(
                                div()
                                    .mt_1()
                                    .text_size(px(11.))
                                    .text_color(rgb(FAINT))
                                    .child("两路视频各自正常播放为底线；超限排队，不抢占已运行窗口。"),
                            ),
                    )
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(rgb(FAINT))
                            .child("双击 App 或点「新虚拟屏」按默认参数启动；窗口管理在底部「投屏窗口」标签。"),
                    ),
            )
    }

    fn render_params_editor(&mut self, cx: &mut Context<Self>) -> gpui::Stateful<Div> {
        let p = self.cfg.params.clone();
        // Portrait presets; default 1080x1920/320 (window height =
        // screen height).
        let presets: [(&str, u32, u32, u32, u32, u32); 3] = [
            ("竖屏1080", 1080, 1920, 320, 60, 8),
            ("竖屏720", 720, 1280, 240, 60, 4),
            ("竖屏2K", 1440, 2560, 320, 60, 16),
        ];
        let mut preset_row = div().flex().gap_1();
        for (name, w, h, dpi, fps, bitrate) in presets {
            let active = p.res_w == w && p.res_h == h && p.dpi == dpi;
            preset_row = preset_row.child(
                div()
                    .px_2()
                    .py_0()
                    .rounded_md()
                    .border_1()
                    .border_color(rgb(if active { ACCENT } else { BORDER }))
                    .bg(rgb(if active { ACCENT_DIM } else { PANEL2 }))
                    .text_size(px(11.5))
                    .font_weight(if active {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::NORMAL
                    })
                    .text_color(rgb(if active { 0xbcd8ff } else { MUTED }))
                    .cursor_pointer()
                    .on_mouse_down(gpui::MouseButton::Left, cx.listener(move |this, _: &gpui::MouseDownEvent, _, cx| {
                        this.cfg.params.res_w = w;
                        this.cfg.params.res_h = h;
                        this.cfg.params.dpi = dpi;
                        this.cfg.params.fps = fps;
                        this.cfg.params.bitrate_mbps = bitrate;
                        this.res_w_text = w.to_string();
                        this.res_h_text = h.to_string();
                        this.log(
                            LogLevel::Info,
                            format!("已应用预设 {name}：{w}×{h} / {dpi}dpi / {fps}fps / {bitrate}M"),
                        );
                        this.mark_dirty();
                        cx.notify();
                    }))
                    .child(name),
            );
        }
        let codec_btn = |cx: &mut Context<Self>, codec: &'static str| {
            let active = p.codec == codec;
            div()
                .flex_1()
                .flex()
                .justify_center()
                .py_1()
                .rounded_md()
                .bg(rgb(if active { 0x2b303a } else { INSET }))
                .text_size(px(12.))
                .font_weight(if active {
                    FontWeight::SEMIBOLD
                } else {
                    FontWeight::NORMAL
                })
                .text_color(rgb(if active { 0xffffff } else { MUTED }))
                .cursor_pointer()
                .on_mouse_down(gpui::MouseButton::Left, cx.listener(move |this, _: &gpui::MouseDownEvent, _, cx| {
                    this.cfg.params.codec = codec.to_string();
                    this.mark_dirty();
                    cx.notify();
                }))
                .child(codec)
        };
        let serial = self.designated_serial().unwrap_or_else(|| "—".into());
        let preview = scrcpy::params_preview(
            &serial,
            &p,
            self.selected_app.as_deref(),
            self.procs.version,
        );
        let res_w_text = self.res_w_text.clone();
        let res_h_text = self.res_h_text.clone();
        let title_text = p.title.clone();
        div()
            .w(px(284.))
            .flex_shrink_0()
            .h_full()
            .id("right-scroll")
            .overflow_y_scroll()
            .border_l_1()
            .border_color(rgb(BORDER))
            .bg(rgb(PANEL))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .pr_3()
                    .child(section_title("修改默认参数"))
                    .child(preset_row)
                    .child(
                        base_btn("收起", BtnVariant::Ghost).on_mouse_down(gpui::MouseButton::Left, cx.listener(|this, _: &gpui::MouseDownEvent, _, cx| {
                            this.params_expanded = false;
                            cx.notify();
                        })),
                    ),
            )
            .child(
                div()
                    .px_3()
                    .pb_3()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
                            .rounded_md()
                            .border_1()
                            .border_color(rgb(PURPLE_BORDER))
                            .bg(rgb(PURPLE_BG))
                            .px_1()
                            .py_1()
                            .child(
                                div()
                                    .px_1()
                                    .pt_1()
                                    .text_size(px(11.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(PURPLE))
                                    .child("弹出窗口（Windows）"),
                            )
                            .child(self.toggle(
                                cx,
                                "无边框窗口",
                                Some("--window-borderless".into()),
                                p.borderless,
                                |this, v| {
                                    this.cfg.params.borderless = v;
                                    this.log(
                                        LogLevel::Info,
                                        if v {
                                            "无边框窗口已开启：new-display 以无边框窗口弹出".into()
                                        } else {
                                            "无边框窗口已关闭：弹出窗口带 Windows 标题栏".into()
                                        },
                                    );
                                },
                            ))
                            .child(self.toggle(
                                cx,
                                "悬浮工具条",
                                Some("鼠标移入才显示（卡片操作代替）".into()),
                                p.floating_toolbar,
                                |this, v| this.cfg.params.floating_toolbar = v,
                            ))
                            .child(self.toggle(
                                cx,
                                "记住弹出位置",
                                Some("保存窗口 x / y".into()),
                                p.remember_pos,
                                |this, v| this.cfg.params.remember_pos = v,
                            )),
                    )
                    .child(
                        div()
                            .flex()
                            .items_end()
                            .gap_1()
                            .child(
                                div()
                                    .flex_1()
                                    .child(field_label("分辨率 · 宽"))
                                    .child(self.text_input(
                                        cx,
                                        Field::ResW,
                                        &res_w_text,
                                        "1920",
                                        true,
                                    )),
                            )
                            .child(
                                div()
                                    .pb_1()
                                    .text_color(rgb(FAINT))
                                    .child("×"),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .child(field_label("高"))
                                    .child(self.text_input(
                                        cx,
                                        Field::ResH,
                                        &res_h_text,
                                        "1080",
                                        true,
                                    )),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .gap_2()
                            .child(
                                div()
                                    .flex_1()
                                    .child(field_label("DPI"))
                                    .child(self.cycle_select(
                                        cx,
                                        p.dpi.to_string(),
                                        |this| {
                                            const OPTS: [u32; 9] =
                                                [120, 160, 200, 240, 280, 320, 360, 420, 480];
                                            let pos = OPTS
                                                .iter()
                                                .position(|v| *v == this.cfg.params.dpi)
                                                .unwrap_or(3);
                                            this.cfg.params.dpi = OPTS[(pos + 1) % OPTS.len()];
                                        },
                                    )),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .child(field_label("帧率 fps"))
                                    .child(self.cycle_select(
                                        cx,
                                        p.fps.to_string(),
                                        |this| {
                                            const OPTS: [u32; 6] = [15, 24, 30, 60, 90, 120];
                                            let pos = OPTS
                                                .iter()
                                                .position(|v| *v == this.cfg.params.fps)
                                                .unwrap_or(3);
                                            this.cfg.params.fps = OPTS[(pos + 1) % OPTS.len()];
                                        },
                                    )),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .child(field_label("码率 Mbps"))
                                    .child(self.cycle_select(
                                        cx,
                                        format!("{}M", p.bitrate_mbps),
                                        |this| {
                                            const OPTS: [u32; 9] =
                                                [1, 2, 4, 6, 8, 12, 16, 24, 40];
                                            let pos = OPTS
                                                .iter()
                                                .position(|v| {
                                                    *v == this.cfg.params.bitrate_mbps
                                                })
                                                .unwrap_or(4);
                                            this.cfg.params.bitrate_mbps =
                                                OPTS[(pos + 1) % OPTS.len()];
                                        },
                                    )),
                            ),
                    )
                    .child(
                        div()
                            .child(field_label("视频编码 --video-codec"))
                            .child(
                                div()
                                    .flex()
                                    .rounded_md()
                                    .border_1()
                                    .border_color(rgb(BORDER))
                                    .bg(rgb(INSET))
                                    .p(px(3.))
                                    .child(codec_btn(cx, "h264"))
                                    .child(codec_btn(cx, "h265"))
                                    .child(codec_btn(cx, "av1")),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_end()
                            .gap_2()
                            .child(
                                div().flex_1().child(self.toggle(
                                    cx,
                                    "音频转发",
                                    Some(
                                        if p.audio {
                                            "--audio-codec".into()
                                        } else {
                                            "--no-audio".into()
                                        },
                                    ),
                                    p.audio,
                                    |this, v| this.cfg.params.audio = v,
                                )),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .child(field_label("音频编码"))
                                    .child(self.cycle_select(
                                        cx,
                                        p.audio_codec.clone(),
                                        |this| {
                                            const OPTS: [&str; 4] =
                                                ["opus", "aac", "flac", "raw"];
                                            let pos = OPTS
                                                .iter()
                                                .position(|v| {
                                                    *v == this.cfg.params.audio_codec
                                                })
                                                .unwrap_or(0);
                                            this.cfg.params.audio_codec =
                                                OPTS[(pos + 1) % OPTS.len()].to_string();
                                        },
                                    )),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_end()
                            .gap_2()
                            .child(
                                div()
                                    .flex_1()
                                    .child(field_label("音频码率 kbps"))
                                    .child(self.cycle_select(
                                        cx,
                                        format!("{}K", p.audio_bitrate_kbps),
                                        |this| {
                                            const OPTS: [u32; 6] =
                                                [32, 64, 96, 128, 192, 256];
                                            let pos = OPTS
                                                .iter()
                                                .position(|v| {
                                                    *v == this.cfg.params.audio_bitrate_kbps
                                                })
                                                .unwrap_or(3);
                                            this.cfg.params.audio_bitrate_kbps =
                                                OPTS[(pos + 1) % OPTS.len()];
                                        },
                                    )),
                            )
                            .child(div().flex_1()),
                    )
                    .child(
                        div()
                            .child(field_label("窗口标题 --window-title"))
                            .child(self.text_input(cx, Field::Title, &title_text, "虚拟屏", false)),
                    )
                    .child(
                        div()
                            .rounded_md()
                            .border_1()
                            .border_color(rgb(BORDER_SOFT))
                            .bg(rgb(PANEL3))
                            .px_1()
                            .py_1()
                            .child(self.toggle(
                                cx,
                                "保持唤醒",
                                Some("--stay-awake".into()),
                                p.stay_awake,
                                |this, v| this.cfg.params.stay_awake = v,
                            ))
                            .child(self.toggle(
                                cx,
                                "息屏投屏",
                                Some("--turn-screen-off".into()),
                                p.turn_screen_off,
                                |this, v| this.cfg.params.turn_screen_off = v,
                            ))
                            .child(self.toggle(
                                cx,
                                "全屏启动",
                                Some("--fullscreen".into()),
                                p.fullscreen,
                                |this, v| this.cfg.params.fullscreen = v,
                            ))
                            .child(self.toggle(
                                cx,
                                "窗口置顶",
                                Some("--always-on-top".into()),
                                p.always_on_top,
                                |this, v| this.cfg.params.always_on_top = v,
                            ))
                            .child(self.toggle(
                                cx,
                                "只看不控",
                                Some("--no-control".into()),
                                p.no_control,
                                |this, v| this.cfg.params.no_control = v,
                            )),
                    )
                    .child(
                        div()
                            .child(field_label("启动命令预览（含已选 App）"))
                            .child(
                                div()
                                    .rounded_md()
                                    .border_1()
                                    .border_color(rgb(BORDER_SOFT))
                                    .bg(rgb(INSET))
                                    .px_2()
                                    .py_1()
                                    .overflow_hidden()
                                    .text_size(px(10.5))
                                    .text_color(rgb(0xa9c6ea))
                                    .line_clamp(4)
                                    .child(preview),
                            ),
                    )
                    .child(
                        base_btn("▶ 用此参数启动", BtnVariant::Primary)
                            .w_full()
                            .py_2()
                            .text_size(px(13.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .on_mouse_down(gpui::MouseButton::Left, cx.listener(|this, _: &gpui::MouseDownEvent, _, cx| {
                                let p = this.cfg.params.clone();
                                this.new_virtual(p, "右侧参数");
                                cx.notify();
                            })),
                    ),
            )
    }

    // ---------- footer: upward-folding tab drawer + status ----------
    // Tabs （日志 / 投屏窗口 / 会话） sit above the status bar; clicking
    // a tab expands the drawer upward to 1/3 of the window height,
    // clicking the active tab folds it away.
    fn render_footer(&mut self, cx: &mut Context<Self>) -> Div {
        let drawer_h = (self.cfg.main_h / 3.0).clamp(220.0, 560.0);
        let mut footer = div()
            .flex_shrink_0()
            .border_t_1()
            .border_color(rgb(BORDER))
            .bg(rgb(TITLEBAR));
        if self.log_expanded {
            let content = match self.log_tab {
                LogTab::Log => self.render_log_tab(cx),
                LogTab::Windows => div()
                    .h_full()
                    .id("windows-scroll")
                    .overflow_y_scroll()
                    .bg(rgb(BG))
                    .child(self.render_cards(cx)),
                LogTab::Session => self.render_session_tab(cx),
            };
            footer = footer.child(
                div()
                    .h(px(drawer_h))
                    .border_b_1()
                    .border_color(rgb(BORDER_SOFT))
                    .child(content),
            );
        }
        let tab = |cx: &mut Context<Self>, kind: LogTab, label: String| {
            let active = self.log_expanded && self.log_tab == kind;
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
                .on_mouse_down(gpui::MouseButton::Left, cx.listener(move |this, _: &gpui::MouseDownEvent, _, cx| {
                    if this.log_expanded && this.log_tab == kind {
                        this.log_expanded = false;
                    } else {
                        this.log_tab = kind;
                        this.log_expanded = true;
                    }
                    cx.notify();
                }))
                .child(label)
                .child(if active { "▾" } else { "▴" })
        };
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
                        .items_end()
                        .gap_1()
                        .child(tab(cx, LogTab::Log, format!("日志 ({})", self.logs.len())))
                        .child(tab(
                            cx,
                            LogTab::Windows,
                            format!(
                                "投屏窗口 ({}/{})",
                                self.running_count(),
                                self.cfg.cards.len()
                            ),
                        ))
                        .child(tab(cx, LogTab::Session, "会话".into())),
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
                            "全局音量 {}{}",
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
                .when(self.log_tab == LogTab::Log && self.log_expanded, |d| {
                    d.child(base_btn("清空日志", BtnVariant::Ghost).on_mouse_down(gpui::MouseButton::Left, cx.listener(
                        |this, _: &gpui::MouseDownEvent, _, cx| {
                            this.logs.clear();
                            cx.notify();
                        },
                    )))
                }),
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

    fn render_session_tab(&mut self, cx: &mut Context<Self>) -> gpui::Stateful<Div> {
        let used = self
            .designated_serial()
            .map(|serial| self.encoder_used(&serial, 0))
            .unwrap_or(0);
        div()
            .h_full()
            .id("session-scroll")
            .overflow_y_scroll()
            .bg(rgb(PANEL))
            .px_4()
            .py_3()
            .flex()
            .flex_wrap()
            .gap_3()
            .child(
                div()
                    .w(px(300.))
                    .rounded(px(10.))
                    .border_1()
                    .border_color(rgb(BORDER_SOFT))
                    .bg(rgb(PANEL3))
                    .px_3()
                    .py_3()
                    .child(
                        div()
                            .text_size(px(12.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(MUTED))
                            .child("当前会话"),
                    )
                    .child(self.stat_row(
                        "运行窗口",
                        format!("{} / {}", self.running_count(), self.cfg.cards.len()),
                    ))
                    .child(self.stat_row(
                        "虚拟屏",
                        format!(
                            "{} 个",
                            self.cfg
                                .cards
                                .iter()
                                .filter(|c| c.kind == CardKind::Virtual)
                                .count()
                        ),
                    ))
                    .child(self.stat_row(
                        "编码器占用",
                        format!("{used} / {} 路（保底两路）", self.encoder_limit()),
                    ))
                    .child(self.stat_row(
                        "运行中 App",
                        format!(
                            "{} 个",
                            self.apps
                                .iter()
                                .filter(|a| self.app_is_running(&a.package))
                                .count()
                        ),
                    ))
                    .child(self.stat_row(
                        "音量",
                        format!(
                            "{}{}",
                            self.cfg.global_volume,
                            if self.cfg.volume_locked { "（锁定）" } else { "" }
                        ),
                    )),
            )
            .child(
                div()
                    .w(px(300.))
                    .rounded(px(10.))
                    .border_1()
                    .border_color(rgb(BORDER_SOFT))
                    .bg(rgb(PANEL3))
                    .px_3()
                    .py_3()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
                            .text_size(px(12.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(MUTED))
                            .child("会话操作"),
                    )
                    .child(
                        base_btn("⟲ 一键恢复上次会话", BtnVariant::Default)
                            .w_full()
                            .min_h(px(34.))
                            .on_mouse_down(gpui::MouseButton::Left, cx.listener(|this, _: &gpui::MouseDownEvent, _, cx| {
                                this.restore_session();
                                cx.notify();
                            })),
                    )
                    .child(
                        div()
                            .text_size(px(11.5))
                            .text_color(rgb(FAINT))
                            .child("恢复窗口卡片与位置，不自动投屏；点「投屏窗口」标签逐个启动。"),
                    ),
            )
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
                    .child(self.render_params(cx)),
            )
            .child(self.render_footer(cx))
    }
}

