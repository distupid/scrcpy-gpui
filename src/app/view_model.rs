//! Pure view-model computation: "what to show" as plain data,
//! separated from GPUI drawing in `render`. These functions take
//! snapshots and return `Vec<Entry>`; they touch no GPUI types
//! (icons are looked up by package at draw time), so the status /
//! ordering / row-building rules are unit-testable without a
//! window.

use super::state::{Field, ParamsDraft};
use super::{ACCENT, ACCENT_DIM, AMBER, PURPLE};
use crate::config::CardKind;
use std::collections::HashSet;

// ---------- right column: current-launch task list ----------

/// Snapshot of one managed window card, as the task list sees it.
pub(super) struct TaskCardInput {
    pub(super) card_id: u64,
    pub(super) serial: String,
    pub(super) package: Option<String>,
    pub(super) app_name: Option<String>,
    pub(super) title: String,
    pub(super) kind: CardKind,
    pub(super) encoder_queued: bool,
    pub(super) pid: Option<u32>,
    pub(super) pinned_display: Option<u32>,
    pub(super) icon_name: String,
    pub(super) icon_color: u32,
}

/// Snapshot of an app with a live task but no card here (started
/// on the phone / main screen outside this tool). `status` is the
/// (label, bg, text, dot) tuple from `AppView::app_status`.
pub(super) struct ExternalTaskInput {
    pub(super) package: String,
    pub(super) name: String,
    pub(super) color: u32,
    pub(super) status: (String, u32, u32, u32),
}

/// One row of the task list, ready to draw.
#[derive(Debug, PartialEq)]
pub(super) struct TaskEntry {
    pub(super) card_id: Option<u64>,
    pub(super) package: Option<String>,
    pub(super) name: String,
    pub(super) detail: String,
    pub(super) status: String,
    pub(super) status_bg: u32,
    pub(super) status_text: u32,
    pub(super) status_dot: u32,
    pub(super) icon_name: String,
    pub(super) icon_color: u32,
    pub(super) pid: Option<u32>,
    pub(super) title: String,
}

/// Build task-list entries for the designated device: running /
/// encoder-queued cards first (in card order), then external
/// tasks whose package has no card here. Cards of other devices
/// and stopped non-queued cards are excluded.
pub(super) fn build_task_entries(
    serial: Option<&str>,
    cards: &[TaskCardInput],
    external: &[ExternalTaskInput],
    encoder_used: usize,
    encoder_limit: usize,
) -> Vec<TaskEntry> {
    let mut entries: Vec<TaskEntry> = Vec::new();
    let mut card_packages: HashSet<&str> = HashSet::new();
    for card in cards {
        if serial != Some(card.serial.as_str()) {
            continue;
        }
        if card.pid.is_none() && !card.encoder_queued {
            continue;
        }
        if let Some(pkg) = &card.package {
            card_packages.insert(pkg.as_str());
        }
        let (status, status_bg, status_text, status_dot) = if card.encoder_queued {
            (
                format!("排队等待编码器 {encoder_used}/{encoder_limit}"),
                0x2e2a1c,
                0xe8c98a,
                AMBER,
            )
        } else if card.kind == CardKind::Virtual {
            let label = match card.pinned_display {
                Some(d) => format!("虚拟屏运行中 · display {d}"),
                None => "虚拟屏运行中".into(),
            };
            (label, 0x241f3d, PURPLE, PURPLE)
        } else {
            ("主镜像运行中".into(), ACCENT_DIM, 0xbcd8ff, ACCENT)
        };
        entries.push(TaskEntry {
            card_id: Some(card.card_id),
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
            icon_name: card.icon_name.clone(),
            icon_color: card.icon_color,
            pid: card.pid,
            title: card.title.clone(),
        });
    }
    for app in external {
        if card_packages.contains(app.package.as_str()) {
            continue;
        }
        let (status, status_bg, status_text, status_dot) = app.status.clone();
        entries.push(TaskEntry {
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
            pid: None,
            title: app.name.clone(),
        });
    }
    entries
}

// ---------- 修改默认参数 popup rows ----------

/// What a cycle/toggle row does to the draft when clicked. The
/// mutation itself stays in `render` (it owns the draft); the
/// view model only names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ParamsAction {
    CycleCodec,
    ToggleAudio,
    CycleAudioCodec,
    ToggleBorderless,
    ToggleStayAwake,
    ToggleTurnScreenOff,
    ToggleAlwaysOnTop,
    ToggleFullscreen,
    ToggleNoControl,
    ToggleRememberPos,
    ToggleForceRestart,
}

