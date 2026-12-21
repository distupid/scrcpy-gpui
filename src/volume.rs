//! Phone-side media volume via `adb shell media volume`.
//!
//! The old WASAPI route enumerated Windows audio sessions per
//! scrcpy PID (fragile: sessions appear late, endpoints vary,
//! expired sessions aborted batches). The phone's media stream
//! (stream 3) is what scrcpy forwards, so setting it directly is
//! one adb command and applies to every cast window of that
//! device at once — exactly the global-lock semantics.
//! Per-window volume no longer exists; the UI slider is the
//! device media volume.

use crate::device::Adb;
use std::collections::HashMap;
use std::sync::Mutex;

/// serial -> max media volume index (queried once, cached).
static MAX_CACHE: Mutex<Option<HashMap<String, u32>>> = Mutex::new(None);

/// Parse the max index out of `media volume --stream 3 --get`
/// output, whose wording varies by Android version, e.g.
/// "volume is 10 in range [0..15]". None when no range present.
pub fn parse_volume_max(text: &str) -> Option<u32> {
    for marker in ["..", "max"] {
        let mut search = text;
        while let Some(pos) = search.find(marker) {
            let rest = &search[pos + marker.len()..];
            let digits: String = rest
                .trim_start_matches(|c: char| !c.is_ascii_digit())
                .chars()
                .take_while(|c| c.is_ascii_digit())
                .collect();
            if let Ok(v) = digits.parse::<u32>() {
                if (1..=100).contains(&v) {
                    return Some(v);
                }
            }
            search = &search[pos + marker.len()..];
        }
    }
    None
}

fn max_index(adb: &Adb, serial: &str) -> u32 {
    if let Ok(slot) = MAX_CACHE.lock() {
        if let Some(v) = slot.as_ref().and_then(|m| m.get(serial)) {
            return *v;
        }
    }
    let queried = adb
        .shell(serial, &["media", "volume", "--stream", "3", "--get"])
        .ok()
        .and_then(|out| parse_volume_max(&out.combined()));
    // 15 is the classic AOSP media max; fallback only.
    let max = queried.unwrap_or(15);
    if let Ok(mut slot) = MAX_CACHE.lock() {
        slot.get_or_insert_with(HashMap::new)
            .insert(serial.to_string(), max);
    }
    max
}

/// Set one device's media volume from a 0-100 percentage.
pub fn set_phone_volume(adb: &Adb, serial: &str, percent: u8) -> Result<String, String> {
    let max = max_index(adb, serial);
    let index = (percent.min(100) as u32 * max + 50) / 100;
    let out = adb.shell(
        serial,
        &["media", "volume", "--stream", "3", "--set", &index.to_string()],
    )?;
    if out.success || out.combined().to_lowercase().contains("volume") {
        Ok(format!(
            "手机媒体音量已设为 {percent}%（index {index}/{max}，设备 {serial}）"
        ))
    } else {
        Err(format!("设置手机媒体音量失败：{}", out.combined()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_volume_max_variants() {
        assert_eq!(parse_volume_max("volume is 10 in range [0..15]"), Some(15));
        assert_eq!(parse_volume_max("max: 25"), Some(25));
        assert_eq!(parse_volume_max("Volume index is 10"), None);
        assert_eq!(parse_volume_max(""), None);
    }
}
