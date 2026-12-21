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
//! Icons: primary route is the embedded icon-helper dex
//! (`tools/icon-helper/`, source + reproducible build script there):
//! pushed to the phone's `/data/local/tmp` (user-approved temp file,
//! deleted after use) and run via `app_process`, it asks
//! PackageManager for the system-rendered icon (adaptive/themed
//! included) and streams PNGs back over stdout into memory.
//! Fallback for anything the dex misses: the APK is streamed into
//! memory (`adb exec-out cat`, no `adb pull`), opened as a zip from
//! a `Cursor`. Either way icons live only as in-memory
//! `Arc<gpui::Image>` (session cache); no PC file is created.
//! Fallback selection:
//! 1. a full raster `ic_launcher` / `ic_launcher_round` png/webp;
//! 2. adaptive-icon foreground+background rasters composited in
//!    memory (108dp layers, center 72dp crop, like the launcher);
//! 3. foreground alone, center-cropped;
//! 4. any other launcher raster (e.g. monochrome).
//! Vector-drawable (XML) foregrounds cannot be rasterized by the
//! fallback; the dex route covers them. Remaining misses keep the
//! colored initial-letter placeholder.

use crate::device::{run_hidden, Adb};
use gpui::{Image, ImageFormat};
use std::collections::HashMap;
use std::io::{Cursor, Read};
use std::path::PathBuf;
use std::sync::Arc;

