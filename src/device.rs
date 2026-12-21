//! adb device handling: discovery, WiFi connect/disconnect, wireless
//! debugging. Every device-scoped command carries `-s <serial>`.

use std::collections::HashMap;
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeviceState {
    Device,
    Unauthorized,
    Offline,
    Other(String),
}

impl DeviceState {
    pub fn label_zh(&self) -> &'static str {
        match self {
            DeviceState::Device => "已连接 · 可投屏",
            DeviceState::Unauthorized => "未授权 · 请在手机上点「允许 USB 调试」",
            DeviceState::Offline => "离线 · 请重新插拔或重连",
            DeviceState::Other(_) => "状态异常",
        }
    }
    pub fn usable(&self) -> bool {
        matches!(self, DeviceState::Device)
    }
}

#[derive(Debug, Clone)]
pub struct Device {
    pub serial: String,
    pub model: String,
    pub state: DeviceState,
    pub is_wifi: bool,
}

pub struct Adb {
    pub exe: PathBuf,
}

pub struct CmdOutput {
    pub success: bool,
    pub stdout: String,
    pub stderr: String,
}

impl CmdOutput {
    pub fn combined(&self) -> String {
        let mut s = self.stdout.trim().to_string();
        if !self.stderr.trim().is_empty() {
            if !s.is_empty() {
                s.push('\n');
            }
            s.push_str(self.stderr.trim());
        }
        s
    }
}

/// Run a command with no console window (CREATE_NO_WINDOW on Windows).
pub fn run_hidden(program: &PathBuf, args: &[&str]) -> std::io::Result<CmdOutput> {
    let mut cmd = Command::new(program);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let out = cmd.output()?;
    Ok(CmdOutput {
        success: out.status.success(),
        stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
    })
}

/// Like `run_hidden` but returns raw stdout bytes (for streaming an
/// APK into memory via `adb exec-out cat`, never touching disk).
pub fn run_hidden_bytes(program: &PathBuf, args: &[&str]) -> std::io::Result<Vec<u8>> {
    let mut cmd = Command::new(program);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let out = cmd.output()?;
    if out.status.success() {
        Ok(out.stdout)
    } else {
        Err(std::io::Error::other(format!(
            "exit {}",
            out.status.code().unwrap_or(-1)
        )))
    }
}

/// Like `run_hidden_bytes` but feeds `input` to stdin. Used to push
/// the embedded icon-helper dex to the phone
/// (`adb shell 'cat > /data/local/tmp/...'`) without creating any
/// file on the PC (single-file constraint; the phone-side temp dex
/// is user-approved and deleted after use).
pub fn run_hidden_stdin(
    program: &PathBuf,
    args: &[&str],
    input: &[u8],
) -> std::io::Result<CmdOutput> {
    let mut cmd = Command::new(program);
    cmd.args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let mut child = cmd.spawn()?;
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(input);
    }
    let out = child.wait_with_output()?;
    Ok(CmdOutput {
        success: out.status.success(),
        stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
    })
}

/// Device facts shown in the left column.
#[derive(Debug, Clone, Default)]
pub struct DeviceInfo {
    pub mem_total_kb: Option<u64>,
    pub mem_avail_kb: Option<u64>,
    pub storage_total_kb: Option<u64>,
    pub storage_avail_kb: Option<u64>,
    /// Clipboard text when readable; `clipboard_note` explains why
    /// not (Android 10+ restricts clipboard reads to the focused
    /// app / default IME, so shell usually cannot read it).
    pub clipboard: Option<String>,
    pub clipboard_note: String,
}

pub fn parse_meminfo(stdout: &str) -> (Option<u64>, Option<u64>) {
    let mut total = None;
    let mut avail = None;
    for line in stdout.lines() {
        let mut parts = line.split_whitespace();
        match (parts.next(), parts.next()) {
            (Some("MemTotal:"), Some(v)) => total = v.parse().ok(),
            (Some("MemAvailable:"), Some(v)) => avail = v.parse().ok(),
            _ => {}
        }
    }
    (total, avail)
}

