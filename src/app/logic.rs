//! AppView behaviour: device/app actions, encoder lock, pin
//! guard, tick/event handling, keyboard. Drawing lives in
//! `render`/`controls`; pure view-model computation in
//! `view_model`.

use super::*;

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
        // Seed last-closed positions from cards persisted by
        // older versions (position used to live only on cards).
        for card in &cfg.cards {
            if card.w >= 120 && card.h >= 120 && card.x > -10_000 && card.y > -10_000 {
                let key = Self::position_key(card);
                if !cfg.last_window_positions.iter().any(|p| p.key == key) {
                    cfg.last_window_positions.push(LastWindowPosition {
                        key,
                        x: card.x,
                        y: card.y,
                        w: card.w,
                        h: card.h,
                        maximized: card.maximized,
                    });
                }
            }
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
        // Volume worker thread: coalesce bursts (slider drags)
        // for 60ms, keep only the latest value per device, then
        // set the phone media volume via adb off the UI thread.
        let (vol_tx, vol_rx) = channel::<(String, u8)>();
        let vol_log_tx = tx.clone();
        let vol_adb_exe = runtime.adb.clone();
        std::thread::spawn(move || {
            let adb = Adb::new(vol_adb_exe);
            while let Ok(first) = vol_rx.recv() {
                let mut latest: HashMap<String, u8> = HashMap::new();
                latest.insert(first.0, first.1);
                let deadline = std::time::Instant::now() + Duration::from_millis(60);
                loop {
                    let remain = deadline.saturating_duration_since(std::time::Instant::now());
                    if remain.is_zero() { break; }
                    match vol_rx.recv_timeout(remain) {
                        Ok((serial, vol)) => { latest.insert(serial, vol); }
                        Err(_) => break,
                    }
                }
                for (serial, vol) in latest {
                    match volume::set_phone_volume(&adb, &serial, vol) {
                        Ok(msg) => { let _ = vol_log_tx.send(UiEvent::VolumeLog(msg)); }
                        Err(e) => { let _ = vol_log_tx.send(UiEvent::VolumeLog(e)); }
                    }
                }
            }
        });
        let (proc_log_tx, proc_log_rx) = channel();
        let mut view = Self {
            cfg,
            runtime,
            procs,
            device: DeviceState::default(),
            app_list: AppListState::default(),
            pin: PinState::default(),
            ui: UiState {
                logs: Vec::new(),
                status: "就绪".into(),
                focus: cx.focus_handle(),
                focused_field: None,
                log_expanded: false,
                params_draft: None,
                shell_cmd: String::new(),
                shell_output: Vec::new(),
                shell_expanded: false,
                last_vol_msg: String::new(),
                config_path_logged: None,
            },
            tx,
            rx,
            proc_log_tx,
            proc_log_rx,
            tick_count: 0,
            scrcpy_version_label,
            adb_version_label,
            dirty_config: false,
            vol_tx,
            helpers: helper::HelperManager::default(),
            sw_encoder_cache: HashMap::new(),
            sw_lookup_pending: HashSet::new(),
            tick_warn_at: None,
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
        // Remember last-closed positions: sample every running
        // window's final rectangle BEFORE killing it, then save.
        self.capture_all_positions();
        self.helpers.stop_all();
        self.procs.kill_all();
        scrcpy::kill_adb_server(&self.runtime.adb);
        self.save_config();
        // Single-file constraint: remove the temp runtime extraction.
        self.runtime.cleanup();
    }

    pub(super) fn log(&mut self, level: LogLevel, text: String) {
        self.ui.logs.push(LogLine {
            time: now_hms(),
            level,
            text,
        });
        if self.ui.logs.len() > 121 {
            let excess = self.ui.logs.len() - 121;
            self.ui.logs.drain(..excess);
        }
    }

    pub(super) fn save_config(&mut self) {
        match config::save(&self.cfg) {
            Ok(path) => {
                // Log the actual location once (and again if it
                // changes, e.g. exe dir became unwritable).
                if self.ui.config_path_logged.as_deref() != Some(path.as_path()) {
                    self.log(
                        LogLevel::Info,
                        format!("配置保存到 {}", path.display()),
                    );
                    self.ui.config_path_logged = Some(path);
                }
            }
            Err(e) => {
                self.log(LogLevel::Err, format!("保存配置失败：{e}"));
            }
        }
        self.dirty_config = false;
    }

    pub(super) fn mark_dirty(&mut self) {
        self.dirty_config = true;
    }

    // ---------- last-closed window position ----------
    /// Position-memory key for a card: main mirror per device,
    /// virtual display per device+app. Stored outside `cards`
    /// because 终止 removes the card and every virtual launch
    /// creates a fresh one (the old card-only memory was lost
    /// exactly at close time).
    pub(super) fn position_key(card: &WindowCard) -> String {
        match card.kind {
            CardKind::Main => format!("main:{}", card.serial),
            CardKind::Virtual => format!(
                "virtual:{}:{}",
                card.serial,
                card.package.as_deref().unwrap_or(&card.title)
            ),
        }
    }

    /// A rect worth remembering: minimized windows report
    /// (-32000,-32000) with a tiny size; never overwrite the last
    /// normal rectangle with that.
    fn rect_is_normal(rect: &window_state::WindowRect) -> bool {
        rect.w >= 120 && rect.h >= 120 && rect.x > -10_000 && rect.y > -10_000
    }

    /// Record a card's current desktop rectangle as its
    /// last-closed position (card + persistent table). Only a
    /// running process is sampled, matched by PID: sampling a
    /// stopped card by title could steal another window's rect.
    /// Returns true when something changed.
    pub(super) fn capture_card_position(&mut self, card_id: u64) -> bool {
        let Some(pid) = self.procs.pid_of(card_id) else {
            return false;
        };
        let Some(card) = self.cfg.cards.iter().find(|c| c.id == card_id).cloned() else {
            return false;
        };
        let Some(rect) = window_state::rect_for_pid_or_title(Some(pid), &card.title) else {
            return false;
        };
        if !Self::rect_is_normal(&rect) {
            return false;
        }
        self.record_position(&card, rect)
    }

    fn record_position(&mut self, card: &WindowCard, rect: window_state::WindowRect) -> bool {
        let key = Self::position_key(card);
        let mut changed = false;
        if let Some(slot) = self.cfg.cards.iter_mut().find(|c| c.id == card.id) {
            if (slot.x, slot.y, slot.w, slot.h, slot.maximized)
                != (rect.x, rect.y, rect.w, rect.h, rect.maximized)
            {
                slot.x = rect.x;
                slot.y = rect.y;
                slot.w = rect.w;
                slot.h = rect.h;
                slot.maximized = rect.maximized;
                changed = true;
            }
        }
        if config::upsert_position(
            &mut self.cfg.last_window_positions,
            &key,
            rect.x,
            rect.y,
            rect.w,
            rect.h,
            rect.maximized,
        ) {
            changed = true;
        }
        if changed {
            self.dirty_config = true;
        }
        changed
    }

    /// Capture every running window's final rectangle. Called
    /// before kill_all on exit so the last-closed position is
    /// what gets persisted, not the last 500ms tick sample.
    pub(super) fn capture_all_positions(&mut self) {
        // One desktop snapshot for all cards (was one full
        // EnumWindows per card every 500ms tick).
        let ids = self.procs.running_ids();
        let pids: Vec<u32> = ids.iter().filter_map(|id| self.procs.pid_of(*id)).collect();
        let rects = window_state::rects_for_pids(&pids);
        for id in ids {
            if let Some(rect) = self.procs.pid_of(id).and_then(|pid| rects.get(&pid)) {
                if Self::rect_is_normal(rect) {
                    if let Some(card) =
                        self.cfg.cards.iter().find(|c| c.id == id).cloned()
                    {
                        self.record_position(&card, *rect);
                    }
                }
            }
        }
    }

    /// Apply the remembered last-closed rectangle to a card
    /// about to launch (no-op when nothing was remembered or
    /// position memory is off in its params).
    pub(super) fn apply_last_position(&mut self, card_id: u64) {
        let Some(card) = self.cfg.cards.iter().find(|c| c.id == card_id).cloned() else {
            return;
        };
        if !card.params.remember_pos {
            return;
        }
        let key = Self::position_key(&card);
        let Some(pos) = self
            .cfg
            .last_window_positions
            .iter()
            .find(|p| p.key == key)
            .cloned()
        else {
            return;
        };
        if pos.w < 120 || pos.h < 120 {
            return;
        }
        if let Some(slot) = self.cfg.cards.iter_mut().find(|c| c.id == card_id) {
            slot.x = pos.x;
            slot.y = pos.y;
            slot.w = pos.w;
            slot.h = pos.h;
            slot.maximized = pos.maximized;
        }
    }

    pub(super) fn designated_serial(&self) -> Option<String> {
        if self.device.wifi_connected {
            Some(self.cfg.wifi_addr.clone())
        } else {
            self.cfg.selected_serial.clone()
        }
    }

    pub(super) fn designated_name(&self) -> String {
        if self.device.wifi_connected {
            return self.cfg.wifi_addr.clone();
        }
        match &self.cfg.selected_serial {
            Some(serial) => self.device
                .devices
                .iter()
                .find(|d| &d.serial == serial)
                .map(|d| d.model.clone())
                .unwrap_or_else(|| serial.clone()),
            None => "未指定设备".into(),
        }
    }

    pub(super) fn connected(&self) -> bool {
        self.device.wifi_connected
            || self
                .cfg
                .selected_serial
                .as_ref()
                .map(|s| {
                    self.device.devices
                        .iter()
                        .any(|d| &d.serial == s && d.state.usable())
                })
                .unwrap_or(false)
    }

    pub(super) fn running_count(&self) -> usize {
        self.procs.running_ids().len()
    }

    // ---------- background actions ----------
    pub(super) fn refresh_devices(&mut self) {
        if self.device.refreshing {
            return;
        }
        self.device.refreshing = true;
        let adb = Adb::new(self.runtime.adb.clone());
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(UiEvent::Devices(adb.list_devices()));
        });
    }

    pub(super) fn fetch_apps(&mut self) {
        let Some(serial) = self.designated_serial() else {
            self.log(LogLevel::Warn, "请先在左侧指定一台设备，再获取用户 App。".into());
            self.ui.status = "未指定设备".into();
            return;
        };
        if self.app_list.fetching_apps {
            return;
        }
        self.app_list.fetching_apps = true;
        let adb = Adb::new(self.runtime.adb.clone());
        let scrcpy_exe = self.runtime.scrcpy.clone();
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let result = apps::fetch_user_apps(&adb, &scrcpy_exe, &serial);
            let recent = apps::fetch_recent_order(&adb, &serial);
            let _ = tx.send(UiEvent::Apps(result, serial, recent));
        });
    }

    pub(super) fn wifi_toggle(&mut self) {
        let addr = self.cfg.wifi_addr.trim().to_string();
        if addr.is_empty() {
            self.log(LogLevel::Warn, "请先填写设备地址 IP:端口（默认端口 5555）。".into());
            return;
        }
        let adb = Adb::new(self.runtime.adb.clone());
        let tx = self.tx.clone();
        if self.device.wifi_connected {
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

    pub(super) fn wireless_debug(&mut self) {
        let Some(serial) = self.device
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
    pub(super) fn alloc_card_id(&mut self) -> u64 {
        let id = self.cfg.next_card_id;
        self.cfg.next_card_id += 1;
        id
    }

    /// Encoder sessions currently running on one device. Every running
    /// scrcpy window (main mirror or virtual display) holds one hardware
    /// MediaCodec encoder slot on the phone; those slots are the scarce
    /// resource this lock protects. Default limit is 2, the guaranteed
    /// floor of two virtual displays each playing a video app.
    pub(super) fn encoder_used(&self, serial: &str, exclude_id: u64) -> usize {
        self.cfg
            .cards
            .iter()
            .filter(|c| c.id != exclude_id && c.serial == serial)
            .filter(|c| self.procs.pid_of(c.id).is_some())
            .count()
    }

    pub(super) fn encoder_limit(&self) -> usize {
        (self.cfg.encoder_limit.max(1)) as usize
    }

    /// Safe two-stream combo, applied ONLY to the card that is about to
    /// start (never to an already-running, encoder-locked instance):
    /// height capped (width scaled proportionally), bitrate and fps capped,
    /// so two video apps stay within the phone's codec budget.
    pub(super) fn apply_safe_encoder_params(&mut self, card_id: u64) {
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
    pub(super) fn promote_encoder_queue(&mut self) {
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

    pub(super) fn start_card(&mut self, card_id: u64) {
        self.start_card_inner(card_id, false);
    }

    /// `own_slot` is true only for restarting a card that was already
    /// running: it reuses its own locked encoder slot and its exact
    /// locked params, so a restart can never preempt another instance.
    pub(super) fn start_card_inner(&mut self, card_id: u64, own_slot: bool) {
        let Some(card) = self.cfg.cards.iter().find(|c| c.id == card_id).cloned() else {
            return;
        };
        if self.procs.pid_of(card_id).is_some() {
            return; // already running; its encoder params stay locked
        }
        // Restore the last-closed position for this app / virtual
        // display / main mirror (fresh cards start at a default
        // spot; the remembered rectangle wins).
        self.apply_last_position(card_id);
        let used = self.encoder_used(&card.serial, card_id);
        let limit = self.encoder_limit();
        // Beyond the hardware limit: start immediately on a
        // software encoder instead of queueing (the first `limit`
        // streams keep hardware encoding — the guaranteed floor
        // of two video apps). Queue only when the device has no
        // software encoder for this codec.
        let mut software_encoder: Option<String> = None;
        if !own_slot && used >= limit {
            let key = format!("{}|{}", card.serial, card.params.codec);
            if !self.sw_encoder_cache.contains_key(&key) {
                // --list-encoders is a synchronous scrcpy/adb round
                // trip: never on the UI thread (round 14 freeze).
                // Queue the card, look up in background, retry
                // start when UiEvent::SwEncoderFound arrives.
                if self.sw_lookup_pending.insert(key.clone()) {
                    let exe = self.runtime.scrcpy.clone();
                    let serial = card.serial.clone();
                    let codec = card.params.codec.clone();
                    let tx = self.tx.clone();
                    std::thread::spawn(move || {
                        let found = scrcpy::find_software_encoder(&exe, &serial, &codec);
                        let _ = tx.send(UiEvent::SwEncoderFound(card_id, key, found));
                    });
                }
                if let Some(slot) = self.cfg.cards.iter_mut().find(|c| c.id == card_id) {
                    slot.encoder_queued = true;
                }
                self.log(LogLevel::Info, format!("{} 编码器超限，正在后台查询软件编码器…", card.title));
                self.mark_dirty();
                return;
            }
            software_encoder = self.sw_encoder_cache.get(&key).cloned().flatten();
            if software_encoder.is_none() {
                if let Some(slot) = self.cfg.cards.iter_mut().find(|c| c.id == card_id) {
                    slot.encoder_queued = true;
                }
                self.log(
                    LogLevel::Warn,
                    format!(
                        "编码器已满且无软件编码器可用：设备 {} 已有 {used}/{limit} 路占用，{} 已排队，有空位自动启动，不抢占已运行窗口。",
                        card.serial, card.title
                    ),
                );
                self.ui.status = format!("{} 排队等待编码器（{used}/{limit}）", card.title);
                self.mark_dirty();
                return;
            }
            self.log(
                LogLevel::Info,
                format!(
                    "编码器超限（{used}/{limit} 路硬件占用），{} 改用软件编码器 {} 直接启动，不排队、不抢占已运行窗口。",
                    card.title,
                    software_encoder.as_deref().unwrap_or("")
                ),
            );
        }
        if let Some(slot) = self.cfg.cards.iter_mut().find(|c| c.id == card_id) {
            slot.software_encoder = software_encoder;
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
        // No synchronous dumpsys snapshot here: that adb round
        // trip on the UI thread froze the main window on every
        // virtual launch (round 14). The display id comes from
        // scrcpy stdout; the background identification fallback
        // binds via the app task's own non-zero display.
        let pin_target = card.kind == CardKind::Virtual && card.package.is_some();
        match self.procs.start(&card, self.proc_log_tx.clone()) {
            Ok(pid) => {
                self.log(LogLevel::Ok, format!("{} 已启动，PID {pid}", card.title));
                self.ui.status = format!("{} 运行中", card.title);
                self.apply_volume_to(card_id);
                if pin_target {
                    let package = card.package.clone().unwrap_or_default();
                    let taken: HashSet<u32> =
                        self.pin.pinned_displays.values().copied().collect();
                    self.spawn_display_pin(
                        card_id,
                        card.serial.clone(),
                        package,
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
                        let adb = Adb::new(self.runtime.adb.clone());
                        let serial = card.serial.clone();
                        let pkg = pkg.clone();
                        let tx = self.tx.clone();
                        std::thread::spawn(move || {
                            let _ = tx.send(UiEvent::AppShell(
                                scrcpy::launch_app_monkey(&adb, &serial, &pkg, None),
                            ));
                        });
                    }
                }
            }
            Err(e) => {
                if let Some(hint) = explain_error_zh(&e) {
                    self.log(LogLevel::Err, hint.into());
                }
                self.log(LogLevel::Err, e);
                self.ui.status = format!("{} 启动失败", card.title);
            }
        }
        self.mark_dirty();
    }

    /// Start the on-device lock helper for a bound virtual card.
    /// ALL of it (dex push, allow-list push, guard spawn, lock
    /// spawn) runs on a background thread: round 13 did the
    /// pushes synchronously inside tick, so the first virtual
    /// launch froze the main window for the whole adb round
    /// trip (push + stat verify + allow push). The resident
    /// processes come back via UiEvent::HelperReady for UI
    /// ownership. On failure the dumpsys guard remains fallback.
    pub(super) fn spawn_helper_lock(&mut self, card_id: u64, display_id: u32) {
        if self.helpers.locks.contains_key(&card_id)
            || !self.pin.helper_pending.insert(card_id)
        {
            return;
        }
        let Some(card) = self.cfg.cards.iter().find(|c| c.id == card_id).cloned()
        else {
            self.pin.helper_pending.remove(&card_id);
            return;
        };
        let Some(package) = card.package.clone() else {
            self.pin.helper_pending.remove(&card_id);
            return;
        };
        let serial = card.serial.clone();
        let already_pushed = self.helpers.pushed.contains(&serial);
        let guard_alive = self
            .helpers
            .guards
            .get_mut(&serial)
            .map(|p| p.is_alive())
            .unwrap_or(false);
        // Allow-list = packages currently cast on this device.
        let mut pkgs: Vec<String> = self
            .cfg
            .cards
            .iter()
            .filter(|c| {
                c.serial == serial
                    && c.kind == CardKind::Virtual
                    && self.procs.pid_of(c.id).is_some()
            })
            .filter_map(|c| c.package.clone())
            .collect();
        pkgs.sort();
        pkgs.dedup();
        let allow = pkgs.join(",");
        let allow_stale =
            self.helpers.allow_written.get(&serial) != Some(&allow);
        let adb = Adb::new(self.runtime.adb.clone());
        let adb_exe = self.runtime.adb.clone();
        let tx = self.tx.clone();
        let log_tx = self.proc_log_tx.clone();
        std::thread::spawn(move || {
            let mut logs: Vec<(LogLevel, String)> = Vec::new();
            let mut outcome = HelperOutcome {
                card_id,
                serial: serial.clone(),
                pushed: already_pushed,
                allow_written: None,
                lock: None,
                guard: None,
                logs: Vec::new(),
            };
            if !already_pushed {
                match helper::push_helper(&adb, &serial) {
                    Ok(len) => {
                        outcome.pushed = true;
                        logs.push((LogLevel::Ok, format!(
                            "设备端 helper 已推送到 {serial}（{len} 字节，图标/锁定/主屏守护共用）"
                        )));
                    }
                    Err(e) => {
                        logs.push((LogLevel::Warn, format!(
                            "设备端 helper 推送失败（{e}），虚拟屏锁定改用 PC 端 dumpsys 守护兜底"
                        )));
                        outcome.logs = logs;
                        let _ = tx.send(UiEvent::HelperReady(outcome));
                        return;
                    }
                }
            }
            if allow_stale
                && adb
                    .push_bytes(&serial, helper::ALLOW_REMOTE, allow.as_bytes())
                    .is_ok()
            {
                outcome.allow_written = Some(allow.clone());
            }
            if !guard_alive && !pkgs.is_empty() {
                match helper::spawn_helper(
                    &adb_exe,
                    &serial,
                    &["guard".into(), helper::ALLOW_REMOTE.into()],
                    0,
                    log_tx.clone(),
                ) {
                    Ok(proc) => {
                        outcome.guard = Some(proc);
                        logs.push((LogLevel::Ok, format!(
                            "主屏守护已启动（{serial}，放行投屏 App：{}）",
                            pkgs.join(", ")
                        )));
                    }
                    Err(e) => logs.push((LogLevel::Warn, e)),
                }
            }
            match helper::spawn_helper(
                &adb_exe,
                &serial,
                &["lock".into(), package.clone(), display_id.to_string()],
                card_id,
                log_tx,
            ) {
                Ok(proc) => {
                    outcome.lock = Some(proc);
                    logs.push((LogLevel::Ok, format!(
                        "{package} 设备端锁定已启动（display {display_id}，事件驱动挪回，无黑屏拉回）"
                    )));
                }
                Err(e) => logs.push((LogLevel::Warn, format!(
                    "{e}；虚拟屏锁定改用 PC 端 dumpsys 守护兜底"
                ))),
            }
            outcome.logs = logs;
            let _ = tx.send(UiEvent::HelperReady(outcome));
        });
    }

    /// Background fallback identification (primary path is the
    /// display id in scrcpy stdout): bind the app task's own
    /// non-zero display not owned by another card, pull stray
    /// tasks onto it. One dumpsys per poll, no display-list dump.
    pub(super) fn spawn_display_pin(
        &mut self,
        card_id: u64,
        serial: String,
        package: String,
        taken: HashSet<u32>,
    ) {
        let allow_force_restart = self.cfg.pin_force_restart;
        let adb = Adb::new(self.runtime.adb.clone());
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            // ~150ms polls for up to ~15s: bind as soon as the
            // display exists (tighter binding = less jump window).
            for _attempt in 0..100 {
                std::thread::sleep(Duration::from_millis(150));
                let Some(tasks) = display_pin::fetch_tasks(&adb, &serial) else {
                    continue; // incomplete dump: retry, never guess
                };
                let chosen = tasks
                    .iter()
                    .filter(|t| t.package == package && t.display_id != 0)
                    .map(|t| t.display_id)
                    .find(|id| !taken.contains(id));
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
    pub(super) fn spawn_pin_guard(&mut self) {
        if self.pin.pin_check_in_flight || self.pin.pinned_displays.is_empty() {
            return;
        }
        let now = std::time::Instant::now();
        let targets: Vec<(u64, String, String, u32)> = self.pin
            .pinned_displays
            .iter()
            .filter_map(|(card_id, display_id)| {
                if self.pin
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
                if self.helpers.locks.contains_key(card_id) {
                    return None; // on-device helper is the primary lock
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
        self.pin.pin_check_in_flight = true;
        let allow_force_restart = self.cfg.pin_force_restart;
        let adb = Adb::new(self.runtime.adb.clone());
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            // Group by serial: one dumpsys pair per device.
            let mut serials: Vec<String> = targets.iter().map(|t| t.1.clone()).collect();
            serials.sort();
            serials.dedup();
            for serial in serials {
                // Tasks first: the displays dump is only needed
                // when a jump / vanished display is suspected, so
                // the common still-pinned poll costs one dumpsys,
                // halving detection latency.
                let Some(tasks) = display_pin::fetch_tasks(&adb, &serial) else {
                    // Incomplete dump (adb/permission/truncation):
                    // count as identification failure, never as
                    // "app exited / still pinned".
                    for (card_id, _, package, _) in
                        targets.iter().filter(|t| t.1 == serial)
                    {
                        let _ = tx.send(UiEvent::PinIdentification(
                            *card_id,
                            package.clone(),
                            false,
                        ));
                    }
                    continue;
                };
                let mut display_ids: Option<Option<std::collections::HashSet<u32>>> =
                    None;
                for (card_id, _, package, display_id) in
                    targets.iter().filter(|t| t.1 == serial)
                {
                    let mine: Vec<_> =
                        tasks.iter().filter(|t| &t.package == package).collect();
                    // Report identification outcome every poll: a
                    // package that never appears in dumpsys tasks
                    // (ROM format drift / adb failure / app exited
                    // inside its virtual display) must not fail
                    // silently — the UI warns once after a streak
                    // of consecutive failures (see state.rs).
                    let _ = tx.send(UiEvent::PinIdentification(
                        *card_id,
                        package.clone(),
                        !mine.is_empty(),
                    ));
                    if mine.is_empty() {
                        continue; // nothing identifiable to pin
                    }
                    // Virtual display vanished (scrcpy recreated it
                    // with a new id) and the app now lives on another
                    // non-zero display: rebind instead of pulling
                    // back to a dead display forever. Only trust a
                    // non-empty id list that contains display 0.
                    let occupied: HashSet<u32> = targets
                        .iter()
                        .filter(|t| t.0 != *card_id)
                        .map(|t| t.3)
                        .collect();
                    let stray = display_pin::stray_tasks_excluding(
                        &tasks,
                        package,
                        *display_id,
                        &occupied,
                    );
                    if stray.is_empty() {
                        continue; // still pinned
                    }
                    let display_ids = display_ids.get_or_insert_with(|| {
                        display_pin::list_display_ids(&adb, &serial)
                    });
                    if display_ids
                        .as_ref()
                        .map(|ids| ids.contains(&0) && !ids.contains(display_id))
                        .unwrap_or(false)
                    {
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
                                    "检测到 {package} 跳到 display {}，拉回失败：{e}（冷却退避后重试）",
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

    pub(super) fn stop_card(&mut self, card_id: u64) {
        // Final rectangle before the window disappears; persisted
        // below so 终止/关闭主屏幕 restores to this exact spot.
        self.capture_card_position(card_id);
        self.helpers.stop_lock(card_id);
        self.pin.pinned_displays.remove(&card_id);
        self.pin.pin_cooldown.remove(&card_id);
        self.pin.pin_failures.remove(&card_id);
        self.pin.identification.forget(card_id);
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
                self.ui.status = format!("{title} 已停止");
            }
        }
        if self.dirty_config {
            self.save_config();
        }
    }

    pub(super) fn add_card(&mut self, mut card: WindowCard, autostart: bool) -> u64 {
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
    pub(super) fn portrait_window_size(params: &Params) -> (i32, i32) {
        let screen_h = window_state::screen_height().max(480);
        let w = (screen_h as i64 * params.res_w.max(1) as i64 / params.res_h.max(1) as i64) as i32;
        (w.clamp(240, 1920), screen_h)
    }

    /// 新虚拟屏启动: new virtual display with the default params
    /// (portrait 1080x1920/320), pinned + encoder-gated as before.
    pub(super) fn launch_app_virtual(&mut self, package: &str) {
        let Some(app) = self.app_list.apps.iter().find(|a| a.package == package).cloned() else {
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
    /// recent-use ordering fallback; persisted in config.json.
    pub(super) fn record_recent_launch(&mut self, package: &str) {
        self.cfg.recent_apps.retain(|p| p != package);
        self.cfg.recent_apps.insert(0, package.to_string());
        self.cfg.recent_apps.truncate(100);
        self.mark_dirty();
    }

    /// Toggle an app's pinned state (📌 button at the cell's
    /// top-right corner). Pinned apps sort ahead of running /
    /// recent-use ordering; the list is persisted immediately to
    /// config.json next to the exe.
    pub(super) fn toggle_pinned_app(&mut self, package: &str) {
        if self.cfg.pinned_apps.iter().any(|p| p == package) {
            self.cfg.pinned_apps.retain(|p| p != package);
            self.ui.status = format!("已取消置顶 {package}");
        } else {
            self.cfg.pinned_apps.insert(0, package.to_string());
            self.ui.status = format!("已置顶 {package}");
        }
        self.save_config();
    }

    /// True when the main-screen mirror for the designated device
    /// is running (drives the header button's synced state).
    pub(super) fn main_mirror_running(&self) -> bool {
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
    pub(super) fn launch_main_screen(&mut self) {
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
                self.ui.status = "主屏幕镜像已关闭".into();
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
    pub(super) fn open_params_popup(&mut self) {
        let p = self.cfg.params.clone();
        self.ui.params_draft = Some(ParamsDraft {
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

    pub(super) fn save_params_popup(&mut self) {
        let Some(draft) = self.ui.params_draft.take() else {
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
        self.ui.focused_field = None;
        self.save_config();
        self.log(
            LogLevel::Ok,
            format!(
                "默认参数已保存（config.json）：{}x{}/{}dpi · {}fps · {}M · {} · 音频{} · 无边框{} · 编码器上限 {} 路。后续启动统一使用，已运行窗口参数锁定不变。",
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
        self.ui.status = "默认参数已保存".into();
    }

    /// Left-column device facts refresh (background).
    pub(super) fn refresh_device_info(&mut self) {
        if self.device.fetching_device_info {
            return;
        }
        let Some(serial) = self.designated_serial() else {
            return;
        };
        if !self.connected() {
            return;
        }
        self.device.fetching_device_info = true;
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
    pub(super) fn app_status(&self, package: &str) -> (String, u32, u32, u32) {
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
            let label = match self.pin.pinned_displays.get(&card.id) {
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
        let displays = self.app_list.app_displays.get(package);
        let running = self.app_list.running_packages.contains(package);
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

    pub(super) fn app_is_running(&self, package: &str) -> bool {
        self.app_list.running_packages.contains(package)
            || self.app_list.app_displays.contains_key(package)
            || self.cfg.cards.iter().any(|c| {
                c.package.as_deref() == Some(package)
                    && (self.procs.pid_of(c.id).is_some() || c.encoder_queued)
            })
    }

    /// Async `am force-stop`.
    pub(super) fn spawn_force_stop(&mut self, package: &str) {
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
    pub(super) fn terminate_app(&mut self, package: &str) {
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
        self.app_list.running_packages.remove(package);
        self.app_list.app_displays.remove(package);
        self.spawn_force_stop(package);
        self.ui.status = format!("正在终止 {package}");
        // Cards are gone but last_window_positions retains the
        // final rectangle; persist now, not on a later tick.
        self.save_config();
    }

    /// Task-list double-click on one entry. A card entry stops and
    /// removes just that window; the app is force-stopped only when
    /// no other running/queued card for the same package remains
    /// (a queued card never launched the app, so removing it alone
    /// must not kill an app running elsewhere). An entry without a
    /// card (task started outside this tool) is force-stopped.
    pub(super) fn terminate_task(&mut self, card_id: Option<u64>, package: Option<&str>) {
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
                            self.app_list.running_packages.remove(pkg);
                            self.app_list.app_displays.remove(pkg);
                            self.spawn_force_stop(pkg);
                        }
                    }
                }
                self.ui.status = format!("{title} 已终止并移除");
                self.save_config();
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
    pub(super) fn send_shell_cmd(&mut self) {
        let cmd = self.ui.shell_cmd.trim().to_string();
        if cmd.is_empty() {
            return;
        }
        self.ui.shell_output.push(format!("$ adb shell {cmd}"));
        self.ui.shell_cmd.clear();
        let Some(serial) = self.designated_serial() else {
            self.ui.shell_output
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
    pub(super) fn copy_log_to_clipboard(&mut self, cx: &mut Context<Self>) {
        let text = self.ui
            .logs
            .iter()
            .map(|l| format!("[{}] {}", l.time, l.text))
            .collect::<Vec<_>>()
            .join("\n");
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        self.ui.status = "日志已复制到剪贴板".into();
        self.log(LogLevel::Ok, "日志纯文本已复制到剪贴板（未创建文件）".into());
    }

    // ---------- volume ----------
    pub(super) fn apply_volume_to(&mut self, card_id: u64) {
        // Phone media volume is per-device: every cast window of
        // the device follows it. Enqueue only; the worker
        // coalesces slider bursts off the UI thread.
        let Some(card) = self.cfg.cards.iter().find(|c| c.id == card_id) else {
            return;
        };
        let _ = self
            .vol_tx
            .send((card.serial.clone(), self.cfg.global_volume));
    }

    pub(super) fn on_global_volume(&mut self, v: u8) {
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

    pub(super) fn on_toggle_lock(&mut self) {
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
                "全局音量锁定已关闭（手机媒体音量为设备级，滑杆仍调手机音量）".into(),
            );
        }
        self.mark_dirty();
    }

    pub(super) fn refresh_running_apps(&mut self) {
        if self.app_list.fetching_running || self.app_list.apps.is_empty() {
            return;
        }
        let Some(serial) = self.designated_serial() else {
            return;
        };
        if self.app_list.apps_fetched_for.as_deref() != Some(serial.as_str()) {
            return;
        }
        self.app_list.fetching_running = true;
        let adb = Adb::new(self.runtime.adb.clone());
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let running = display_pin::running_packages(&adb, &serial);
            let tasks = display_pin::fetch_tasks(&adb, &serial)
                .unwrap_or_default()
                .into_iter()
                .map(|t| (t.package, t.display_id))
                .collect();
            let memory = adb.process_memory_kb(&serial);
            let _ = tx.send(UiEvent::RunningApps(running, tasks, memory, serial));
        });
    }

    // ---------- tick ----------
    pub(super) fn tick(&mut self) {
        let tick_started = std::time::Instant::now();
        self.tick_count += 1;
        // Cap per-tick draining: a log-spamming child must not
        // starve rendering; leftovers drain next tick (500ms).
        for _ in 0..200 {
            match self.rx.try_recv() {
                Ok(event) => self.handle_event(event),
                Err(_) => break,
            }
        }
        for _ in 0..200 {
            let Ok((card_id, line)) = self.proc_log_rx.try_recv() else {
                break;
            };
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
            // Virtual display id straight from scrcpy stdout:
            // bind + start the on-device lock without waiting for
            // the dumpsys identification fallback.
            if let Some(display_id) = helper::parse_new_display_id(&line) {
                if self.procs.pid_of(card_id).is_some()
                    && !self.pin.pinned_displays.contains_key(&card_id)
                {
                    self.pin.pinned_displays.insert(card_id, display_id);
                    self.log(
                        LogLevel::Ok,
                        format!("[{title}] 虚拟屏 display {display_id} 已从 scrcpy 输出识别"),
                    );
                    self.spawn_helper_lock(card_id, display_id);
                }
            }
            self.log(level, format!("[{title}] {line}"));
        }
        let exited = self.procs.poll_exited();
        let any_exited = !exited.is_empty();
        for card_id in exited {
            self.helpers.stop_lock(card_id);
            self.pin.pinned_displays.remove(&card_id);
            self.pin.pin_cooldown.remove(&card_id);
            self.pin.pin_failures.remove(&card_id);
            self.pin.identification.forget(card_id);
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
                self.ui.status = format!("{title} 已停止");
            }
        }
        // A window the user closed directly: its final rectangle
        // was sampled on the last tick; persist immediately
        // instead of waiting for the periodic dirty-save, so
        // closing the app right after cannot lose it.
        if any_exited && self.dirty_config {
            self.save_config();
        }
        self.promote_encoder_queue();
        // Window move/size-end events (SetWinEventHook, no
        // global mouse hook): positions below are sampled every
        // tick anyway; the event counter just documents activity.
        let scrcpy_pids: Vec<u32> = self
            .procs
            .running_ids()
            .into_iter()
            .filter_map(|id| self.procs.pid_of(id))
            .collect();
        window_state::update_scrcpy_pids(&scrcpy_pids);
        let _ = window_state::move_event_count();
        // Track running scrcpy window rects every tick (500ms)
        // into the last-closed position table. Stopped cards are
        // not sampled: title matching could steal another
        // window's rectangle and overwrite the remembered spot.
        self.capture_all_positions();
        // Virtual-display pin guard (~every 0.5s tick, background
        // thread; in-flight flag prevents overlapping dumpsys runs,
        // so the effective interval is max(0.5s, dumpsys time)).
        self.spawn_pin_guard();
        // Left-column device facts (~every 15s, or when the
        // designated device changed).
        if self.tick_count % 30 == 0
            || self.device.device_info_for != self.designated_serial()
        {
            self.refresh_device_info();
        }
        // Running-app dots refresh (~every 3s, background thread).
        if self.tick_count % 6 == 0 {
            self.refresh_running_apps();
        }
        // No periodic volume retry: phone media volume applies
        // immediately, no session-appears-late problem.
        if self.dirty_config && self.tick_count % 4 == 0 {
            self.save_config();
        }
        // Watchdog: a tick over 100ms means something synchronous
        // crept back onto the UI thread. Log it (deduped to once
        // per 10s) so freezes are diagnosable from the log alone.
        let elapsed = tick_started.elapsed();
        if elapsed > Duration::from_millis(100) {
            let now = std::time::Instant::now();
            let due = self
                .tick_warn_at
                .map(|at| now.duration_since(at) > Duration::from_secs(10))
                .unwrap_or(true);
            if due {
                self.tick_warn_at = Some(now);
                self.log(
                    LogLevel::Warn,
                    format!(
                        "看门狗：UI tick 耗时 {}ms（阈值 100ms），界面可能短暂卡顿；若频繁出现请复制日志反馈",
                        elapsed.as_millis()
                    ),
                );
            }
        }
    }

    pub(super) fn handle_event(&mut self, event: UiEvent) {
        match event {
            UiEvent::Devices(result) => {
                self.device.refreshing = false;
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
                        self.device.devices = devices;
                        // Auto-designate the first usable USB device.
                        if self.cfg.selected_serial.is_none() {
                            if let Some(d) = self.device
                                .devices
                                .iter()
                                .find(|d| !d.is_wifi && d.state.usable())
                            {
                                self.cfg.selected_serial = Some(d.serial.clone());
                            }
                        }
                        self.ui.status = format!(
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
                    self.device.wifi_connected = false;
                    self.log(LogLevel::Info, format!("已断开 WiFi 连接 {addr}"));
                    self.ui.status = "WiFi 已断开".into();
                    self.refresh_devices();
                }
                Ok(text) => {
                    self.device.wifi_connected = true;
                    self.cfg.wifi_addr = addr.clone();
                    self.app_list.apps_fetched_for = None;
                    self.log(LogLevel::Ok, format!("{text}，已设为指定设备，请重新获取用户 App"));
                    self.ui.status = format!("已通过 WiFi 连接 {addr}");
                    self.mark_dirty();
                    self.refresh_devices();
                }
                Err(e) => {
                    if let Some(hint) = explain_error_zh(&e) {
                        self.log(LogLevel::Err, hint.into());
                    }
                    self.log(LogLevel::Err, e);
                    self.ui.status = "WiFi 连接失败".into();
                }
            },
            UiEvent::Wireless(result) => match result {
                Ok((addr, lines)) => {
                    for line in lines {
                        self.log(LogLevel::Info, line);
                    }
                    self.device.wifi_connected = true;
                    self.cfg.wifi_addr = addr.clone();
                    self.log(
                        LogLevel::Ok,
                        format!("无线调试已开启并连接 {addr}，现在可拔掉 USB 线"),
                    );
                    self.ui.status = format!("无线调试已连接 {addr}");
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
                    self.app_list.recent_order = recent;
                }
                self.app_list.fetching_apps = false;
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
                        self.ui.status = format!("{}：{} 个用户 App", self.designated_name(), apps.len());
                        if self.app_list.selected_app.is_none() {
                            self.app_list.selected_app = apps.first().map(|a| a.package.clone());
                        }
                        self.app_list.apps = apps;
                        self.app_list.apps_fetched_for = Some(serial.clone());
                        // Fill icons from the in-memory cache; extract
                        // the rest in background (APK streamed into
                        // memory, nothing written to disk).
                        for app in self.app_list.apps.iter_mut() {
                            let key = format!("{serial}|{}", app.package);
                            if let Some(icon) = self.app_list.icon_cache.get(&key) {
                                app.icon = Some(icon.clone());
                            }
                        }
                        let missing: Vec<UserApp> = self.app_list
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
                let serial = self.app_list.apps_fetched_for.clone().unwrap_or_default();
                for (package, icon) in done {
                    self.app_list.icon_cache
                        .insert(format!("{serial}|{package}"), icon.clone());
                    if let Some(app) = self.app_list.apps.iter_mut().find(|a| a.package == package) {
                        app.icon = Some(icon);
                    }
                }
            }
            UiEvent::RunningApps(running, tasks, memory, serial) => {
                self.app_list.fetching_running = false;
                if self.designated_serial().as_deref() == Some(serial.as_str()) {
                    self.app_list.running_packages = running;
                    let mut displays: HashMap<String, Vec<u32>> = HashMap::new();
                    for (package, display_id) in tasks {
                        let entry = displays.entry(package).or_default();
                        if !entry.contains(&display_id) {
                            entry.push(display_id);
                        }
                    }
                    self.app_list.app_displays = displays;
                    self.app_list.app_memory_kb = memory;
                }
            }
            UiEvent::DeviceInfo(info, serial) => {
                self.device.fetching_device_info = false;
                if self.designated_serial().as_deref() == Some(serial.as_str()) {
                    self.device.device_info = Some(info);
                    self.device.device_info_for = Some(serial);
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
                    self.ui.shell_output.push(line.to_string());
                }
                if self.ui.shell_output.len() > 200 {
                    let excess = self.ui.shell_output.len() - 200;
                    self.ui.shell_output.drain(..excess);
                }
            }
            UiEvent::VolumeLog(msg) => {
                if msg != self.ui.last_vol_msg {
                    let level = if msg.starts_with("手机媒体音量") {
                        LogLevel::Ok
                    } else {
                        LogLevel::Warn
                    };
                    self.log(level, msg.clone());
                    self.ui.last_vol_msg = msg;
                }
            }
            UiEvent::DisplayPinned(card_id, display_id) => {
                if self.procs.pid_of(card_id).is_some() {
                    self.pin.pinned_displays.insert(card_id, display_id);
                    self.spawn_helper_lock(card_id, display_id);
                }
            }
            UiEvent::PinLog(card_id, message, is_error) => {
                if message.is_empty() {
                    self.pin.pin_check_in_flight = false;
                } else {
                    if let Some(id) = card_id {
                        if is_error {
                            let failures =
                                self.pin.pin_failures.entry(id).or_insert(0);
                            *failures += 1;
                            let backoff = (5u64 << (*failures - 1).min(4)).min(60);
                            self.pin.pin_cooldown.insert(
                                id,
                                std::time::Instant::now()
                                    + Duration::from_secs(backoff),
                            );
                        } else {
                            self.pin.pin_cooldown.remove(&id);
                            self.pin.pin_failures.remove(&id);
                        }
                    }
                    self.log(
                        if is_error { LogLevel::Warn } else { LogLevel::Ok },
                        message,
                    );
                }
            }
            UiEvent::HelperReady(outcome) => {
                self.pin.helper_pending.remove(&outcome.card_id);
                for (level, text) in outcome.logs {
                    self.log(level, text);
                }
                if outcome.pushed {
                    self.helpers.pushed.insert(outcome.serial.clone());
                }
                if let Some(allow) = outcome.allow_written {
                    self.helpers
                        .allow_written
                        .insert(outcome.serial.clone(), allow);
                }
                if let Some(guard) = outcome.guard {
                    // A guard may have been started meanwhile.
                    self.helpers
                        .guards
                        .entry(outcome.serial.clone())
                        .or_insert(guard);
                }
                if let Some(lock) = outcome.lock {
                    if self.procs.pid_of(outcome.card_id).is_some()
                        && !self.helpers.locks.contains_key(&outcome.card_id)
                    {
                        self.helpers.locks.insert(outcome.card_id, lock);
                    }
                    // else: card stopped while setup ran; dropping
                    // the HelperProc kills the resident helper.
                }
            }
            UiEvent::SwEncoderFound(card_id, key, found) => {
                self.sw_lookup_pending.remove(&key);
                self.sw_encoder_cache.insert(key, found);
                // Retry the queued start now the lookup is cached.
                if self.procs.pid_of(card_id).is_none() {
                    self.start_card(card_id);
                }
            }
            UiEvent::PinIdentification(card_id, package, identified) => {
                let was_warned = self.pin.identification.was_warned(card_id);
                if let Some(count) =
                    self.pin.identification.record(card_id, identified)
                {
                    self.log(
                        LogLevel::Warn,
                        format!(
                            "虚拟屏守护连续 {count} 次未能在 dumpsys 中识别到 {package} 的任务，无法确认它是否还在虚拟屏（可能 App 已在虚拟屏内退出，或该 ROM 的 dumpsys 格式不兼容）。若 App 还在运行或已跳回主屏，请关闭该虚拟屏窗口（右侧任务列表双击终止）后双击 App 手动重启虚拟屏。"
                        ),
                    );
                    self.ui.status =
                        format!("{package} 守护识别失败，请手动重启虚拟屏");
                } else if identified && was_warned {
                    self.log(
                        LogLevel::Ok,
                        format!("虚拟屏守护已恢复识别 {package} 的任务，继续守护中"),
                    );
                }
            }
        }
    }

    pub(super) fn on_key(&mut self, event: &KeyDownEvent) {
        let Some(field) = self.ui.focused_field else {
            return;
        };
        let key = event.keystroke.key.as_str();
        let buf: &mut String = match field {
            Field::Wifi => &mut self.cfg.wifi_addr,
            Field::Search => &mut self.app_list.search,
            Field::ParamResW => match &mut self.ui.params_draft {
                Some(d) => &mut d.res_w,
                None => return,
            },
            Field::ParamResH => match &mut self.ui.params_draft {
                Some(d) => &mut d.res_h,
                None => return,
            },
            Field::ParamDpi => match &mut self.ui.params_draft {
                Some(d) => &mut d.dpi,
                None => return,
            },
            Field::ParamFps => match &mut self.ui.params_draft {
                Some(d) => &mut d.fps,
                None => return,
            },
            Field::ParamBitrate => match &mut self.ui.params_draft {
                Some(d) => &mut d.bitrate,
                None => return,
            },
            Field::ParamAudioBitrate => match &mut self.ui.params_draft {
                Some(d) => &mut d.audio_bitrate,
                None => return,
            },
            Field::ParamTitle => match &mut self.ui.params_draft {
                Some(d) => &mut d.title,
                None => return,
            },
            Field::ShellCmd => &mut self.ui.shell_cmd,
        };
        match key {
            "backspace" => {
                buf.pop();
            }
            "escape" => {
                self.ui.focused_field = None;
                return;
            }
            "enter" => {
                if field == Field::ShellCmd {
                    self.send_shell_cmd();
                } else {
                    self.ui.focused_field = None;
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


#[cfg(test)]
mod position_tests {
    use super::*;

    fn card(kind: CardKind, package: Option<&str>) -> WindowCard {
        WindowCard {
            kind,
            serial: "SERIAL1".into(),
            package: package.map(str::to_string),
            title: "标题".into(),
            ..WindowCard::default()
        }
    }

    #[test]
    fn position_key_separates_main_and_virtual_per_app() {
        assert_eq!(
            AppView::position_key(&card(CardKind::Main, None)),
            "main:SERIAL1"
        );
        assert_eq!(
            AppView::position_key(&card(CardKind::Virtual, Some("com.example.app"))),
            "virtual:SERIAL1:com.example.app"
        );
    }

    #[test]
    fn minimized_rect_is_not_remembered() {
        let minimized = window_state::WindowRect {
            x: -32000,
            y: -32000,
            w: 160,
            h: 28,
            maximized: false,
        };
        assert!(!AppView::rect_is_normal(&minimized));
        let normal = window_state::WindowRect {
            x: 100,
            y: 0,
            w: 540,
            h: 960,
            maximized: false,
        };
        assert!(AppView::rect_is_normal(&normal));
    }
}
