//! AppView sub-state: grouped by concern so AppView itself is a
//! composition of a few structs instead of 30+ flat fields.
//! Pure data only; behaviour lives in `logic`, drawing in `render`.

use super::*;
use crate::apps::UserApp;
use crate::config::Params;
use crate::device::{Device, DeviceInfo};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum LogLevel {
    Cmd,
    Ok,
    Warn,
    Err,
    Info,
}

#[derive(Clone)]
pub(super) struct LogLine {
    pub(super) time: String,
    pub(super) level: LogLevel,
    pub(super) text: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Field {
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
pub(super) struct ParamsDraft {
    pub(super) params: Params,
    pub(super) res_w: String,
    pub(super) res_h: String,
    pub(super) dpi: String,
    pub(super) fps: String,
    pub(super) bitrate: String,
    pub(super) audio_bitrate: String,
    pub(super) title: String,
    pub(super) encoder_limit: u32,
    pub(super) pin_force_restart: bool,
}

pub(super) enum UiEvent {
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
    /// Guard poll outcome: card_id, package, package identified
    /// in dumpsys tasks. Drives the consecutive-failure warning.
    PinIdentification(u64, String, bool),
    /// Background helper setup finished (push/guard/lock spawn
    /// all off the UI thread; see logic::spawn_helper_lock).
    HelperReady(HelperOutcome),
    /// Background software-encoder lookup finished; retry start.
    SwEncoderFound(u64, String, Option<String>),
}

/// Result of background on-device helper setup. Carries the
/// resident processes back to the UI thread for ownership.
pub(super) struct HelperOutcome {
    pub(super) card_id: u64,
    pub(super) serial: String,
    pub(super) pushed: bool,
    pub(super) allow_written: Option<String>,
    pub(super) lock: Option<helper::HelperProc>,
    pub(super) guard: Option<helper::HelperProc>,
    pub(super) logs: Vec<(LogLevel, String)>,
}

/// Device connection state (left column).
#[derive(Default)]
pub(super) struct DeviceState {
    pub(super) devices: Vec<Device>,
    pub(super) wifi_connected: bool,
    pub(super) refreshing: bool,
    /// Left-column device facts (RAM/storage/size/density).
    pub(super) device_info: Option<DeviceInfo>,
    pub(super) device_info_for: Option<String>,
    pub(super) fetching_device_info: bool,
}

/// Installed-app list state (center column).
#[derive(Default)]
pub(super) struct AppListState {
    pub(super) apps: Vec<UserApp>,
    pub(super) apps_fetched_for: Option<String>,
    pub(super) fetching_apps: bool,
    pub(super) selected_app: Option<String>, // package
    pub(super) search: String,
    /// Packages with a live process on the designated device
    /// (green-dot running state in the app grid).
    pub(super) running_packages: HashSet<String>,
    /// package -> display ids its task(s) live on (0 = 主屏, >0 = 虚拟屏),
    /// from the same dumpsys poll; drives the per-app status badge.
    pub(super) app_displays: HashMap<String, Vec<u32>>,
    pub(super) fetching_running: bool,
    /// Session-only in-memory icon cache: "serial|package" -> icon.
    /// Icons are never written to disk (single-file constraint).
    pub(super) icon_cache: HashMap<String, Arc<Image>>,
    /// package -> RSS KB for running apps (memory badge, ~3s poll).
    pub(super) app_memory_kb: HashMap<String, u64>,
    /// Device recent-use order (usagestats/recents), most recent
    /// first; merged with cfg.recent_apps for grid ordering.
    pub(super) recent_order: Vec<String>,
}

/// Virtual-display pinning guard state.
#[derive(Default)]
pub(super) struct PinState {
    /// card_id -> virtual display id discovered after start; the
    /// guard poll keeps the card's app pinned to it.
    pub(super) pinned_displays: HashMap<u64, u32>,
    pub(super) pin_check_in_flight: bool,
    /// card_id -> earliest next pull-back attempt after a verified
    /// failure, so a ROM that refuses every mechanism is retried
    /// every ~5s instead of spamming dumpsys/log every guard tick.
    pub(super) pin_cooldown: HashMap<u64, std::time::Instant>,
    /// Consecutive pull-back failures per card, for exponential
    /// cooldown backoff (5s -> 10s -> 20s -> 40s -> 60s cap)
    /// instead of hammering a refusing ROM every 5s forever.
    pub(super) pin_failures: HashMap<u64, u32>,
    /// Consecutive dumpsys identification failures per card and
    /// whether the user has already been warned about this streak.
    pub(super) identification: IdentificationFailures,
    /// Cards whose helper setup thread is still running, so tick
    /// does not spawn duplicates while push is in flight.
    pub(super) helper_pending: HashSet<u64>,
}

/// Counts consecutive guard polls where a pinned card's package
/// could not be identified in `dumpsys activity activities` at
/// all (ROM format drift, adb/dumpsys failure, or the app exited
/// inside its virtual display). Warns once per streak at
/// `WARN_AFTER` instead of silently retrying forever; a
/// successful identification resets the streak.
#[derive(Default)]
pub(super) struct IdentificationFailures {
    counts: HashMap<u64, u32>,
    warned: HashSet<u64>,
}

impl IdentificationFailures {
    pub(super) const WARN_AFTER: u32 = 5;

    /// Record one guard outcome for `card_id`. Returns
    /// `Some(count)` exactly once when the failure streak reaches
    /// the warning threshold, `None` otherwise.
    pub(super) fn record(&mut self, card_id: u64, identified: bool) -> Option<u32> {
        if identified {
            self.counts.remove(&card_id);
            self.warned.remove(&card_id);
            return None;
        }
        let count = self.counts.entry(card_id).or_insert(0);
        *count += 1;
        if *count >= Self::WARN_AFTER && self.warned.insert(card_id) {
            Some(*count)
        } else {
            None
        }
    }

    /// True when a warning was shown for the current streak
    /// (so recovery can be logged once).
    pub(super) fn was_warned(&self, card_id: u64) -> bool {
        self.warned.contains(&card_id)
    }

    pub(super) fn forget(&mut self, card_id: u64) {
        self.counts.remove(&card_id);
        self.warned.remove(&card_id);
    }
}

/// UI-only state: log drawer, focus, popup draft, shell window.
pub(super) struct UiState {
    pub(super) logs: Vec<LogLine>,
    pub(super) status: String,
    pub(super) focus: FocusHandle,
    pub(super) focused_field: Option<Field>,
    pub(super) log_expanded: bool,
    /// 「修改默认参数」 popup draft, None when closed.
    pub(super) params_draft: Option<ParamsDraft>,
    /// Bottom adb-shell window: command input + output lines.
    pub(super) shell_cmd: String,
    pub(super) shell_output: Vec<String>,
    pub(super) shell_expanded: bool,
    /// Last volume-worker message shown (dedupe 5s lock retries).
    pub(super) last_vol_msg: String,
    /// Config file path already logged (log again only if the
    /// save location changes, e.g. exe dir became unwritable).
    pub(super) config_path_logged: Option<std::path::PathBuf>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identification_failure_warns_once_at_threshold() {
        let mut tracker = IdentificationFailures::default();
        for _ in 1..IdentificationFailures::WARN_AFTER {
            assert_eq!(tracker.record(7, false), None);
        }
        assert_eq!(
            tracker.record(7, false),
            Some(IdentificationFailures::WARN_AFTER)
        );
        // Further failures in the same streak do not re-warn.
        assert_eq!(tracker.record(7, false), None);
        assert!(tracker.was_warned(7));
    }

    #[test]
    fn identification_success_resets_streak() {
        let mut tracker = IdentificationFailures::default();
        for _ in 0..IdentificationFailures::WARN_AFTER {
            tracker.record(7, false);
        }
        assert_eq!(tracker.record(7, true), None);
        assert!(!tracker.was_warned(7));
        // A fresh streak can warn again.
        let mut warned = None;
        for _ in 0..IdentificationFailures::WARN_AFTER {
            warned = tracker.record(7, false);
        }
        assert_eq!(warned, Some(IdentificationFailures::WARN_AFTER));
        tracker.forget(7);
        assert!(!tracker.was_warned(7));
    }
}
