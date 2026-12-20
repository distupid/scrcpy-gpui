//! User-app discovery for the designated device.
//!
//! Package list: `adb -s <serial> shell pm list packages -3` (third-party
//! only), exactly as specified.
//!
//! Display names: `scrcpy -s <serial> --list-apps` (scrcpy >= 3.0) prints
//! " * App Name    package.name" lines, which gives real localized labels
//! without pulling APKs. If that is unavailable we fall back to a name
//! derived from the package id.
//!
//! Icons: there is no adb API for launcher icons. The real, working route
//! is: `pm path <pkg>` -> `adb pull` the base APK -> open it as a zip and
//! extract the highest-density `res/mipmap-*/ic_launcher*.png|webp` entry.
//! Adaptive-icon-only apps (XML foreground/background, no raster) and
//! split-APK resources may yield no raster; those keep the colored
//! initial-letter placeholder from the prototype. Results are cached under
//! `%LOCALAPPDATA%\ScrcpyGpuiManager\icons\<serial>\<package>.png` and are
//! never re-pulled while the cache file exists.

use crate::config::icon_cache_dir;
use crate::device::{run_hidden, Adb};
use std::collections::HashMap;
use std::io::Read;
use std::path::PathBuf;

#[derive(Debug, Clone)]
pub struct UserApp {
    pub name: String,
    pub package: String,
    pub icon_path: Option<PathBuf>,
    /// Deterministic placeholder color (prototype used per-app colors).
    pub color: u32,
}

fn placeholder_color(package: &str) -> u32 {
    const PALETTE: [u32; 12] = [
        0x1aad19, 0xe86a92, 0x3b78d6, 0x2f9be8, 0x1677ff, 0xe86a2a, 0x2a9d8f, 0xc62f2f,
        0x2f6fd0, 0xe03a4e, 0xc9a227, 0x5b6472,
    ];
    let mut hash: u32 = 2166136261;
    for b in package.bytes() {
        hash = (hash ^ b as u32).wrapping_mul(16777619);
    }
    PALETTE[(hash as usize) % PALETTE.len()]
}

fn fallback_name(package: &str) -> String {
    package
        .rsplit('.')
        .next()
        .filter(|s| !s.is_empty())
        .unwrap_or(package)
        .to_string()
}

/// Parse `pm list packages -3` output ("package:com.example" lines).
pub fn parse_pm_list(stdout: &str) -> Vec<String> {
    stdout
        .lines()
        .filter_map(|l| l.trim().strip_prefix("package:"))
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect()
}

/// Parse `scrcpy --list-apps` output into package -> display name.
/// Lines look like: ` * 微信                          com.tencent.mm`
/// (system apps use `-` instead of `*`).
pub fn parse_list_apps(stdout: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    for line in stdout.lines() {
        let line = line.trim();
        let Some(rest) = line
            .strip_prefix("* ")
            .or_else(|| line.strip_prefix("- "))
        else {
            continue;
        };
        let mut parts = rest.rsplitn(2, char::is_whitespace);
        let Some(package) = parts.next() else { continue };
        let Some(name) = parts.next() else { continue };
        let name = name.trim();
        if !name.is_empty() && package.contains('.') {
            map.insert(package.trim().to_string(), name.to_string());
        }
    }
    map
}

pub fn icon_cache_path(serial: &str, package: &str) -> PathBuf {
    let safe_serial: String = serial
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect();
    icon_cache_dir()
        .join(safe_serial)
        .join(format!("{package}.png"))
}

