//! adb device handling: discovery, WiFi connect/disconnect, wireless
//! debugging. Every device-scoped command carries `-s <serial>`.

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
}
