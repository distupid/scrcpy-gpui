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
//! Icons: there is no adb API for launcher icons, and the single-file
//! constraint forbids creating icon/APK files on disk. So the APK is
//! streamed into memory (`adb exec-out cat`, no `adb pull`), opened as
//! a zip from a `Cursor`, and the icon is kept as an in-memory
//! `Arc<gpui::Image>` (the UI caches them per session only). Selection:
//! 1. a full raster `ic_launcher` / `ic_launcher_round` png/webp;
//! 2. adaptive-icon foreground+background rasters composited in
//!    memory (108dp layers, center 72dp crop, like the launcher);
//! 3. foreground alone, center-cropped;
//! 4. any other launcher raster (e.g. monochrome).
//! Vector-drawable (XML) foregrounds cannot be rasterized here; those
//! keep the colored initial-letter placeholder. No file is created on
//! the PC and nothing is pushed to the phone.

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
    Some(if stem == "ic_launcher" || stem == "ic_launcher_round" {
        Layer::Full
    } else if stem.ends_with("_foreground") {
        Layer::Foreground
    } else if stem.ends_with("_background") {
        Layer::Background
    } else {
        Layer::Other
    })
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
    // Largest entry per layer (highest density wins by size).
    let mut best: HashMap<&'static str, (u64, usize, String)> = HashMap::new();
    for i in 0..zip.len() {
        let Ok(entry) = zip.by_index(i) else { continue };
        let Some(layer) = classify(entry.name()) else {
            continue;
        };
        let key = match layer {
            Layer::Full => "full",
            Layer::Foreground => "fg",
            Layer::Background => "bg",
            Layer::Other => "other",
        };
        let size = entry.size();
        let name = entry.name().to_string();
        let slot = best.entry(key).or_insert((0, i, name.clone()));
        if size > slot.0 {
            *slot = (size, i, name);
        }
    }
    if let Some((_, index, name)) = best.get("full") {
        let bytes = read_entry(&mut zip, *index)?;
        return Some(raster_image(bytes, name));
    }
    if let Some((_, fg_index, _)) = best.get("fg") {
        let fg = read_entry(&mut zip, *fg_index)?;
        let bg = best
            .get("bg")
            .and_then(|(_, bg_index, _)| read_entry(&mut zip, *bg_index));
        if let Some(icon) = composite_adaptive(&fg, bg.as_deref()) {
            return Some(icon);
        }
    }
    if let Some((_, index, name)) = best.get("other") {
        let bytes = read_entry(&mut zip, *index)?;
        return Some(raster_image(bytes, name));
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
        assert_eq!(decoded.dimensions(), (72, 72));
        assert_eq!(decoded.get_pixel(36, 36).0, [0, 255, 0, 255]);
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
    }
}
