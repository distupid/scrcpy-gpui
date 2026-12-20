//! Embedded runtime extraction + scrcpy process management.
//!
//! Version facts (verified against Genymobile/scrcpy release notes):
//! - Audio forwarding: scrcpy 2.0+
//! - `--new-display` (virtual display) and `--start-app`: scrcpy **3.0+**
//!   (not 2.x). Below 3.0 we refuse virtual displays with a clear message
//!   and fall back for app launch to `adb shell monkey ... --display`.
//! - Bundled assets are the official scrcpy v5.1 win64 build; see
//!   assets/README.md for source URL and SHA256.

use crate::config::{runtime_dir, CardKind, Params, WindowCard};
use crate::device::{run_hidden, Adb};
use std::collections::HashMap;
use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::Sender;

mod embedded {
    include!(concat!(env!("OUT_DIR"), "/embedded_assets.rs"));
}

pub struct Runtime {
    pub dir: PathBuf,
    pub scrcpy: PathBuf,
    pub adb: PathBuf,
    pub embedded_count: usize,
}

/// Extract embedded assets to `%LOCALAPPDATA%\ScrcpyGpuiManager\runtime\`
/// on first run (and whenever a file's size differs, e.g. after upgrade).
/// If nothing was embedded, fall back to scrcpy/adb found next to the exe
/// or on PATH, so a developer build still works.
pub fn ensure_runtime() -> (Runtime, Vec<String>) {
    let dir = runtime_dir();
    let mut log = Vec::new();
    let _ = std::fs::create_dir_all(&dir);
    let mut extracted = 0usize;
    for (rel, bytes) in embedded::EMBEDDED_ASSETS {
        let target = dir.join(rel);
        let up_to_date = std::fs::metadata(&target)
            .map(|m| m.len() == bytes.len() as u64)
            .unwrap_or(false);
        if !up_to_date {
            if let Some(parent) = target.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            match std::fs::write(&target, bytes) {
                Ok(()) => extracted += 1,
                Err(e) => log.push(format!("解压运行时文件 {rel} 失败：{e}")),
            }
        }
    }
    if extracted > 0 {
        log.push(format!(
            "已将内嵌 scrcpy/adb 运行时解压到 {}（{extracted} 个文件）",
            dir.display()
        ));
    }
    let pick = |name: &str| -> PathBuf {
        let in_runtime = dir.join(name);
        if in_runtime.exists() {
            return in_runtime;
        }
        if let Ok(exe) = std::env::current_exe() {
            if let Some(parent) = exe.parent() {
                let beside = parent.join(name);
                if beside.exists() {
                    return beside;
                }
            }
        }
        PathBuf::from(name) // PATH lookup
    };
    if embedded::EMBEDDED_ASSETS.is_empty() {
        log.push(
            "警告：本 exe 未内嵌 scrcpy/adb（构建时 assets/ 为空）。\
             将尝试使用 exe 同目录或 PATH 中的 scrcpy/adb；\
             正式构建请按 assets/README.md 放入官方文件后重新构建。"
                .into(),
        );
    }
    (
        Runtime {
            scrcpy: pick("scrcpy.exe"),
            adb: pick("adb.exe"),
            embedded_count: embedded::EMBEDDED_ASSETS.len(),
            dir,
        },
        log,
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct ScrcpyVersion(pub u32, pub u32, pub u32);

impl ScrcpyVersion {
    pub fn supports_new_display(&self) -> bool {
        *self >= ScrcpyVersion(3, 0, 0)
    }
}

pub fn scrcpy_version(exe: &PathBuf) -> Option<(ScrcpyVersion, String)> {
    let out = run_hidden(exe, &["--version"]).ok()?;
    let first = out.stdout.lines().next()?.trim().to_string();
    // "scrcpy 5.1 <https://github.com/Genymobile/scrcpy>"
    let ver_str = first.split_whitespace().nth(1)?;
    let mut it = ver_str.split('.').map(|s| {
        s.chars()
            .take_while(|c| c.is_ascii_digit())
            .collect::<String>()
            .parse::<u32>()
            .unwrap_or(0)
    });
    Some((
        ScrcpyVersion(it.next().unwrap_or(0), it.next().unwrap_or(0), it.next().unwrap_or(0)),
        first,
    ))
}

/// Build the scrcpy argument list for a card. `start_app` is only added
/// when the bundled scrcpy supports it (>= 3.0); the caller handles the
/// monkey fallback otherwise.
pub fn build_args(card: &WindowCard, version: Option<ScrcpyVersion>) -> Vec<String> {
    let p: &Params = &card.params;
    let mut args: Vec<String> = vec!["-s".into(), card.serial.clone()];
    if card.kind == CardKind::Virtual {
        args.push(format!("--new-display={}x{}/{}", p.res_w, p.res_h, p.dpi));
        // Pin to the virtual display: IME stays local instead of
        // popping on the main display. Deliberately no
        // --no-vd-destroy-content: default destroy-content means
        // closing the display destroys its apps rather than moving
        // them to the main display. See display_pin.rs.
        args.push("--display-ime-policy=local".into());
    }
    args.push(format!("--video-codec={}", p.codec));
    args.push(format!("--max-fps={}", p.fps));
    args.push(format!("--video-bit-rate={}M", p.bitrate_mbps));
    if p.audio {
        args.push(format!("--audio-codec={}", p.audio_codec));
        args.push(format!("--audio-bit-rate={}K", p.audio_bitrate_kbps));
    } else {
        args.push("--no-audio".into());
    }
    if p.stay_awake {
        args.push("--stay-awake".into());
    }
    if p.turn_screen_off {
        args.push("--turn-screen-off".into());
    }
    if p.fullscreen {
        args.push("--fullscreen".into());
    }
    if p.always_on_top || card.pinned {
        args.push("--always-on-top".into());
    }
    if p.no_control {
        args.push("--no-control".into());
    }
    if card.kind == CardKind::Virtual && card.borderless {
        args.push("--window-borderless".into());
    }
    if p.remember_pos && card.w > 0 && card.h > 0 {
        args.push(format!("--window-x={}", card.x));
        args.push(format!("--window-y={}", card.y));
        args.push(format!("--window-width={}", card.w));
        args.push(format!("--window-height={}", card.h));
    }
    let title = if card.title.trim().is_empty() {
        p.title.clone()
    } else {
        card.title.clone()
    };
    args.push(format!("--window-title={title}"));
    if let Some(pkg) = &card.package {
        if version.map(|v| v.supports_new_display()).unwrap_or(false) {
            if card.kind == CardKind::Virtual {
                // '+' force-stops first: a stale task on the main
                // display is the #1 cause of "app jumps back to the
                // phone screen". Fresh task is born on the virtual
                // display and the display_pin guard keeps it there.
                args.push(format!("--start-app=+{pkg}"));
            } else {
                args.push(format!("--start-app={pkg}"));
            }
        }
    }
    args
}

pub fn command_preview(card: &WindowCard, version: Option<ScrcpyVersion>) -> String {
    format!("scrcpy {}", build_args(card, version).join(" "))
}

/// Preview for the right-hand parameter form (virtual display + selected app).
pub fn params_preview(
    serial: &str,
    p: &Params,
    package: Option<&str>,
    version: Option<ScrcpyVersion>,
) -> String {
    let mut card = WindowCard {
        kind: CardKind::Virtual,
        title: p.title.clone(),
        serial: serial.to_string(),
        package: package.map(|s| s.to_string()),
        params: p.clone(),
        borderless: p.borderless,
        w: 0,
        h: 0,
        ..WindowCard::default()
    };
    card.params.remember_pos = false;
    command_preview(&card, version)
}

pub struct RunningProcess {
    pub child: Child,
    pub pid: u32,
}

/// Owns all scrcpy child processes. Dropping / `kill_all` terminates them;
/// the app also kills the adb server on exit.
pub struct ProcessManager {
    pub scrcpy_exe: PathBuf,
    pub version: Option<ScrcpyVersion>,
    running: HashMap<u64, RunningProcess>,
}

impl ProcessManager {
    pub fn new(scrcpy_exe: PathBuf) -> Self {
        let version = scrcpy_version(&scrcpy_exe).map(|(v, _)| v);
        Self {
            scrcpy_exe,
            version,
            running: HashMap::new(),
        }
    }

    pub fn pid_of(&self, card_id: u64) -> Option<u32> {
        self.running.get(&card_id).map(|r| r.pid)
    }

    pub fn running_ids(&self) -> Vec<u64> {
        self.running.keys().copied().collect()
    }

    /// Spawn scrcpy for a card. stdout/stderr lines are forwarded to
    /// `log_tx` as (card_id, line) so the UI log shows raw output.
    pub fn start(
        &mut self,
        card: &WindowCard,
        log_tx: Sender<(u64, String)>,
    ) -> Result<u32, String> {
        if card.kind == CardKind::Virtual
            && !self.version.map(|v| v.supports_new_display()).unwrap_or(false)
        {
            return Err(
                "当前 scrcpy 版本不支持 --new-display/--start-app（需 ≥ 3.0）。\
                 请使用内嵌的官方新版，或升级 PATH 中的 scrcpy。"
                    .into(),
            );
        }
        self.stop(card.id);
        let args = build_args(card, self.version);
        let mut cmd = Command::new(&self.scrcpy_exe);
        cmd.args(&args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }
        // scrcpy finds adb next to itself / via ADB env; point it at ours.
        if let Some(dir) = self.scrcpy_exe.parent() {
            let adb = dir.join("adb.exe");
            if adb.exists() {
                cmd.env("ADB", adb);
            }
        }
        let mut child = cmd
            .spawn()
            .map_err(|e| format!("启动 scrcpy 失败：{e}（路径 {}）", self.scrcpy_exe.display()))?;
        let pid = child.id();
        for stream in [child.stdout.take().map(|s| Box::new(s) as Box<dyn std::io::Read + Send>),
                       child.stderr.take().map(|s| Box::new(s) as Box<dyn std::io::Read + Send>)]
        {
            if let Some(stream) = stream {
                let tx = log_tx.clone();
                let id = card.id;
                std::thread::spawn(move || {
                    for line in BufReader::new(stream).lines() {
                        match line {
                            Ok(l) if !l.trim().is_empty() => {
                                let _ = tx.send((id, l));
                            }
                            _ => {}
                        }
                    }
                });
            }
        }
        self.running.insert(card.id, RunningProcess { child, pid });
        Ok(pid)
    }

    pub fn stop(&mut self, card_id: u64) -> bool {
        if let Some(mut proc) = self.running.remove(&card_id) {
            let _ = proc.child.kill();
            let _ = proc.child.wait();
            true
        } else {
            false
        }
    }

    /// Reap exited children; returns card ids whose process ended on its
    /// own (window closed by user, device unplugged, crash).
    pub fn poll_exited(&mut self) -> Vec<u64> {
        let mut exited = Vec::new();
        self.running.retain(|id, proc| match proc.child.try_wait() {
            Ok(Some(_)) => {
                exited.push(*id);
                false
            }
            Ok(None) => true,
            Err(_) => {
                exited.push(*id);
                false
            }
        });
        exited
    }

    pub fn kill_all(&mut self) {
        for (_, mut proc) in self.running.drain() {
            let _ = proc.child.kill();
            let _ = proc.child.wait();
        }
    }
}

impl Drop for ProcessManager {
    fn drop(&mut self) {
        self.kill_all();
    }
}

/// Fallback app launch for scrcpy < 3.0 (no --start-app): launch via
/// monkey on a specific display id when known.
pub fn launch_app_monkey(adb: &Adb, serial: &str, package: &str, display_id: Option<u32>) -> Result<String, String> {
    let mut args: Vec<String> = vec![
        "-s".into(),
        serial.into(),
        "shell".into(),
        "monkey".into(),
        "-p".into(),
        package.into(),
        "-c".into(),
        "android.intent.category.LAUNCHER".into(),
    ];
    if let Some(id) = display_id {
        args.push("--display".into());
        args.push(id.to_string());
    }
    args.push("1".into());
    let arg_refs: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
    let out = run_hidden(&adb.exe, &arg_refs).map_err(|e| format!("无法运行 adb：{e}"))?;
    Ok(format!("$ adb {}\n{}", args.join(" "), out.combined()))
}

/// Kill the adb server we may have started (called on app exit).
pub fn kill_adb_server(adb_exe: &PathBuf) {
    let _ = run_hidden(adb_exe, &["kill-server"]);
}