/// Parse `df -k /data` (1K blocks): Filesystem 1K-blocks Used
/// Available Use% Mounted-on. Some ROMs print sizes with suffixes
/// when -k is ignored; those lines are rejected (None) rather than
/// misread.
pub fn parse_df_k(stdout: &str) -> (Option<u64>, Option<u64>) {
    for line in stdout.lines().skip(1) {
        let fields: Vec<&str> = line.split_whitespace().collect();
        if fields.len() >= 4 {
            if let (Ok(total), Ok(avail)) =
                (fields[1].parse::<u64>(), fields[3].parse::<u64>())
            {
                return (Some(total), Some(avail));
            }
        }
    }
    (None, None)
}

/// Parse `ps -A -o NAME,RSS` into package -> summed RSS (KB),
/// process suffixes (`:push`) folded into the base package.
pub fn parse_ps_rss(stdout: &str) -> HashMap<String, u64> {
    let mut map: HashMap<String, u64> = HashMap::new();
    for line in stdout.lines().skip(1) {
        let mut parts = line.split_whitespace();
        let (Some(name), Some(rss)) = (parts.next(), parts.next()) else {
            continue;
        };
        let Ok(rss_kb) = rss.parse::<u64>() else {
            continue;
        };
        let base = name.split(':').next().unwrap_or(name);
        if base.contains('.')
            && base
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '_')
        {
            *map.entry(base.to_string()).or_insert(0) += rss_kb;
        }
    }
    map
}

/// Human size from KB: "7.8 GB" / "512 MB".
pub fn fmt_kb(kb: u64) -> String {
    if kb >= 1024 * 1024 {
        format!("{:.1} GB", kb as f64 / (1024.0 * 1024.0))
    } else if kb >= 1024 {
        format!("{} MB", kb / 1024)
    } else {
        format!("{kb} KB")
    }
}

/// Translate common adb/scrcpy failures into a Chinese hint. The raw output
/// is always shown in the log as well; this is only the friendly summary.
pub fn explain_error_zh(raw: &str) -> Option<&'static str> {
    let r = raw.to_ascii_lowercase();
    if r.contains("unauthorized") {
        Some("设备未授权：请解锁手机，在弹窗中点「允许 USB 调试」后刷新。")
    } else if r.contains("device not found") || r.contains("no devices") {
        Some("未找到设备：检查 USB 线/调试开关，或 WiFi 是否同一局域网。")
    } else if r.contains("cannot connect") || r.contains("connection refused") || r.contains("timed out") {
        Some("连接失败：确认手机 IP 与端口（默认 5555）、同一局域网、无线调试已开启。")
    } else if r.contains("already in use") || r.contains("address already") {
        Some("端口冲突：该端口已被占用，换一个端口或先断开旧连接。")
    } else if r.contains("offline") {
        Some("设备离线：重新插拔 USB，或执行 adb disconnect 后重连。")
    } else {
        None
    }
}

impl Adb {
    pub fn new(exe: PathBuf) -> Self {
        Self { exe }
    }

    fn run(&self, args: &[&str]) -> std::io::Result<CmdOutput> {
        run_hidden(&self.exe, args)
    }

    pub fn version(&self) -> Option<String> {
        let out = self.run(&["version"]).ok()?;
        out.stdout.lines().next().map(|s| s.trim().to_string())
    }

    /// `adb devices -l` -> devices with model names.
    pub fn list_devices(&self) -> Result<Vec<Device>, String> {
        let out = self
            .run(&["devices", "-l"])
            .map_err(|e| format!("无法运行 adb：{e}"))?;
        let mut devices = Vec::new();
        for line in out.stdout.lines().skip(1) {
            let line = line.trim();
            if line.is_empty() || line.starts_with('*') {
                continue;
            }
            let mut parts = line.split_whitespace();
            let Some(serial) = parts.next() else { continue };
            let Some(state_raw) = parts.next() else { continue };
            let state = match state_raw {
                "device" => DeviceState::Device,
                "unauthorized" => DeviceState::Unauthorized,
                "offline" => DeviceState::Offline,
                other => DeviceState::Other(other.to_string()),
            };
            let mut model = String::new();
            for part in parts {
                if let Some(m) = part.strip_prefix("model:") {
                    model = m.replace('_', " ");
                }
            }
            if model.is_empty() {
                model = serial.to_string();
            }
            devices.push(Device {
                is_wifi: serial.contains(':'),
                serial: serial.to_string(),
                model,
                state,
            });
        }
        Ok(devices)
    }

