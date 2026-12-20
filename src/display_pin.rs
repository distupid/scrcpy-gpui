//! Pinning an app to its scrcpy virtual display ("禁止跳转主屏").
//!
//! Why apps jump back to the main display: an already-running task is
//! reused on display 0, some apps re-launch themselves without a launch
//! display, and the IME / permission dialogs default to display 0.
//! Android gives shell no true "lock task to display" API, so we stack
//! every shell-level mechanism available, in order:
//!
//! 1. scrcpy `--start-app=+<pkg>` (force-stop, then start) so no stale
//!    task on display 0 is reused; the fresh task is born on the
//!    virtual display. Plus `--display-ime-policy=local` so the IME
//!    stays on the virtual display. We deliberately do NOT pass
//!    `--no-vd-destroy-content`: with the default destroy-content flag
//!    closing the virtual display destroys its apps instead of moving
//!    them to the main display.
//! 2. Discover the virtual display id created for this card by diffing
//!    `dumpsys activity displays` before/after scrcpy starts.
//! 3. A guard poll (`dumpsys activity activities`, ~2s) checks where
//!    the card's package task actually lives. If it migrated to
//!    display 0 (or anywhere else), pull it back, strongest first:
//!    `cmd activity move-task-to-display` / `am task move-to-display`
//!    where the ROM supports them, then the always-available
//!    `am start --display <id> -n <launcher component>`
//!    (component resolved via `cmd package resolve-activity`), which
//!    re-fronts the existing task on the target display.
//!
//! Limitation: an app that explicitly starts a new activity with
//! FLAG_ACTIVITY_NEW_TASK and no launch display, or a ROM that moves
//! tasks on focus change, can still flash on the main display for one
//! guard interval before being pulled back. There is no shell-level
//! hard lock; that would need a privileged (system/root) helper.

use crate::device::Adb;
use std::collections::HashSet;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskInfo {
    pub task_id: Option<u32>,
    pub package: String,
    pub display_id: u32,
}

/// Display ids currently known to ActivityTaskManager.
/// Parses `dumpsys activity displays` (`mDisplayId=N` / `Display #N`).
pub fn list_display_ids(adb: &Adb, serial: &str) -> HashSet<u32> {
    let mut ids = HashSet::new();
    if let Ok(out) = adb.shell(serial, &["dumpsys", "activity", "displays"]) {
        for line in out.stdout.lines() {
            let line = line.trim();
            if let Some(rest) = line.strip_prefix("Display #") {
                if let Some(id) = leading_u32(rest) {
                    ids.insert(id);
                }
            }
            if let Some(pos) = line.find("mDisplayId=") {
                if let Some(id) = leading_u32(&line[pos + "mDisplayId=".len()..]) {
                    ids.insert(id);
                }
            }
        }
    }
    ids
}

fn leading_u32(s: &str) -> Option<u32> {
    let digits: String = s.chars().take_while(|c| c.is_ascii_digit()).collect();
    digits.parse().ok()
}

