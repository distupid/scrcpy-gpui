//! Embeds everything under `assets/` (scrcpy.exe, adb.exe, DLLs, ...) into
//! the binary as a static table the runtime extractor writes out on first run.
//!
//! If `assets/` is missing or empty the build still succeeds, but the
//! generated table is empty and the app reports at startup (in Chinese, in
//! the log area) that no runtime was embedded and where to put the files.
//! We never fabricate binaries. See assets/README.md and
//! scripts/fetch-assets.ps1 for how to obtain the official files.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};

fn collect(dir: &Path, base: &Path, out: &mut Vec<(String, PathBuf)>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<_> = entries.flatten().collect();
    entries.sort_by_key(|e| e.path());
    for entry in entries {
        let path = entry.path();
        if path.is_dir() {
            collect(&path, base, out);
        } else if path.file_name().map(|n| n != "README.md").unwrap_or(true) {
            if let Ok(rel) = path.strip_prefix(base) {
                out.push((rel.to_string_lossy().replace('\\', "/"), path));
            }
        }
    }
}

fn main() {
    let manifest = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let assets = manifest.join("assets");
    println!("cargo:rerun-if-changed={}", assets.display());

    let mut files = Vec::new();
    if assets.is_dir() {
        collect(&assets, &assets, &mut files);
    }

    let has_scrcpy = files.iter().any(|(n, _)| n.eq_ignore_ascii_case("scrcpy.exe"));
    let has_adb = files.iter().any(|(n, _)| n.eq_ignore_ascii_case("adb.exe"));
    if !has_scrcpy || !has_adb {
        println!(
            "cargo:warning=assets/ incomplete (scrcpy.exe present: {has_scrcpy}, adb.exe present: {has_adb}). \
             The exe will build but cannot mirror until official scrcpy/adb files are placed in assets/ \
             (see assets/README.md or run scripts/fetch-assets.ps1)."
        );
    }

    let out_dir = PathBuf::from(env::var("OUT_DIR").unwrap());
    let mut code = String::from(
        "/// (relative path, bytes) for every file embedded from assets/.\n\
         pub static EMBEDDED_ASSETS: &[(&str, &[u8])] = &[\n",
    );
    for (rel, path) in &files {
        code.push_str(&format!(
            "    ({rel:?}, include_bytes!({:?})),\n",
            path.to_string_lossy()
        ));
    }
    code.push_str("];\n");
    fs::write(out_dir.join("embedded_assets.rs"), code).unwrap();
}