    pub fn connect(&self, addr: &str) -> Result<String, String> {
        let out = self
            .run(&["connect", addr])
            .map_err(|e| format!("无法运行 adb：{e}"))?;
        let text = out.combined();
        if text.contains("connected to") || text.contains("already connected") {
            Ok(text)
        } else {
            Err(text)
        }
    }

    pub fn disconnect(&self, addr: &str) -> Result<String, String> {
        let out = self
            .run(&["disconnect", addr])
            .map_err(|e| format!("无法运行 adb：{e}"))?;
        Ok(out.combined())
    }

    /// `adb -s <serial> tcpip 5555`, then read the phone's wlan0 IPv4 and
    /// `adb connect <ip>:5555`. Returns the connected address.
    pub fn enable_wireless(&self, serial: &str, port: u16) -> Result<(String, Vec<String>), String> {
        let mut log = Vec::new();
        let port_s = port.to_string();
        log.push(format!("$ adb -s {serial} tcpip {port}"));
        let out = self
            .run(&["-s", serial, "tcpip", &port_s])
            .map_err(|e| format!("无法运行 adb：{e}"))?;
        log.push(out.combined());
        // adbd restarts; give it a moment before querying the IP.
        std::thread::sleep(std::time::Duration::from_millis(1200));
        let ip = self.device_ip(serial).ok_or_else(|| {
            "未能自动获取手机 IP：请在手机 WiFi 设置中查看 IP 后手动连接。".to_string()
        })?;
        let addr = format!("{ip}:{port}");
        log.push(format!("$ adb connect {addr}"));
        match self.connect(&addr) {
            Ok(text) => {
                log.push(text);
                Ok((addr, log))
            }
            Err(text) => {
                log.push(text.clone());
                Err(text)
            }
        }
    }

    pub fn device_ip(&self, serial: &str) -> Option<String> {
        // Prefer `ip route` (src field), fall back to ifconfig wlan0.
        if let Ok(out) = self.run(&["-s", serial, "shell", "ip", "route"]) {
            for line in out.stdout.lines() {
                if line.contains("wlan") {
                    let fields: Vec<&str> = line.split_whitespace().collect();
                    if let Some(pos) = fields.iter().position(|f| *f == "src") {
                        if let Some(ip) = fields.get(pos + 1) {
                            return Some(ip.to_string());
                        }
                    }
                }
            }
        }
        if let Ok(out) = self.run(&["-s", serial, "shell", "ifconfig", "wlan0"]) {
            for token in out.stdout.split_whitespace() {
                if let Some(ip) = token.strip_prefix("addr:") {
                    return Some(ip.to_string());
                }
                if token.chars().filter(|c| *c == '.').count() == 3
                    && token.chars().all(|c| c.is_ascii_digit() || c == '.')
                {
                    return Some(token.to_string());
                }
            }
        }
        None
    }

    pub fn shell(&self, serial: &str, args: &[&str]) -> Result<CmdOutput, String> {
        let mut full: Vec<&str> = vec!["-s", serial, "shell"];
        full.extend_from_slice(args);
        self.run(&full).map_err(|e| format!("无法运行 adb：{e}"))
    }

    /// Stream a device file into memory (`adb exec-out cat`): no
    /// local file is created, unlike `adb pull`.
    pub fn exec_out_cat(&self, serial: &str, remote: &str) -> Result<Vec<u8>, String> {
        run_hidden_bytes(&self.exe, &["-s", serial, "exec-out", "cat", remote])
            .map_err(|e| format!("无法读取设备文件 {remote}：{e}"))
    }

