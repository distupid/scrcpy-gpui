//! GPUI rendering only: header/left/apps/right-tasks/params
//! popup/footer. Business decisions (what entries exist, their
//! status text/colours, popup rows) are computed in
//! `view_model` as pure data first; these functions only draw.

use super::*;

impl AppView {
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
                                    .text_size(px(11.))
                                    .text_color(rgb(MUTED))
                                    .child(concat!("v", env!("CARGO_PKG_VERSION"))),
                            )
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
        let info = self.device.device_info.clone().unwrap_or_default();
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
                                this.device.device_info_for = None;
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
            .when(wifi && self.device.wifi_connected, |d| d.child(dot(GREEN, 6.)))
            .on_mouse_down(gpui::MouseButton::Left, cx.listener(move |this, _: &gpui::MouseDownEvent, _, cx| {
                this.cfg.tab_wifi = wifi;
                this.mark_dirty();
                cx.notify();
            }))
            .child(label.to_string())
    }

    fn render_usb_tab(&mut self, cx: &mut Context<Self>) -> Div {
        let mut list = div().px_3().pt_2().pb_3().flex().flex_col().gap_2();
        if self.device.devices.is_empty() {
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
        for device in self.device.devices.clone() {
            let selected = self.cfg.selected_serial.as_deref() == Some(device.serial.as_str())
                && !self.device.wifi_connected;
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
                            this.device.wifi_connected = false;
                            this.ui.status = format!("指定设备：{model}（USB）");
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
                if self.device.refreshing {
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
                            if self.device.wifi_connected { "断开" } else { "连接" },
                            if self.device.wifi_connected {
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
                        if self.device.wifi_connected { GREEN } else { 0x4a5361 },
                        8.,
                    ))
                    .child(if self.device.wifi_connected {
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
        let fetched = self.app_list.apps_fetched_for.is_some()
            && self.app_list.apps_fetched_for == self.designated_serial();
        let running_n = self.app_list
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
                                    format!("{} 个", self.app_list.apps.len())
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
                            if self.app_list.fetching_apps {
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
        let search = self.app_list.search.clone();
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
        let filtered: Vec<UserApp> = self.app_list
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
            } else if let Some(i) = self.app_list.recent_order.iter().position(|p| p == package) {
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
    /// display. Selected state is border/background only (no ✓);
    /// while running, an icon-only ■ terminate button sits left
    /// of the pin at the top-right corner.
    fn render_app_cell(&mut self, cx: &mut Context<Self>, app: &UserApp) -> Div {
        let selected = self.app_list.selected_app.as_deref() == Some(app.package.as_str());
        let pinned_app = self.cfg.pinned_apps.iter().any(|p| p == &app.package);
        let running = self.app_is_running(&app.package);
        let (status_label, status_bg, status_text, status_dot) =
            self.app_status(&app.package);
        let package = app.package.clone();
        let pin_package = app.package.clone();
        let term_package = app.package.clone();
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
                this.app_list.selected_app = Some(package.clone());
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
                            // Reserve the top-right corner for the
                            // pin (and, while running, terminate)
                            // icon buttons.
                            .pr(px(if running { 56. } else { 28. }))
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
                                            .then(|| self.app_list.app_memory_kb.get(&app.package).copied())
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
            // Terminate: icon-only button left of the pin, only
            // while running. Stops the app's scrcpy window(s)
            // (releasing encoder slots; final position captured
            // in stop_card) and force-stops the app. Click must
            // not select the cell or trigger double-click launch.
            .when(running, |d| {
                d.child(
                    div()
                        .absolute()
                        .top(px(4.))
                        .right(px(32.))
                        .w(px(24.))
                        .h(px(24.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded_full()
                        .border_1()
                        .border_color(rgb(0x5a2d2d))
                        .bg(rgb(0x2b1d1d))
                        .text_size(px(11.))
                        .text_color(rgb(RED))
                        .cursor_pointer()
                        .hover(|s| s.bg(rgb(RED)).text_color(rgb(0xffffff)))
                        .on_mouse_down(
                            gpui::MouseButton::Left,
                            cx.listener(move |this, event: &gpui::MouseDownEvent, _, cx| {
                                cx.stop_propagation();
                                if event.click_count == 1 {
                                    this.terminate_app(&term_package);
                                }
                                cx.notify();
                            }),
                        )
                        .child("■"),
                )
            })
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
        // View model first (pure data, unit-tested in
        // view_model.rs); this function only snapshots inputs
        // and draws the resulting entries.
        let serial = self.designated_serial();
        let card_inputs: Vec<view_model::TaskCardInput> = self
            .cfg
            .cards
            .iter()
            .map(|card| {
                let app = card.package.as_ref().and_then(|pkg| {
                    self.app_list.apps.iter().find(|a| &a.package == pkg)
                });
                view_model::TaskCardInput {
                    card_id: card.id,
                    serial: card.serial.clone(),
                    package: card.package.clone(),
                    app_name: card.app_name.clone(),
                    title: card.title.clone(),
                    kind: card.kind,
                    encoder_queued: card.encoder_queued,
                    pid: self.procs.pid_of(card.id),
                    pinned_display: self.pin.pinned_displays.get(&card.id).copied(),
                    icon_name: app
                        .map(|a| a.name.clone())
                        .unwrap_or_else(|| card.title.clone()),
                    icon_color: app.map(|a| a.color).unwrap_or(ACCENT),
                }
            })
            .collect();
        let external_inputs: Vec<view_model::ExternalTaskInput> = self
            .app_list
            .apps
            .iter()
            .filter(|app| self.app_list.app_displays.contains_key(&app.package))
            .map(|app| view_model::ExternalTaskInput {
                package: app.package.clone(),
                name: app.name.clone(),
                color: app.color,
                status: self.app_status(&app.package),
            })
            .collect();
        let encoder_used = serial
            .as_deref()
            .map(|s| self.encoder_used(s, 0))
            .unwrap_or(0);
        let entries = view_model::build_task_entries(
            serial.as_deref(),
            &card_inputs,
            &external_inputs,
            encoder_used,
            self.encoder_limit(),
        );
        let count = entries.len();
        let encoder_line =
            format!("编码器占用 {}/{} 路", encoder_used, self.encoder_limit());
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
                && self.app_list.selected_app.as_deref() == entry.package.as_deref();
            let card_id = entry.card_id;
            let package = entry.package.clone();
            let icon = entry.package.as_ref().and_then(|pkg| {
                self.app_list
                    .apps
                    .iter()
                    .find(|a| &a.package == pkg)
                    .and_then(|a| a.icon.clone())
            });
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
                                this.app_list.selected_app = Some(pkg.clone());
                            }
                            if event.click_count >= 2 {
                                this.terminate_task(card_id, package.as_deref());
                            } else if let Some(pid) = pid {
                                window_state::bring_to_front(Some(pid), &title);
                            }
                            cx.notify();
                        }),
                    )
                    .child(app_icon(&entry.icon_name, entry.icon_color, 40., icon.as_ref()))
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
    /// config.json; every subsequent launch (virtual
    /// display / main mirror) uses them, running windows keep
    /// their locked params.
    fn render_params_popup(&mut self, cx: &mut Context<Self>) -> Div {
        // Rows are computed as pure data in view_model.rs
        // (unit-tested); here we only draw them and wire clicks
        // back to draft mutations via ParamsAction.
        let Some(draft) = &self.ui.params_draft else {
            return div();
        };
        let entries = view_model::build_params_entries(draft);

        fn apply_action(action: view_model::ParamsAction) -> fn(&mut ParamsDraft) {
            use view_model::ParamsAction::*;
            match action {
                CycleCodec => |d| {
                    d.params.codec = match d.params.codec.as_str() {
                        "h264" => "h265".into(),
                        "h265" => "av1".into(),
                        _ => "h264".into(),
                    };
                },
                ToggleAudio => |d| d.params.audio = !d.params.audio,
                CycleAudioCodec => |d| {
                    d.params.audio_codec = match d.params.audio_codec.as_str() {
                        "opus" => "aac".into(),
                        "aac" => "flac".into(),
                        "flac" => "raw".into(),
                        _ => "opus".into(),
                    };
                },
                ToggleBorderless => |d| d.params.borderless = !d.params.borderless,
                ToggleStayAwake => |d| d.params.stay_awake = !d.params.stay_awake,
                ToggleTurnScreenOff => {
                    |d| d.params.turn_screen_off = !d.params.turn_screen_off
                }
                ToggleAlwaysOnTop => {
                    |d| d.params.always_on_top = !d.params.always_on_top
                }
                ToggleFullscreen => |d| d.params.fullscreen = !d.params.fullscreen,
                ToggleNoControl => |d| d.params.no_control = !d.params.no_control,
                ToggleRememberPos => {
                    |d| d.params.remember_pos = !d.params.remember_pos
                }
                ToggleForceRestart => {
                    |d| d.pin_force_restart = !d.pin_force_restart
                }
            }
        }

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
                        if let Some(d) = &mut this.ui.params_draft {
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
                            if let Some(d) = &mut this.ui.params_draft {
                                apply(d);
                            }
                            cx.notify();
                        }),
                    ),
                )
        };

        let mut panel = div()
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
                    .child(badge("全局使用 · 保存到 config.json".into(), ACCENT_DIM, 0xbcd8ff)),
            )
            .child(
                div()
                    .text_size(px(11.5))
                    .text_color(rgb(FAINT))
                    .child("后续启动虚拟屏/主屏幕统一使用；已运行窗口参数锁定不变。"),
            );
        for entry in entries {
            panel = panel.child(match entry {
                view_model::ParamsEntry::Number { label, field, value, hint } => {
                    num_field(self, cx, label, field, &value, hint)
                }
                view_model::ParamsEntry::Cycle { label, value, action } => {
                    cycle(cx, label, value, apply_action(action))
                }
                view_model::ParamsEntry::Toggle(t) => {
                    toggle(cx, t.label, t.on, apply_action(t.action))
                }
                view_model::ParamsEntry::ToggleGroup(group) => {
                    let mut row = div().flex().flex_wrap().gap_3().pt_1();
                    for t in group {
                        row = row.child(toggle(cx, t.label, t.on, apply_action(t.action)));
                    }
                    row
                }
                view_model::ParamsEntry::EncoderLimit { value } => div()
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
                            if let Some(d) = &mut this.ui.params_draft {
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
                            .child(format!("{value} 路")),
                    )
                    .child(base_btn("+", BtnVariant::Default).on_mouse_down(
                        gpui::MouseButton::Left,
                        cx.listener(|this, _: &gpui::MouseDownEvent, _, cx| {
                            if let Some(d) = &mut this.ui.params_draft {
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
            });
        }
        let panel = panel.child(
            div()
                .flex()
                .justify_end()
                .gap_2()
                .pt_2()
                .child(base_btn("取消", BtnVariant::Default).on_mouse_down(
                    gpui::MouseButton::Left,
                    cx.listener(|this, _: &gpui::MouseDownEvent, _, cx| {
                        this.ui.params_draft = None;
                        this.ui.focused_field = None;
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
        if self.ui.log_expanded {
            footer = footer.child(
                div()
                    .h(px(drawer_h))
                    .border_b_1()
                    .border_color(rgb(BORDER_SOFT))
                    .child(self.render_log_tab(cx)),
            );
        }
        if self.ui.shell_expanded {
            footer = footer.child(
                div()
                    .h(px(drawer_h))
                    .border_b_1()
                    .border_color(rgb(BORDER_SOFT))
                    .child(self.render_shell_tab(cx)),
            );
        }
        let active = self.ui.log_expanded;
        let shell_active = self.ui.shell_expanded;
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
                            this.ui.log_expanded = !this.ui.log_expanded;
                            if this.ui.log_expanded {
                                this.ui.shell_expanded = false;
                            }
                            cx.notify();
                        }))
                        .child(format!("日志 ({})", self.ui.logs.len()))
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
                            this.ui.shell_expanded = !this.ui.shell_expanded;
                            if this.ui.shell_expanded {
                                this.ui.log_expanded = false;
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
                        .child(div().truncate().child(self.ui.status.clone())),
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
                            this.ui.logs.clear();
                            cx.notify();
                        },
                    )))
                }),
        )
    }

    /// Bottom adb-shell window: type a command, Enter/发送 runs
    /// `adb -s <designated> shell <cmd>`, output shown above.
    fn render_shell_tab(&mut self, cx: &mut Context<Self>) -> Div {
        let cmd = self.ui.shell_cmd.clone();
        let mut output = div()
            .flex_1()
            .min_h_0()
            .id("shell-scroll")
            .overflow_y_scroll()
            .px_3()
            .py_2()
            .flex()
            .flex_col();
        if self.ui.shell_output.is_empty() {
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
        for line in self.ui.shell_output.clone() {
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
                            this.ui.shell_output.clear();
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
        if self.ui.logs.is_empty() {
            log_area = log_area.child(
                div()
                    .py_4()
                    .text_size(px(12.5))
                    .text_color(rgb(FAINT))
                    .child("暂无日志。"),
            );
        }
        for line in self.ui.logs.clone() {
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
                        this.ui.status = "日志行已复制到剪贴板".into();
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
            .track_focus(&self.ui.focus)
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
            .when(self.ui.params_draft.is_some(), |d| {
                d.child(self.render_params_popup(cx))
            })
    }
}