/// Parse `dumpsys activity activities` into (package, display, task).
/// Handles the modern format:
///   Display #5 (activities from top to bottom):
///     * Task{abc #123 type=standard A=10123:com.example U=0 ...}
///       * Hist #0: ActivityRecord{def u0 com.example/.Main t123}
/// and older `Stack #..` / `mDisplayId=` variants. Best-effort by
/// design: dumpsys format is undocumented and varies by ROM.
pub fn parse_tasks(stdout: &str) -> Vec<TaskInfo> {
    let mut tasks = Vec::new();
    let mut display_id: u32 = 0;
    let mut task_id: Option<u32> = None;
    for raw in stdout.lines() {
        let line = raw.trim();
        if let Some(rest) = line.strip_prefix("Display #") {
            if let Some(id) = leading_u32(rest) {
                display_id = id;
                task_id = None;
                continue;
            }
        }
        if line.starts_with("Display:") || line.contains("mDisplayId=") && line.contains("Display") {
            if let Some(pos) = line.find("mDisplayId=") {
                if let Some(id) = leading_u32(&line[pos + "mDisplayId=".len()..]) {
                    display_id = id;
                    task_id = None;
                    continue;
                }
            }
        }
        if line.contains("Task{") || line.starts_with("* Task") {
            // Task{... #123 ... A=10123:com.example ...}
            task_id = None;
            if let Some(pos) = line.find(" #") {
                task_id = leading_u32(&line[pos + 2..]);
            }
            if let Some(pos) = line.find("A=") {
                let rest = &line[pos + 2..];
                if let Some(colon) = rest.find(':') {
                    let pkg: String = rest[colon + 1..]
                        .chars()
                        .take_while(|c| c.is_ascii_alphanumeric() || *c == '.' || *c == '_')
                        .collect();
                    if pkg.contains('.') {
                        tasks.push(TaskInfo {
                            task_id,
                            package: pkg,
                            display_id,
                        });
                        continue;
                    }
                }
            }
        }
        if line.contains("ActivityRecord{") {
            // ActivityRecord{... u0 com.example/.MainActivity t123}
            let mut pkg = None;
            let mut tid = task_id;
            for token in line.split_whitespace() {
                let token = token.trim_matches(|c| c == '{' || c == '}' || c == '*');
                if let Some(slash) = token.find('/') {
                    let cand = &token[..slash];
                    if cand.contains('.')
                        && cand
                            .chars()
                            .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '_')
                    {
                        pkg = Some(cand.to_string());
                    }
                }
                if let Some(rest) = token.strip_prefix('t') {
                    if let Some(id) = leading_u32(rest) {
                        if rest.chars().all(|c| c.is_ascii_digit()) {
                            tid = Some(id);
                        }
                    }
                }
            }
            if let Some(package) = pkg {
                if !tasks
                    .iter()
                    .any(|t| t.package == package && t.display_id == display_id)
                {
                    tasks.push(TaskInfo {
                        task_id: tid,
                        package,
                        display_id,
                    });
                }
            }
        }
    }
    tasks
}

pub fn fetch_tasks(adb: &Adb, serial: &str) -> Vec<TaskInfo> {
    adb.shell(serial, &["dumpsys", "activity", "activities"])
        .map(|out| parse_tasks(&out.stdout))
        .unwrap_or_default()
}

/// Resolve the launcher component `pkg/.Activity` for a package.
pub fn resolve_launcher(adb: &Adb, serial: &str, package: &str) -> Option<String> {
    let out = adb
        .shell(
            serial,
            &[
                "cmd",
                "package",
                "resolve-activity",
                "--brief",
                "-c",
                "android.intent.category.LAUNCHER",
                package,
            ],
        )
        .ok()?;
    out.stdout
        .lines()
        .map(|l| l.trim())
        .filter(|l| l.contains('/') && l.contains('.'))
        .last()
        .map(|s| s.to_string())
}

fn shell_ok(adb: &Adb, serial: &str, args: &[&str]) -> bool {
    match adb.shell(serial, args) {
        Ok(out) => {
            let text = out.combined().to_ascii_lowercase();
            out.success
                && !text.contains("error")
                && !text.contains("unknown command")
                && !text.contains("exception")
                && !text.contains("permission denial")
        }
        Err(_) => false,
    }
}

/// Pull `package`'s task back onto `display_id`. Returns a short
/// description of the mechanism that worked. Strongest first.
pub fn pull_back(
    adb: &Adb,
    serial: &str,
    package: &str,
    task_id: Option<u32>,
    display_id: u32,
) -> Result<String, String> {
    let disp = display_id.to_string();
    if let Some(task) = task_id {
        let task_s = task.to_string();
        // ROMs that expose a direct move (Android 14+ / vendor builds).
        for args in [
            vec!["cmd", "activity", "move-task-to-display", &task_s, &disp],
            vec!["cmd", "activity", "task", "move-to-display", &task_s, &disp],
            vec!["am", "task", "move-to-display", &task_s, &disp],
        ] {
            if shell_ok(adb, serial, &args) {
                // Verify it actually landed; some ROMs accept & ignore.
                let tasks = fetch_tasks(adb, serial);
                if tasks
                    .iter()
                    .any(|t| t.package == package && t.display_id == display_id)
                {
                    return Ok(format!("move-task-to-display task {task} -> display {display_id}"));
                }
            }
        }
    }
    // Always-available shell route: re-start the launcher activity
    // pinned to the display; the existing task is re-fronted there.
    if let Some(component) = resolve_launcher(adb, serial, package) {
        let args = [
            "am",
            "start",
            "--display",
            &disp,
            "-a",
            "android.intent.action.MAIN",
            "-c",
            "android.intent.category.LAUNCHER",
            "-n",
            &component,
        ];
        if shell_ok(adb, serial, &args) {
            return Ok(format!(
                "am start --display {display_id} -n {component}"
            ));
        }
    }
    // Last resort: monkey with display (some ROMs honour it).
    let args = [
        "monkey",
        "-p",
        package,
        "-c",
        "android.intent.category.LAUNCHER",
        "--display",
        &disp,
        "1",
    ];
    if shell_ok(adb, serial, &args) {
        return Ok(format!("monkey --display {display_id} -p {package}"));
    }
    Err(format!(
        "无法把 {package} 拉回虚拟屏 display {display_id}（shell 权限下所有手段均被 ROM 拒绝）"
    ))
}