    /// Push in-memory bytes to a phone path via stdin
    /// (`adb shell 'cat > <remote>'`): no PC file is created.
    pub fn push_bytes(&self, serial: &str, remote: &str, bytes: &[u8]) -> Result<(), String> {
        let cmd = format!("cat > {remote} && chmod 644 {remote}");
        let out = run_hidden_stdin(&self.exe, &["-s", serial, "shell", &cmd], bytes)
            .map_err(|e| format!("推送临时文件到手机失败：{e}"))?;
        if out.success {
            Ok(())
        } else {
            Err(format!("推送临时文件到手机失败：{}", out.combined()))
        }
    }

    /// Run a shell command line and capture raw stdout bytes
    /// (`adb exec-out <cmdline>`), for the icon-helper dex protocol.
    pub fn exec_out_cmd(&self, serial: &str, cmdline: &str) -> Result<Vec<u8>, String> {
        run_hidden_bytes(&self.exe, &["-s", serial, "exec-out", cmdline])
            .map_err(|e| format!("设备命令执行失败：{e}"))
    }

    /// Total/available RAM, /data storage, and clipboard text for
    /// the left column. Clipboard: try the ROM shell interfaces;
    /// Android 10+ normally blocks shell clipboard reads, in which
    /// case the note says so honestly instead of faking content.
    pub fn device_info(&self, serial: &str) -> DeviceInfo {
        let mut info = DeviceInfo::default();
        if let Ok(out) = self.shell(serial, &["cat", "/proc/meminfo"]) {
            let (total, avail) = parse_meminfo(&out.stdout);
            info.mem_total_kb = total;
            info.mem_avail_kb = avail;
        }
        if let Ok(out) = self.shell(serial, &["df", "-k", "/data"]) {
            let (total, avail) = parse_df_k(&out.stdout);
            info.storage_total_kb = total;
            info.storage_avail_kb = avail;
        }
        // Clipboard attempts, most standard first. `cmd clipboard`
        // exists on some builds; `service call clipboard` needs
        // parcel marshalling and is not attempted.
        let mut note = "系统限制无法读取（Android 10+ 剪切板仅前台 App/默认输入法可读）";
        for args in [
            vec!["cmd", "clipboard", "get"],
            vec!["cmd", "clipboard", "get-primary-clip"],
        ] {
            if let Ok(out) = self.shell(serial, &args) {
                let text = out.stdout.trim().to_string();
                let lower = text.to_ascii_lowercase();
                if out.success
                    && !text.is_empty()
                    && !lower.contains("unknown")
                    && !lower.contains("exception")
                    && !lower.contains("no shell command")
                {
                    info.clipboard = Some(text);
                    note = "";
                    break;
                }
            }
        }
        if info.clipboard.is_none() {
            // Distinguish "empty clipboard" from "blocked" only
            // when a command clearly succeeded with no content.
            info.clipboard_note = note.to_string();
        }
        info
    }

    /// package -> RSS KB for live processes (`ps -A -o NAME,RSS`).
    pub fn process_memory_kb(&self, serial: &str) -> HashMap<String, u64> {
        self.shell(serial, &["ps", "-A", "-o", "NAME,RSS"])
            .map(|out| parse_ps_rss(&out.stdout))
            .unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_meminfo_df_and_ps_rss() {
        let (total, avail) = parse_meminfo(
            "MemTotal:        7845212 kB\nMemFree:          123456 kB\nMemAvailable:    3456789 kB\n",
        );
        assert_eq!(total, Some(7845212));
        assert_eq!(avail, Some(3456789));
        let (total, avail) = parse_df_k(
            "Filesystem     1K-blocks     Used Available Use% Mounted on\n/dev/block/dm-1  113000000 60000000  53000000  54% /data\n",
        );
        assert_eq!(total, Some(113000000));
        assert_eq!(avail, Some(53000000));
        let rss = parse_ps_rss(
            "NAME RSS\ncom.example.video 204800\ncom.example.video:push 51200\nsystem_server 999999\n",
        );
        assert_eq!(rss.get("com.example.video"), Some(&256000));
        assert!(!rss.contains_key("system_server"));
        assert_eq!(fmt_kb(8 * 1024 * 1024), "8.0 GB");
        assert_eq!(fmt_kb(512 * 1024), "512 MB");
    }
}