#[derive(Debug, PartialEq)]
pub(super) struct ToggleEntry {
    pub(super) label: &'static str,
    pub(super) on: bool,
    pub(super) action: ParamsAction,
}

/// One row of the params popup, ready to draw.
#[derive(Debug, PartialEq)]
pub(super) enum ParamsEntry {
    Number {
        label: &'static str,
        field: Field,
        value: String,
        hint: &'static str,
    },
    Cycle {
        label: &'static str,
        value: String,
        action: ParamsAction,
    },
    Toggle(ToggleEntry),
    /// The seven window-behaviour toggles, drawn as one wrapped
    /// row group.
    ToggleGroup(Vec<ToggleEntry>),
    EncoderLimit {
        value: u32,
    },
}

/// Build the popup rows from the current draft, in display order.
pub(super) fn build_params_entries(draft: &ParamsDraft) -> Vec<ParamsEntry> {
    let p = &draft.params;
    vec![
        ParamsEntry::Number {
            label: "分辨率宽",
            field: Field::ParamResW,
            value: draft.res_w.clone(),
            hint: "320-3840",
        },
        ParamsEntry::Number {
            label: "分辨率高",
            field: Field::ParamResH,
            value: draft.res_h.clone(),
            hint: "320-3840",
        },
        ParamsEntry::Number {
            label: "DPI",
            field: Field::ParamDpi,
            value: draft.dpi.clone(),
            hint: "120-640",
        },
        ParamsEntry::Number {
            label: "帧率 fps",
            field: Field::ParamFps,
            value: draft.fps.clone(),
            hint: "15-240",
        },
        ParamsEntry::Number {
            label: "码率 Mbps",
            field: Field::ParamBitrate,
            value: draft.bitrate.clone(),
            hint: "1-100",
        },
        ParamsEntry::Cycle {
            label: "视频编码",
            value: p.codec.clone(),
            action: ParamsAction::CycleCodec,
        },
        ParamsEntry::Toggle(ToggleEntry {
            label: "音频转发",
            on: p.audio,
            action: ParamsAction::ToggleAudio,
        }),
        ParamsEntry::Cycle {
            label: "音频编码",
            value: p.audio_codec.clone(),
            action: ParamsAction::CycleAudioCodec,
        },
        ParamsEntry::Number {
            label: "音频码率 Kbps",
            field: Field::ParamAudioBitrate,
            value: draft.audio_bitrate.clone(),
            hint: "32-512",
        },
        ParamsEntry::Number {
            label: "窗口标题",
            field: Field::ParamTitle,
            value: draft.title.clone(),
            hint: "虚拟屏",
        },
        ParamsEntry::ToggleGroup(vec![
            ToggleEntry { label: "无边框", on: p.borderless, action: ParamsAction::ToggleBorderless },
            ToggleEntry { label: "保持常亮", on: p.stay_awake, action: ParamsAction::ToggleStayAwake },
            ToggleEntry { label: "启动熄屏", on: p.turn_screen_off, action: ParamsAction::ToggleTurnScreenOff },
            ToggleEntry { label: "窗口置顶", on: p.always_on_top, action: ParamsAction::ToggleAlwaysOnTop },
            ToggleEntry { label: "全屏", on: p.fullscreen, action: ParamsAction::ToggleFullscreen },
            ToggleEntry { label: "禁止控制", on: p.no_control, action: ParamsAction::ToggleNoControl },
            ToggleEntry { label: "记住位置", on: p.remember_pos, action: ParamsAction::ToggleRememberPos },
        ]),
        ParamsEntry::EncoderLimit { value: draft.encoder_limit },
        ParamsEntry::Toggle(ToggleEntry {
            label: "跳转拉回最后手段：强制重启 App（默认关，开启会重置 App 状态）",
            on: draft.pin_force_restart,
            action: ParamsAction::ToggleForceRestart,
        }),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Params;

    fn card(id: u64, kind: CardKind, pid: Option<u32>, queued: bool) -> TaskCardInput {
        TaskCardInput {
            card_id: id,
            serial: "S1".into(),
            package: Some(format!("com.example.app{id}")),
            app_name: Some(format!("App{id}")),
            title: format!("窗口{id}"),
            kind,
            encoder_queued: queued,
            pid,
            pinned_display: None,
            icon_name: format!("App{id}"),
            icon_color: 0x123456,
        }
    }

    #[test]
    fn task_entries_filter_and_status() {
        let mut virtual_card = card(1, CardKind::Virtual, Some(111), false);
        virtual_card.pinned_display = Some(37);
        let main_card = card(2, CardKind::Main, Some(222), false);
        let queued = card(3, CardKind::Virtual, None, true);
        let stopped = card(4, CardKind::Virtual, None, false);
        let mut other_device = card(5, CardKind::Virtual, Some(555), false);
        other_device.serial = "S2".into();
        let entries = build_task_entries(
            Some("S1"),
            &[virtual_card, main_card, queued, stopped, other_device],
            &[],
            2,
            2,
        );
        assert_eq!(entries.len(), 3);
        assert_eq!(entries[0].status, "虚拟屏运行中 · display 37");
        assert_eq!(entries[0].pid, Some(111));
        assert_eq!(entries[1].status, "主镜像运行中");
        assert_eq!(entries[2].status, "排队等待编码器 2/2");
        assert_eq!(entries[2].card_id, Some(3));
    }

    #[test]
    fn task_entries_external_dedupes_card_packages() {
        let running = card(1, CardKind::Virtual, Some(111), false);
        let external = vec![
            ExternalTaskInput {
                package: "com.example.app1".into(),
                name: "App1".into(),
                color: 0x111111,
                status: ("主屏运行中".into(), 0x1c2b23, 0x8fd6ae, 0x3fb97c),
            },
            ExternalTaskInput {
                package: "com.other.app".into(),
                name: "Other".into(),
                color: 0x222222,
                status: ("主屏运行中".into(), 0x1c2b23, 0x8fd6ae, 0x3fb97c),
            },
        ];
        let entries = build_task_entries(Some("S1"), &[running], &external, 1, 2);
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[1].package.as_deref(), Some("com.other.app"));
        assert_eq!(entries[1].card_id, None);
        assert_eq!(entries[1].status, "主屏运行中");
    }

    #[test]
    fn task_entries_no_device_is_empty() {
        let entries = build_task_entries(
            None,
            &[card(1, CardKind::Virtual, Some(111), false)],
            &[],
            0,
            2,
        );
        assert!(entries.is_empty());
    }

    fn draft() -> ParamsDraft {
        ParamsDraft {
            params: Params::default(),
            res_w: "1080".into(),
            res_h: "1920".into(),
            dpi: "320".into(),
            fps: "60".into(),
            bitrate: "8".into(),
            audio_bitrate: "128".into(),
            title: "虚拟屏".into(),
            encoder_limit: 2,
            pin_force_restart: false,
        }
    }

    #[test]
    fn params_entries_order_and_values() {
        let entries = build_params_entries(&draft());
        assert_eq!(entries.len(), 13);
        assert_eq!(
            entries[0],
            ParamsEntry::Number {
                label: "分辨率宽",
                field: Field::ParamResW,
                value: "1080".into(),
                hint: "320-3840",
            }
        );
        assert_eq!(
            entries[5],
            ParamsEntry::Cycle {
                label: "视频编码",
                value: "h264".into(),
                action: ParamsAction::CycleCodec,
            }
        );
        assert_eq!(entries[11], ParamsEntry::EncoderLimit { value: 2 });
        match &entries[12] {
            ParamsEntry::Toggle(t) => {
                assert_eq!(t.action, ParamsAction::ToggleForceRestart);
                assert!(!t.on);
            }
            other => panic!("expected force-restart toggle, got {other:?}"),
        }
    }

    #[test]
    fn params_entries_reflect_draft_toggles() {
        let mut d = draft();
        d.params.borderless = false;
        d.params.audio = false;
        d.encoder_limit = 4;
        let entries = build_params_entries(&d);
        match &entries[6] {
            ParamsEntry::Toggle(t) => assert!(!t.on),
            other => panic!("expected audio toggle, got {other:?}"),
        }
        match &entries[10] {
            ParamsEntry::ToggleGroup(group) => {
                assert_eq!(group.len(), 7);
                assert_eq!(group[0].label, "无边框");
                assert!(!group[0].on);
                assert!(group[1].on);
            }
            other => panic!("expected toggle group, got {other:?}"),
        }
        assert_eq!(entries[11], ParamsEntry::EncoderLimit { value: 4 });
    }
}