/// Packages with a live process on the device (`ps -A`), process
/// suffixes (`:push` etc.) stripped. Used for the running-app dot.
pub fn running_packages(adb: &Adb, serial: &str) -> HashSet<String> {
    let mut set = HashSet::new();
    if let Ok(out) = adb.shell(serial, &["ps", "-A", "-o", "NAME"]) {
        for line in out.stdout.lines().skip(1) {
            let name = line.trim();
            let base = name.split(':').next().unwrap_or(name);
            if base.contains('.')
                && base
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '_')
            {
                set.insert(base.to_string());
            }
        }
    }
    if set.is_empty() {
        // Older ROMs: plain `ps -A`, NAME is the last column.
        if let Ok(out) = adb.shell(serial, &["ps", "-A"]) {
            for line in out.stdout.lines().skip(1) {
                if let Some(name) = line.split_whitespace().last() {
                    let base = name.split(':').next().unwrap_or(name);
                    if base.contains('.') {
                        set.insert(base.to_string());
                    }
                }
            }
        }
    }
    set
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_modern_dumpsys() {
        let sample = "\
Display #0 (activities from top to bottom):
  * Task{aaa #10 type=standard A=10100:com.android.launcher U=0 visible=true sz=1}
    * Hist #0: ActivityRecord{bbb u0 com.android.launcher/.Home t10}
Display #5 (activities from top to bottom):
  * Task{ccc #42 type=standard A=10200:com.example.video U=0 visible=true sz=1}
    * Hist #0: ActivityRecord{ddd u0 com.example.video/.Main t42}
";
        let tasks = parse_tasks(sample);
        assert!(tasks.iter().any(|t| t.package == "com.example.video"
            && t.display_id == 5
            && t.task_id == Some(42)));
        assert!(tasks
            .iter()
            .any(|t| t.package == "com.android.launcher" && t.display_id == 0));
    }
}

/// Force-stop an app (`am force-stop <pkg>`): the 终止 action.
pub fn force_stop(adb: &Adb, serial: &str, package: &str) -> Result<String, String> {
    let out = adb.shell(serial, &["am", "force-stop", package])?;
    if out.success {
        Ok(format!("已终止 {package}（am force-stop）"))
    } else {
        Err(format!("终止 {package} 失败：{}", out.combined()))
    }
}

/// Start an app's launcher activity on a specific display
/// (`am start --display <id> -n <component>`), display 0 = 主屏幕.
/// Falls back to monkey when the component cannot be resolved.
pub fn start_on_display(
    adb: &Adb,
    serial: &str,
    package: &str,
    display_id: u32,
) -> Result<String, String> {
    let disp = display_id.to_string();
    if let Some(component) = resolve_launcher(adb, serial, package) {
        let args = [
            "am",
            "start",
            "--display",
            &disp,
            "-a",
            "android.intent.action.MAIN",
            "-c",
            "android.intent.category.LAUNCHER",
            "-n",
            &component,
        ];
        if shell_ok(adb, serial, &args) {
            return Ok(format!(
                "已在{}启动 {package}（am start --display {display_id} -n {component}）",
                if display_id == 0 { "主屏幕" } else { "虚拟屏" }
            ));
        }
    }
    let args = [
        "monkey",
        "-p",
        package,
        "-c",
        "android.intent.category.LAUNCHER",
        "--display",
        &disp,
        "1",
    ];
    if shell_ok(adb, serial, &args) {
        return Ok(format!("已启动 {package}（monkey --display {display_id}）"));
    }
    Err(format!(
        "在 display {display_id} 启动 {package} 失败（ROM 拒绝 shell 启动）"
    ))
}
