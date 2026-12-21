//! On-device helper (own Java implementation, tools/helper/):
//! one dex pushed to /data/local/tmp, run via app_process with
//! shell identity. Modes: icons / lock / guard. The lock and
//! guard helpers stay resident: the PC keeps the adb shell
//! stream open (stdin EOF = stop) and forwards stdout log lines
//! to the UI. This replaces PC-side dumpsys guessing as the
//! primary virtual-display lock; display_pin remains the
//! fallback when the helper cannot start on a device.

use crate::device::Adb;
use std::collections::HashMap;
use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::Sender;

pub const HELPER_REMOTE: &str = "/data/local/tmp/scrcpy-gpui-helper.dex";
pub const ALLOW_REMOTE: &str = "/data/local/tmp/scrcpy-gpui-allow.txt";

static HELPER_DEX_B64: &str = include_str!("../tools/helper/helper.dex.b64");

pub fn decode_base64(text: &str) -> Option<Vec<u8>> {
    fn val(c: u8) -> Option<u32> {
        match c {
            b'A'..=b'Z' => Some((c - b'A') as u32),
            b'a'..=b'z' => Some((c - b'a' + 26) as u32),
            b'0'..=b'9' => Some((c - b'0' + 52) as u32),
            b'+' => Some(62),
            b'/' => Some(63),
            _ => None,
        }
    }
    let clean: Vec<u8> = text.bytes().filter(|c| !c.is_ascii_whitespace()).collect();
    let mut out = Vec::with_capacity(clean.len() * 3 / 4);
    for chunk in clean.chunks(4) {
        if chunk.len() < 2 {
            return None;
        }
        let mut acc: u32 = 0;
        let mut pad = 0;
        for &c in chunk {
            acc <<= 6;
            if c == b'=' {
                pad += 1;
            } else {
                acc |= val(c)?;
            }
        }
        acc <<= 6 * (4 - chunk.len());
        out.push((acc >> 16) as u8);
        if pad < 2 && chunk.len() > 2 {
            out.push((acc >> 8) as u8);
        }
        if pad < 1 && chunk.len() > 3 {
            out.push(acc as u8);
        }
    }
    Some(out)
}

pub fn helper_dex() -> Option<Vec<u8>> {
    decode_base64(HELPER_DEX_B64)
        .filter(|d| d.len() >= 100 && &d[..3] == b"dex")
}

/// Parse scrcpy's virtual-display announcement, e.g.
/// "[server] INFO: New display: 1080x1920/320 (id=37)".
pub fn parse_new_display_id(line: &str) -> Option<u32> {
    let pos = line.find("New display:")?;
    let rest = &line[pos..];
    let id_pos = rest.find("(id=")?;
    let digits: String = rest[id_pos + 4..]
        .chars()
        .take_while(|c| c.is_ascii_digit())
        .collect();
    digits.parse().ok()
}

/// One resident helper process (lock for a card, or the guard
/// for a device). Dropping/stopping closes stdin via kill of the
/// local adb process, which ends the shell stream; the helper
/// exits on stdin EOF.
pub struct HelperProc {
    child: Child,
}

impl HelperProc {
    pub fn is_alive(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }
    pub fn stop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.try_wait();
    }
}

impl Drop for HelperProc {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Push the helper dex to a device once (size-verified by
/// push_bytes). Caller caches which serials are done.
pub fn push_helper(adb: &Adb, serial: &str) -> Result<usize, String> {
    let dex = helper_dex().ok_or("内嵌 helper dex 缺失/无效")?;
    let len = dex.len();
    adb.push_bytes(serial, HELPER_REMOTE, &dex)?;
    Ok(len)
}

/// Spawn a resident helper mode. Stdout/stderr lines go to
/// `log_tx` as (card_id, line); card_id 0 = device guard.
pub fn spawn_helper(
    adb_exe: &PathBuf,
    serial: &str,
    mode_args: &[String],
    card_id: u64,
    log_tx: Sender<(u64, String)>,
) -> Result<HelperProc, String> {
    let cmdline = format!(
        "CLASSPATH={HELPER_REMOTE} app_process /system/bin com.scrcpygpui.Helper {}",
        mode_args.join(" ")
    );
    let mut cmd = Command::new(adb_exe);
    cmd.args(["-s", serial, "shell", &cmdline])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("启动设备端 helper 失败：{e}"))?;
    for stream in [
        child.stdout.take().map(|s| Box::new(s) as Box<dyn std::io::Read + Send>),
        child.stderr.take().map(|s| Box::new(s) as Box<dyn std::io::Read + Send>),
    ] {
        if let Some(stream) = stream {
            let tx = log_tx.clone();
            std::thread::spawn(move || {
                for line in BufReader::new(stream).lines() {
                    if let Ok(l) = line {
                        let l = l.trim().to_string();
                        if !l.is_empty() {
                            let _ = tx.send((card_id, l));
                        }
                    }
                }
            });
        }
    }
    Ok(HelperProc { child })
}

/// Resident helpers owned by the app: one lock per virtual card,
/// one guard per device, plus which devices already have the dex.
#[derive(Default)]
pub struct HelperManager {
    pub locks: HashMap<u64, HelperProc>,
    pub guards: HashMap<String, HelperProc>,
    pub pushed: std::collections::HashSet<String>,
    /// serial -> last allow-list content written (avoid rewrites).
    pub allow_written: HashMap<String, String>,
}

impl HelperManager {
    pub fn stop_lock(&mut self, card_id: u64) {
        if let Some(mut p) = self.locks.remove(&card_id) {
            // Reap off the UI thread (adb shell stream can be
            // slow to die; wait() must never stall tick).
            std::thread::spawn(move || {
                let _ = p.child.kill();
                let _ = p.child.wait();
            });
        }
    }
    pub fn stop_all(&mut self) {
        for (_, mut p) in self.locks.drain() {
            p.stop();
        }
        for (_, mut p) in self.guards.drain() {
            p.stop();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_new_display_id() {
        assert_eq!(
            parse_new_display_id(
                "[server] INFO: New display: 1080x1920/320 (id=37)"
            ),
            Some(37)
        );
        assert_eq!(parse_new_display_id("New display: (id=5)"), Some(5));
        assert_eq!(parse_new_display_id("unrelated (id=9)"), None);
        assert_eq!(parse_new_display_id("New display: no id"), None);
    }

    #[test]
    fn embedded_dex_decodes() {
        // The prebuilt dex is committed base64; it must decode to
        // a real dex or every helper mode silently degrades.
        let dex = helper_dex().expect("embedded helper dex");
        assert_eq!(&dex[..3], b"dex");
    }
}