/// Fetch the user-app list (names + cached icon paths). Icon extraction for
/// cache misses happens in `ensure_icons`, which the UI runs in background.
pub fn fetch_user_apps(
    adb: &Adb,
    scrcpy_exe: &PathBuf,
    serial: &str,
) -> Result<(Vec<UserApp>, Vec<String>), String> {
    let mut log = vec![format!("$ adb -s {serial} shell pm list packages -3")];
    let out = adb.shell(serial, &["pm", "list", "packages", "-3"])?;
    if !out.success && out.stdout.trim().is_empty() {
        return Err(out.combined());
    }
    let packages = parse_pm_list(&out.stdout);

    log.push(format!("$ scrcpy -s {serial} --list-apps"));
    let names = run_hidden(scrcpy_exe, &["-s", serial, "--list-apps"])
        .map(|o| parse_list_apps(&o.stdout))
        .unwrap_or_default();
    if names.is_empty() {
        log.push("未能从 scrcpy --list-apps 获取应用名（需 scrcpy ≥ 3.0），暂用包名末段显示。".into());
    }

    let mut apps: Vec<UserApp> = packages
        .into_iter()
        .map(|package| {
            let icon = icon_cache_path(serial, &package);
            UserApp {
                name: names
                    .get(&package)
                    .cloned()
                    .unwrap_or_else(|| fallback_name(&package)),
                icon_path: icon.exists().then_some(icon),
                color: placeholder_color(&package),
                package,
            }
        })
        .collect();
    apps.sort_by(|a, b| a.name.cmp(&b.name));
    Ok((apps, log))
}

/// Extract a launcher raster from an APK (zip). Picks the largest
/// `ic_launcher*` png/webp under res/mipmap-* or res/drawable-*.
fn extract_icon_from_apk(apk: &PathBuf) -> Option<Vec<u8>> {
    let file = std::fs::File::open(apk).ok()?;
    let mut zip = zip::ZipArchive::new(file).ok()?;
    let mut best: Option<(u64, usize)> = None; // (size, index)
    for i in 0..zip.len() {
        let Ok(entry) = zip.by_index(i) else { continue };
        let name = entry.name().to_ascii_lowercase();
        let is_launcher = name.contains("ic_launcher")
            && (name.ends_with(".png") || name.ends_with(".webp"))
            && (name.contains("mipmap") || name.contains("drawable"));
        if is_launcher {
            let size = entry.size();
            if best.map(|(s, _)| size > s).unwrap_or(true) {
                best = Some((size, i));
            }
        }
    }
    let (_, index) = best?;
    let mut entry = zip.by_index(index).ok()?;
    let mut bytes = Vec::new();
    entry.read_to_end(&mut bytes).ok()?;
    (!bytes.is_empty()).then_some(bytes)
}

/// For each app missing a cached icon: pm path -> adb pull -> extract.
/// Returns (package, icon path) pairs that succeeded. Failures are silent
/// per-app (placeholder stays); the caller logs a summary count.
pub fn ensure_icons(adb: &Adb, serial: &str, apps: &[UserApp]) -> Vec<(String, PathBuf)> {
    let mut done = Vec::new();
    let tmp_dir = std::env::temp_dir().join("scrcpy-gpui-apks");
    let _ = std::fs::create_dir_all(&tmp_dir);
    for app in apps {
        if app.icon_path.is_some() {
            continue;
        }
        let cache = icon_cache_path(serial, &app.package);
        if cache.exists() {
            done.push((app.package.clone(), cache));
            continue;
        }
        let Ok(out) = adb.shell(serial, &["pm", "path", &app.package]) else {
            continue;
        };
        // First line is the base APK; split APKs follow.
        let Some(remote) = out
            .stdout
            .lines()
            .find_map(|l| l.trim().strip_prefix("package:"))
        else {
            continue;
        };
        let local_apk = tmp_dir.join(format!("{}.apk", app.package));
        if adb.pull(serial, remote.trim(), &local_apk).is_err() {
            continue;
        }
        if let Some(bytes) = extract_icon_from_apk(&local_apk) {
            if let Some(parent) = cache.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            if std::fs::write(&cache, bytes).is_ok() {
                done.push((app.package.clone(), cache));
            }
        }
        let _ = std::fs::remove_file(&local_apk);
    }
    done
}