#[derive(Debug, Clone)]
pub struct UserApp {
    pub name: String,
    pub package: String,
    /// In-memory icon (never a file path).
    pub icon: Option<Arc<Image>>,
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

/// Fetch the user-app list (names; icons start empty and are filled
/// from the in-memory cache / `ensure_icons` by the UI).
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
        .map(|package| UserApp {
            name: names
                .get(&package)
                .cloned()
                .unwrap_or_else(|| fallback_name(&package)),
            icon: None,
            color: placeholder_color(&package),
            package,
        })
        .collect();
    apps.sort_by(|a, b| a.name.cmp(&b.name));
    Ok((apps, log))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Layer {
    Round,
    Full,
    Foreground,
    Background,
    Other,
}

fn classify(entry_name: &str) -> Option<Layer> {
    let name = entry_name.to_ascii_lowercase();
    if !(name.ends_with(".png") || name.ends_with(".webp")) {
        return None;
    }
    if !(name.contains("mipmap") || name.contains("drawable")) || !name.contains("launcher") {
        return None;
    }
    let file = name.rsplit('/').next().unwrap_or(&name);
    let stem = file
        .strip_suffix(".png")
        .or_else(|| file.strip_suffix(".webp"))
        .unwrap_or(file);
    Some(if stem == "ic_launcher_round" {
        Layer::Round
    } else if stem == "ic_launcher" {
        Layer::Full
    } else if stem.ends_with("_foreground") {
        Layer::Foreground
    } else if stem.ends_with("_background") {
        Layer::Background
    } else {
        Layer::Other
    })
}

/// Density-directory rank: explicit order (xxxhdpi highest)
/// instead of guessing from compressed file size, which a
/// detailed low-density PNG can win over a flat high-density one.
fn density_rank(entry_name: &str) -> u32 {
    let name = entry_name.to_ascii_lowercase();
    for (tag, rank) in [
        ("xxxhdpi", 6),
        ("xxhdpi", 5),
        ("xhdpi", 4),
        ("hdpi", 3),
        ("mdpi", 2),
        ("ldpi", 1),
        ("anydpi", 0),
    ] {
        if name.contains(tag) {
            return rank;
        }
    }
    0
}

/// Normalize an extracted icon to a fixed 192x192 PNG (same size
/// the dex route returns), so the UI never rescales per-app and
/// the memory cache holds uniform images. Undecodable bytes are
/// passed through raw rather than dropped.
fn normalize_icon(bytes: Vec<u8>, entry_name: &str) -> Arc<Image> {
    if let Ok(img) = image::load_from_memory(&bytes) {
        let resized = image::imageops::resize(
            &img.to_rgba8(),
            192,
            192,
            image::imageops::FilterType::Triangle,
        );
        let mut png = Cursor::new(Vec::new());
        if resized.write_to(&mut png, image::ImageFormat::Png).is_ok() {
            return Arc::new(Image::from_bytes(ImageFormat::PNG, png.into_inner()));
        }
    }
    raster_image(bytes, entry_name)
}

fn read_entry(zip: &mut zip::ZipArchive<Cursor<&[u8]>>, index: usize) -> Option<Vec<u8>> {
    let mut entry = zip.by_index(index).ok()?;
    let mut bytes = Vec::new();
    entry.read_to_end(&mut bytes).ok()?;
    (!bytes.is_empty()).then_some(bytes)
}

fn raster_image(bytes: Vec<u8>, entry_name: &str) -> Arc<Image> {
    let format = if entry_name.to_ascii_lowercase().ends_with(".webp") {
        ImageFormat::WEBP
    } else {
        ImageFormat::PNG
    };
    Arc::new(Image::from_bytes(format, bytes))
}

/// Composite adaptive-icon layers in memory: background under
/// foreground, then crop the center 72/108 (the launcher viewport).
/// With no background, the foreground alone is center-cropped.
fn composite_adaptive(fg: &[u8], bg: Option<&[u8]>) -> Option<Arc<Image>> {
    let fg_img = image::load_from_memory(fg).ok()?.to_rgba8();
    let (w, h) = fg_img.dimensions();
    if w == 0 || h == 0 {
        return None;
    }
    let mut canvas = match bg {
        Some(bg_bytes) => {
            let bg_img = image::load_from_memory(bg_bytes).ok()?;
            image::imageops::resize(&bg_img.to_rgba8(), w, h, image::imageops::FilterType::Triangle)
        }
        None => image::RgbaImage::new(w, h),
    };
    image::imageops::overlay(&mut canvas, &fg_img, 0, 0);
    let inset_x = w * 18 / 108;
    let inset_y = h * 18 / 108;
    let cropped = image::imageops::crop_imm(
        &canvas,
        inset_x,
        inset_y,
        w.saturating_sub(inset_x * 2).max(1),
        h.saturating_sub(inset_y * 2).max(1),
    )
    .to_image();
    let cropped = image::imageops::resize(
        &cropped,
        192,
        192,
        image::imageops::FilterType::Triangle,
    );
    let mut png = Cursor::new(Vec::new());
    cropped
        .write_to(&mut png, image::ImageFormat::Png)
        .ok()?;
    Some(Arc::new(Image::from_bytes(
        ImageFormat::PNG,
        png.into_inner(),
    )))
}

/// Extract a launcher icon from APK bytes held in memory.
fn extract_icon_from_apk(apk: &[u8]) -> Option<Arc<Image>> {
    let mut zip = zip::ZipArchive::new(Cursor::new(apk)).ok()?;
    // Best entry per layer: density directory first
    // (xxxhdpi > xxhdpi > ... > anydpi), file size as tiebreak.
    let mut best: HashMap<&'static str, (u32, u64, usize, String)> = HashMap::new();
    for i in 0..zip.len() {
        let Ok(entry) = zip.by_index(i) else { continue };
        let Some(layer) = classify(entry.name()) else {
            continue;
        };
        let key = match layer {
            Layer::Round => "round",
            Layer::Full => "full",
            Layer::Foreground => "fg",
            Layer::Background => "bg",
            Layer::Other => "other",
        };
        let size = entry.size();
        let rank = density_rank(entry.name());
        let name = entry.name().to_string();
        let slot = best.entry(key).or_insert((0, 0, i, name.clone()));
        if (rank, size) > (slot.0, slot.1) {
            *slot = (rank, size, i, name);
        }
    }
    // Priority: round > launcher > adaptive composite > other.
    for key in ["round", "full"] {
        if let Some((_, _, index, name)) = best.get(key) {
            let bytes = read_entry(&mut zip, *index)?;
            return Some(normalize_icon(bytes, name));
        }
    }
    if let Some((_, _, fg_index, _)) = best.get("fg") {
        let fg = read_entry(&mut zip, *fg_index)?;
        let bg = best
            .get("bg")
            .and_then(|(_, _, bg_index, _)| read_entry(&mut zip, *bg_index));
        if let Some(icon) = composite_adaptive(&fg, bg.as_deref()) {
            return Some(icon);
        }
    }
    if let Some((_, _, index, name)) = best.get("other") {
        let bytes = read_entry(&mut zip, *index)?;
        return Some(normalize_icon(bytes, name));
    }
    None
}

/// For each app missing an icon: `pm path` -> stream each APK (base
/// first, then splits) into memory -> extract. Returns
/// (package, in-memory icon) pairs. No file is created anywhere;
/// failures are silent per-app (placeholder stays).
pub fn ensure_icons(adb: &Adb, serial: &str, apps: &[UserApp]) -> Vec<(String, Arc<Image>)> {
    let mut done = Vec::new();
    for app in apps {
        if app.icon.is_some() {
            continue;
        }
        let Ok(out) = adb.shell(serial, &["pm", "path", &app.package]) else {
            continue;
        };
        for remote in out
            .stdout
            .lines()
            .filter_map(|l| l.trim().strip_prefix("package:"))
        {
            let Ok(apk) = adb.exec_out_cat(serial, remote.trim()) else {
                continue;
            };
            if let Some(icon) = extract_icon_from_apk(&apk) {
                done.push((app.package.clone(), icon));
                break;
            }
        }
    }
    done
}

/// Prebuilt icon-helper dex embedded in the exe (source and
/// reproducible build: tools/icon-helper/). Stored base64 in the
/// repo (the GitHub snapshot push is UTF-8 only, so the binary dex
/// itself cannot be committed through it; `build.sh` regenerates
/// both). Decoded in memory at runtime, pushed to the phone temp
/// dir, deleted after use.
static ICON_HELPER_DEX_B64: &str =
    include_str!("../tools/icon-helper/icon-helper.dex.b64");

fn decode_base64(text: &str) -> Option<Vec<u8>> {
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
const ICON_HELPER_REMOTE: &str = "/data/local/tmp/scrcpy-gpui-icons.dex";

/// Parse the icon-helper stdout protocol:
/// magic "SGPI", i32 version, i32 count, then per icon
/// writeUTF(package), i32 png_len, png bytes (big-endian, Java
/// DataOutputStream). Anything malformed yields what parsed so far.
pub fn parse_icon_protocol(bytes: &[u8]) -> Vec<(String, Arc<Image>)> {
    let mut out = Vec::new();
    // Tolerate leading noise (some ROMs/app_process print warnings
    // to stdout before main runs): start at the magic if present.
    let mut pos = bytes
        .windows(4)
        .position(|w| w == b"SGPI")
        .unwrap_or(0);
    let take = |pos: &mut usize, n: usize| -> Option<&[u8]> {
        let slice = bytes.get(*pos..*pos + n)?;
        *pos += n;
        Some(slice)
    };
    let Some(magic) = take(&mut pos, 4) else { return out };
    if magic != b"SGPI" {
        return out;
    }
    let Some(ver) = take(&mut pos, 4) else { return out };
    if i32::from_be_bytes(ver.try_into().unwrap()) != 1 {
        return out;
    }
    let Some(count) = take(&mut pos, 4) else { return out };
    let count = i32::from_be_bytes(count.try_into().unwrap()).max(0) as usize;
    for _ in 0..count {
        let Some(len) = take(&mut pos, 2) else { break };
        let name_len = u16::from_be_bytes(len.try_into().unwrap()) as usize;
        let Some(name) = take(&mut pos, name_len) else { break };
        let Ok(package) = std::str::from_utf8(name) else { break };
        let package = package.to_string();
        let Some(len) = take(&mut pos, 4) else { break };
        let png_len = i32::from_be_bytes(len.try_into().unwrap());
        if png_len <= 0 {
            continue;
        }
        let Some(png) = take(&mut pos, png_len as usize) else { break };
        out.push((
            package,
            Arc::new(Image::from_bytes(ImageFormat::PNG, png.to_vec())),
        ));
    }
    out
}

/// Icons via the on-device dex helper: push dex (stdin stream, no
/// PC file), run with app_process, parse stdout, delete the phone
/// temp file. Always returns diagnostic log lines (push result,
/// exit code, stdout/stderr sizes, icon count) so a failure is
/// visible in the UI log instead of silently falling back — the
/// old version discarded stderr/exit code and a corrupt dex push
/// (binary stdin through `adb shell`) failed invisibly.
pub fn ensure_icons_dex(
    adb: &Adb,
    serial: &str,
    packages: &[String],
) -> (Vec<(String, Arc<Image>)>, Vec<String>) {
    let mut log = Vec::new();
    if packages.is_empty() {
        return (Vec::new(), log);
    }
    let Some(dex) = decode_base64(ICON_HELPER_DEX_B64)
        .filter(|d| d.len() >= 100 && &d[..3] == b"dex")
    else {
        log.push("图标 dex：内嵌 dex 缺失/无效，改用拉 APK 提取图标".into());
        return (Vec::new(), log);
    };
    if let Err(e) = adb.push_bytes(serial, ICON_HELPER_REMOTE, &dex) {
        log.push(format!("图标 dex：推送失败（{e}），改用拉 APK 提取图标"));
        return (Vec::new(), log);
    }
    log.push(format!(
        "图标 dex：已推送 {} 字节到手机 {}（大小已校验），app_process 执行中…",
        dex.len(),
        ICON_HELPER_REMOTE
    ));
    // No package args: helper exports every non-system package.
    // Passing 100+ package names makes a very long shell command
    // line that some ROMs truncate; exporting all is one short,
    // fixed command and we keep only the packages we asked for.
    let cmdline = format!(
        "CLASSPATH={ICON_HELPER_REMOTE} app_process /system/bin com.scrcpygpui.IconHelper"
    );
    let result = adb.exec_out_cmd(serial, &cmdline);
    // Always remove the phone temp file, success or failure.
    let _ = adb.shell(serial, &["rm", "-f", ICON_HELPER_REMOTE]);
    let raw = match result {
        Ok(raw) => raw,
        Err(e) => {
            log.push(format!("图标 dex：执行失败（{e}），改用拉 APK 提取图标"));
            return (Vec::new(), log);
        }
    };
    let wanted: std::collections::HashSet<&str> =
        packages.iter().map(|p| p.as_str()).collect();
    let icons: Vec<(String, Arc<Image>)> = parse_icon_protocol(&raw.stdout)
        .into_iter()
        .filter(|(pkg, _)| wanted.contains(pkg.as_str()))
        .collect();
    let stderr_tail: String = raw
        .stderr
        .lines()
        .rev()
        .take(3)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect::<Vec<_>>()
        .join(" | ");
    log.push(format!(
        "图标 dex：退出码 {}，stdout {} 字节，解析到 {} 个图标{}",
        raw.code.map(|c| c.to_string()).unwrap_or_else(|| "?".into()),
        raw.stdout.len(),
        icons.len(),
        if stderr_tail.trim().is_empty() {
            String::new()
        } else {
            format!("，stderr: {}", stderr_tail.trim())
        }
    ));
    if icons.is_empty() {
        log.push("图标 dex：未返回图标，改用拉 APK 提取图标".into());
    }
    (icons, log)
}

/// All missing icons: dex first (system-rendered, fast), APK
/// extraction fallback for the rest. Returns (icons, log lines).
pub fn ensure_icons_all(
    adb: &Adb,
    serial: &str,
    apps: &[UserApp],
) -> (Vec<(String, Arc<Image>)>, Vec<String>) {
    let missing: Vec<UserApp> = apps.iter().filter(|a| a.icon.is_none()).cloned().collect();
    if missing.is_empty() {
        return (Vec::new(), Vec::new());
    }
    let mut log = Vec::new();
    let packages: Vec<String> = missing.iter().map(|a| a.package.clone()).collect();
    let (icons, dex_log) = ensure_icons_dex(adb, serial, &packages);
    log.extend(dex_log);
    let mut done = icons;
    let have: std::collections::HashSet<&str> =
        done.iter().map(|(p, _)| p.as_str()).collect();
    let rest: Vec<UserApp> = missing
        .into_iter()
        .filter(|a| !have.contains(a.package.as_str()))
        .collect();
    if !rest.is_empty() {
        let fallback = ensure_icons(adb, serial, &rest);
        if !fallback.is_empty() {
            log.push(format!("拉 APK 补提取 {} 个图标", fallback.len()));
        }
        done.extend(fallback);
    }
    (done, log)
}

/// Recent-use order from the device, most recent first.
/// Sources, merged: `dumpsys usagestats` lastTimeUsed per package
/// (needs usage-access on some ROMs; shell often can read it),
/// then `dumpsys activity recents` task order. Empty when both
/// are unreadable — caller falls back to this tool's launch record.
pub fn fetch_recent_order(adb: &Adb, serial: &str) -> Vec<String> {
    let mut order: Vec<String> = Vec::new();
    if let Ok(out) = adb.shell(serial, &["dumpsys", "usagestats"]) {
        order = parse_usagestats(&out.stdout);
    }
    if let Ok(out) = adb.shell(serial, &["dumpsys", "activity", "recents"]) {
        for pkg in parse_recents(&out.stdout) {
            if !order.contains(&pkg) {
                order.push(pkg);
            }
        }
    }
    order
}

/// Parse usagestats: entries like
/// `package=com.example lastTimeUsed="2026-12-21 08:00:00"` or
/// `lastTimeUsed=1766000000000`. Sorted by lastTimeUsed desc;
/// string timestamps sort lexicographically in the same format.
pub fn parse_usagestats(stdout: &str) -> Vec<String> {
    let mut entries: Vec<(String, String)> = Vec::new(); // (last_used, package)
    for line in stdout.lines() {
        let Some(pkg_pos) = line.find("package=") else { continue };
        let rest = &line[pkg_pos + "package=".len()..];
        let package: String = rest
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '.' || *c == '_')
            .collect();
        if !package.contains('.') {
            continue;
        }
        let Some(used_pos) = line.find("lastTimeUsed=") else { continue };
        let used_rest = &line[used_pos + "lastTimeUsed=".len()..];
        let used: String = used_rest
            .trim_start_matches('"')
            .chars()
            .take_while(|c| *c != '"' && *c != '}')
            .collect();
        let used = used.trim().to_string();
        if used.is_empty() || used == "0" {
            continue;
        }
        match entries.iter_mut().find(|(_, p)| *p == package) {
            Some(slot) => {
                if used > slot.0 {
                    slot.0 = used;
                }
            }
            None => entries.push((used, package)),
        }
    }
    entries.sort_by(|a, b| b.0.cmp(&a.0));
    entries.into_iter().map(|(_, p)| p).collect()
}

/// Parse recents: `Intent { ... cmp=com.example/.Main ... }` /
/// `realActivity=com.example/.Main` in task order (most recent
/// task first as printed).
pub fn parse_recents(stdout: &str) -> Vec<String> {
    let mut order: Vec<String> = Vec::new();
    for line in stdout.lines() {
        for key in ["cmp=", "realActivity=", "baseIntent="] {
            let Some(pos) = line.find(key) else { continue };
            let rest = &line[pos + key.len()..];
            let Some(slash) = rest.find('/') else { continue };
            let package = &rest[..slash];
            let package = package.trim_matches(|c: char| !c.is_ascii_alphanumeric() && c != '.' && c != '_');
            if package.contains('.') && !order.iter().any(|p| p == package) {
                order.push(package.to_string());
            }
            break;
        }
    }
    order
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png_bytes(w: u32, h: u32, rgba: [u8; 4]) -> Vec<u8> {
        let img = image::RgbaImage::from_pixel(w, h, image::Rgba(rgba));
        let mut out = Cursor::new(Vec::new());
        img.write_to(&mut out, image::ImageFormat::Png).unwrap();
        out.into_inner()
    }

    #[test]
    fn adaptive_composite_crops_center_and_overlays() {
        // 108x108 red background, transparent foreground with a green
        // center square inside the 72dp viewport.
        let bg = png_bytes(108, 108, [255, 0, 0, 255]);
        let mut fg_img = image::RgbaImage::new(108, 108);
        for y in 34..74 {
            for x in 34..74 {
                fg_img.put_pixel(x, y, image::Rgba([0, 255, 0, 255]));
            }
        }
        let mut fg = Cursor::new(Vec::new());
        fg_img.write_to(&mut fg, image::ImageFormat::Png).unwrap();
        let icon = composite_adaptive(&fg.into_inner(), Some(&bg)).expect("composite");
        let decoded = image::load_from_memory(&icon.bytes).unwrap().to_rgba8();
        assert_eq!(decoded.dimensions(), (192, 192)); // 72/108 crop, normalized to 192
        assert_eq!(decoded.get_pixel(96, 96).0, [0, 255, 0, 255]);
        assert_eq!(decoded.get_pixel(0, 0).0, [255, 0, 0, 255]);
    }

    #[test]
    fn classify_layers() {
        assert_eq!(
            classify("res/mipmap-xxxhdpi/ic_launcher.png"),
            Some(Layer::Full)
        );
        assert_eq!(
            classify("res/mipmap-anydpi-v26/ic_launcher_foreground.png"),
            Some(Layer::Foreground)
        );
        assert_eq!(
            classify("res/drawable/ic_launcher_background.webp"),
            Some(Layer::Background)
        );
        assert_eq!(classify("res/mipmap/ic_launcher.xml"), None);
        assert_eq!(
            classify("res/mipmap-xxxhdpi/ic_launcher_round.png"),
            Some(Layer::Round)
        );
        assert!(
            density_rank("res/mipmap-xxxhdpi/ic_launcher.png")
                > density_rank("res/mipmap-mdpi/ic_launcher.png")
        );
        assert!(
            density_rank("res/mipmap-hdpi/ic_launcher.png")
                > density_rank("res/mipmap-anydpi-v26/ic_launcher.png")
        );
    }

    #[test]
    fn normalize_icon_is_192_square() {
        let icon = normalize_icon(png_bytes(48, 48, [255, 0, 0, 255]), "ic_launcher.png");
        let img = image::load_from_memory(&icon.bytes).unwrap().to_rgba8();
        assert_eq!(img.dimensions(), (192, 192));
    }

    #[test]
    fn icon_protocol_roundtrip() {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(b"SGPI");
        bytes.extend_from_slice(&1i32.to_be_bytes());
        bytes.extend_from_slice(&1i32.to_be_bytes());
        let pkg = "com.example.video";
        bytes.extend_from_slice(&(pkg.len() as u16).to_be_bytes());
        bytes.extend_from_slice(pkg.as_bytes());
        let png = png_bytes(4, 4, [255, 0, 0, 255]);
        bytes.extend_from_slice(&(png.len() as i32).to_be_bytes());
        bytes.extend_from_slice(&png);
        let icons = parse_icon_protocol(&bytes);
        assert_eq!(icons.len(), 1);
        assert_eq!(icons[0].0, pkg);
        assert!(parse_icon_protocol(b"junk").is_empty());
    }

    #[test]
    fn icon_protocol_tolerates_noise_and_truncation() {
        let png = png_bytes(4, 4, [0, 255, 0, 255]);
        let mut bytes = b"WARNING: app_process noise\n".to_vec();
        bytes.extend_from_slice(b"SGPI");
        bytes.extend_from_slice(&1i32.to_be_bytes());
        bytes.extend_from_slice(&2i32.to_be_bytes()); // claims 2, sends 1.5
        let pkg = "com.example.one";
        bytes.extend_from_slice(&(pkg.len() as u16).to_be_bytes());
        bytes.extend_from_slice(pkg.as_bytes());
        bytes.extend_from_slice(&(png.len() as i32).to_be_bytes());
        bytes.extend_from_slice(&png);
        // Second entry truncated mid-PNG: first icon must survive.
        let pkg2 = "com.example.two";
        bytes.extend_from_slice(&(pkg2.len() as u16).to_be_bytes());
        bytes.extend_from_slice(pkg2.as_bytes());
        bytes.extend_from_slice(&(png.len() as i32).to_be_bytes());
        bytes.extend_from_slice(&png[..3]);
        let icons = parse_icon_protocol(&bytes);
        assert_eq!(icons.len(), 1);
        assert_eq!(icons[0].0, pkg);
        // Wrong version / empty / negative count: no icons, no panic.
        let mut bad = b"SGPI".to_vec();
        bad.extend_from_slice(&99i32.to_be_bytes());
        bad.extend_from_slice(&1i32.to_be_bytes());
        assert!(parse_icon_protocol(&bad).is_empty());
        assert!(parse_icon_protocol(b"").is_empty());
        let mut neg = b"SGPI".to_vec();
        neg.extend_from_slice(&1i32.to_be_bytes());
        neg.extend_from_slice(&(-5i32).to_be_bytes());
        assert!(parse_icon_protocol(&neg).is_empty());
    }

    #[test]
    fn embedded_dex_base64_decodes() {
        let dex = decode_base64(ICON_HELPER_DEX_B64).expect("b64");
        assert_eq!(&dex[..4], b"dex\n");
        assert!(dex.len() > 1000);
    }

    #[test]
    fn recent_order_parsing() {
        let usage = "package=com.a.app lastTimeUsed=\"2026-12-20 10:00:00\"\npackage=com.b.app lastTimeUsed=\"2026-12-21 08:00:00\"\n";
        assert_eq!(parse_usagestats(usage), vec!["com.b.app", "com.a.app"]);
        let recents = "Intent { cmp=com.c.app/.Main }\nrealActivity=com.a.app/.Home\n";
        assert_eq!(parse_recents(recents), vec!["com.c.app", "com.a.app"]);
    }
}
