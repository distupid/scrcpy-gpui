//! Pinning an app to its scrcpy virtual display ("禁止跳转主屏").
//!
//! Why apps jump back to the main display: an already-running task is
//! reused on display 0, some apps re-launch themselves without a launch
//! display (often as a *second* task while the old task still sits on
//! the virtual display), and the IME / permission dialogs default to
//! display 0. Android gives shell no true "lock task to display" API,
//! so we stack every shell-level mechanism available, in order:
//!
//! 1. scrcpy `--start-app=+<pkg>` (force-stop, then start) so no stale
//!    task on display 0 is reused; the fresh task is born on the
//!    virtual display. Plus `--display-ime-policy=local` so the IME
//!    stays on the virtual display. We deliberately do NOT pass
//!    `--no-vd-destroy-content`: with the default destroy-content flag
//!    closing the virtual display destroys its apps instead of moving
//!    them to the main display.
//! 2. Discover the virtual display id created for this card: diff
//!    `dumpsys activity displays` before/after scrcpy starts, prefer
//!    the candidate the app's task actually lives on, and fall back to
//!    the app task's non-zero display (covers reused display ids and
//!    ROMs whose `dumpsys activity displays` format we cannot parse).
//! 3. A guard poll (~1s, `dumpsys activity activities`) checks *every*
//!    task of the pinned package. A task counts as "jumped" when it is
//!    foreground (`visible=true` / `state=RESUMED`) on a display other
//!    than the pinned one — even if another task of the same package
//!    still sits on the virtual display (the old guard only checked
//!    "some task is on the virtual display" and missed exactly this
//!    second-task jump). Pull-back tries, strongest first:
//!    `cmd activity move-task-to-display` variants, then
//!    `am start --display <id> -f FLAG_ACTIVITY_NEW_TASK -n <launcher>`,
//!    plain `am start --display`, `cmd activity start-activity
//!    --display`, `monkey --display`, and as a last resort
//!    force-stop + relaunch pinned to the display. **Every mechanism
//!    is verified** by re-reading the task list: several ROMs accept
//!    `am start --display` and silently re-front the existing task on
//!    its current (main) display, which the old guard logged as a
//!    successful pull-back while the app stayed on the main screen.
//!
//! Limitation: an app that explicitly starts a new activity with
//! FLAG_ACTIVITY_NEW_TASK and no launch display, or a ROM that moves
//! tasks on focus change, can still flash on the main display for one
//! guard interval (~0.5s + dumpsys time) before being pulled back.
//! There is no shell-level hard lock; that would need a privileged
//! (system/root) helper.

use crate::device::Adb;
use std::collections::HashSet;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskInfo {
    pub task_id: Option<u32>,
    pub package: String,
    pub display_id: u32,
    /// Foreground/visible as reported by dumpsys (`visible=true` on
    /// the Task line, or `state=RESUMED` under its ActivityRecord).
    /// `None` when the ROM's format carries neither.
    pub visible: Option<bool>,
}

impl TaskInfo {
    pub fn is_foreground(&self) -> bool {
        self.visible == Some(true)
    }
}

/// Tasks of `package` that have jumped off `pinned_display`: any
/// foreground task elsewhere, or (when nothing is left on the pinned
/// display) any task elsewhere. A non-foreground leftover task on the
/// main display does not count while the app is visibly on the
/// virtual display — pulling that would disturb normal playback.
pub fn stray_tasks<'a>(
    tasks: &'a [TaskInfo],
    package: &str,
    pinned_display: u32,
) -> Vec<&'a TaskInfo> {
    let mine: Vec<&TaskInfo> = tasks.iter().filter(|t| t.package == package).collect();
    let any_on_pinned = mine.iter().any(|t| t.display_id == pinned_display);
    mine.into_iter()
        .filter(|t| {
            t.display_id != pinned_display && (t.is_foreground() || !any_on_pinned)
        })
        .collect()
}

/// True when the package is settled on the pinned display: at least
/// one task there and no stray (jumped) task elsewhere.
pub fn settled_on(tasks: &[TaskInfo], package: &str, pinned_display: u32) -> bool {
    tasks
        .iter()
        .any(|t| t.package == package && t.display_id == pinned_display)
        && stray_tasks(tasks, package, pinned_display).is_empty()
}

/// Display ids currently known to ActivityTaskManager.
/// Parses `dumpsys activity displays` (`Display #N`, `mDisplayId=N`,
/// `Display id=N`).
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
            for key in ["mDisplayId=", "Display id="] {
                if let Some(pos) = line.find(key) {
                    if let Some(id) = leading_u32(&line[pos + key.len()..]) {
                        ids.insert(id);
                    }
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

fn is_package(s: &str) -> bool {
    s.contains('.')
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '_')
}

/// Package from a Task line's affinity field. ROM variants:
/// `A=10123:com.example`, `A=com.example`, `affinity=10123:com.example`,
/// `affinity=com.example`.
fn task_package(line: &str) -> Option<String> {
    for key in ["A=", "affinity="] {
        // "A=" must be a standalone field, not the tail of another key.
        let mut search = line;
        while let Some(pos) = search.find(key) {
            let boundary_ok = pos == 0
                || search[..pos]
                    .chars()
                    .last()
                    .map(|c| c.is_whitespace() || c == '{')
                    .unwrap_or(true);
            let rest = &search[pos + key.len()..];
            if boundary_ok {
                let value: String = rest
                    .chars()
                    .take_while(|c| !c.is_whitespace() && *c != '}')
                    .collect();
                let pkg = value.rsplit(':').next().unwrap_or(&value);
                if is_package(pkg) {
                    return Some(pkg.to_string());
                }
            }
            search = &search[pos + key.len()..];
        }
    }
    None
}

fn task_id_of(line: &str) -> Option<u32> {
    if let Some(pos) = line.find("taskId=") {
        if let Some(id) = leading_u32(&line[pos + "taskId=".len()..]) {
            return Some(id);
        }
    }
    // Task{... #123 ...}
    if let Some(pos) = line.find(" #") {
        return leading_u32(&line[pos + 2..]);
    }
    None
}

fn visible_of(line: &str) -> Option<bool> {
    // Exact field only: `visibleRequested=true` must not match.
    for token in line.split_whitespace() {
        let token = token.trim_matches(|c| c == '{' || c == '}');
        if token == "visible=true" || token == "isVisible=true" {
            return Some(true);
        }
        if token == "visible=false" || token == "isVisible=false" {
            return Some(false);
        }
    }
    None
}

/// Parse `dumpsys activity activities` into tasks. Handles the modern
/// format:
///   Display #5 (activities from top to bottom):
///     * Task{abc #123 type=standard A=10123:com.example U=0 visible=true ...}
///       * Hist #0: ActivityRecord{def u0 com.example/.Main t123}
///         state=RESUMED
/// plus older `Stack #..` / `mDisplayId=` / affinity variants.
/// Best-effort by design: dumpsys format is undocumented and varies
/// by ROM. Sections after the activities dump (other
/// `ACTIVITY MANAGER ...` headers) are ignored so their
/// ActivityRecord lines cannot be misattributed to the last display.
pub fn parse_tasks(stdout: &str) -> Vec<TaskInfo> {
    let mut tasks: Vec<TaskInfo> = Vec::new();
    // u32::MAX = outside any Display section (before the first header
    // or inside a later dumpsys section).
    let mut display_id: u32 = u32::MAX;
    let mut task_id: Option<u32> = None;
    let mut last_idx: Option<usize> = None;
    for raw in stdout.lines() {
        let line = raw.trim();
        if line.starts_with("ACTIVITY MANAGER") && !line.contains("ACTIVITIES") {
            display_id = u32::MAX;
            task_id = None;
            last_idx = None;
            continue;
        }
        if let Some(rest) = line.strip_prefix("Display #") {
            if let Some(id) = leading_u32(rest) {
                display_id = id;
                task_id = None;
                last_idx = None;
                continue;
            }
        }
        if line.starts_with("Display:") || (line.contains("mDisplayId=") && line.contains("Display"))
        {
            if let Some(pos) = line.find("mDisplayId=") {
                if let Some(id) = leading_u32(&line[pos + "mDisplayId=".len()..]) {
                    display_id = id;
                    task_id = None;
                    last_idx = None;
                    continue;
                }
            }
        }
        if display_id == u32::MAX {
            continue;
        }
        if line.contains("state=RESUMED") {
            if let Some(idx) = last_idx {
                tasks[idx].visible = Some(true);
            }
            continue;
        }
        if line.contains("Task{") || line.starts_with("* Task") {
            task_id = task_id_of(line);
            if let Some(pkg) = task_package(line) {
                let visible = visible_of(line);
                if let Some(idx) = tasks.iter().position(|t| {
                    t.package == pkg
                        && t.display_id == display_id
                        && t.task_id == task_id
                }) {
                    if visible.is_some() {
                        tasks[idx].visible = visible;
                    }
                    last_idx = Some(idx);
                } else {
                    tasks.push(TaskInfo {
                        task_id,
                        package: pkg,
                        display_id,
                        visible,
                    });
                    last_idx = Some(tasks.len() - 1);
                }
                continue;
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
                    if is_package(cand) {
                        pkg = Some(cand.to_string());
                    }
                }
                if let Some(rest) = token.strip_prefix('t') {
                    if !rest.is_empty() && rest.chars().all(|c| c.is_ascii_digit()) {
                        tid = leading_u32(rest);
                    }
                }
            }
            if let Some(package) = pkg {
                if let Some(idx) = tasks.iter().position(|t| {
                    t.package == package && t.display_id == display_id && t.task_id == tid
                }) {
                    last_idx = Some(idx);
                } else if tasks
                    .iter()
                    .any(|t| t.package == package && t.display_id == display_id)
                {
                    // Same package+display already recorded from its
                    // Task line (task id may differ in format); point
                    // state=RESUMED at that entry instead of dup'ing.
                    last_idx = tasks
                        .iter()
                        .position(|t| t.package == package && t.display_id == display_id);
                } else {
                    tasks.push(TaskInfo {
                        task_id: tid,
                        package,
                        display_id,
                        visible: None,
                    });
                    last_idx = Some(tasks.len() - 1);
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

/// Run one pull-back mechanism and verify against a fresh task list.
/// Returns true only when the package is actually settled on the
/// pinned display afterwards (or has exited entirely). ROMs that
/// accept a command and silently ignore it therefore fall through to
/// the next, stronger mechanism instead of being logged as success.
fn attempt_verified(
    adb: &Adb,
    serial: &str,
    package: &str,
    display_id: u32,
    args: &[&str],
) -> bool {
    // Black-screen time during pull-back is mostly wasted waiting:
    // the old code slept 150ms + a full dumpsys after *every*
    // mechanism, including ones the ROM rejected instantly
    // ("Unknown command"). Now: if the command output itself says
    // it was rejected, fail immediately with no sleep/dumpsys;
    // otherwise verify with short 60ms polls (max ~180ms) and stop
    // as soon as the task is settled.
    if let Ok(out) = adb.shell(serial, args) {
        let text = out.combined().to_ascii_lowercase();
        if text.contains("unknown command")
            || text.contains("unknown option")
            || text.contains("error: unknown")
            || text.contains("exception occurred")
            || text.contains("securityexception")
            || text.contains("permission denial")
        {
            return false;
        }
    }
    for _ in 0..3 {
        std::thread::sleep(std::time::Duration::from_millis(60));
        let tasks = fetch_tasks(adb, serial);
        if !tasks.iter().any(|t| t.package == package) {
            return true; // app exited; nothing left to pin
        }
        if settled_on(&tasks, package, display_id) {
            return true;
        }
    }
    false
}

/// Last pull-back mechanism label that verified successfully.
/// Trying it first on the next jump avoids re-walking mechanisms
/// this ROM rejects, which is where most black-screen time went.
static LAST_GOOD_MECHANISM: std::sync::Mutex<Option<String>> =
    std::sync::Mutex::new(None);

fn remember_mechanism(label: &str) {
    if let Ok(mut slot) = LAST_GOOD_MECHANISM.lock() {
        *slot = Some(label.to_string());
    }
}

fn last_good_mechanism() -> Option<String> {
    LAST_GOOD_MECHANISM.lock().ok().and_then(|s| s.clone())
}

/// Pull `package`'s task(s) back onto `display_id` with lossless
/// mechanisms only, verifying each one. `task_ids` are every stray
/// task (a second foreground task on the main display is moved
/// itself, not just re-fronting the old virtual-display task).
/// Force-stop + relaunch ("重启到虚拟屏") resets app state and is
/// never the routine pull-back: it runs only when
/// `allow_force_restart` is explicitly enabled by the user.
/// Returns a short description of what actually worked.
pub fn pull_back(
    adb: &Adb,
    serial: &str,
    package: &str,
    task_ids: &[u32],
    display_id: u32,
    allow_force_restart: bool,
) -> Result<String, String> {
    let disp = display_id.to_string();
    // Build every lossless attempt up front, then try the
    // mechanism that last verified on this ROM first (black-screen
    // time is mostly spent walking rejected mechanisms).
    let mut attempts: Vec<(String, Vec<String>)> = Vec::new();
    for task in task_ids {
        let task_s = task.to_string();
        for (label, args) in [
            (
                "cmd activity move-task-to-display",
                vec!["cmd", "activity", "move-task-to-display", &task_s, &disp],
            ),
            (
                "cmd activity task move-to-display",
                vec!["cmd", "activity", "task", "move-to-display", &task_s, &disp],
            ),
            (
                "am task move-to-display",
                vec!["am", "task", "move-to-display", &task_s, &disp],
            ),
        ] {
            attempts.push((
                format!("{label} task {task}"),
                args.iter().map(|a| a.to_string()).collect(),
            ));
        }
    }
    let component = resolve_launcher(adb, serial, package);
    if let Some(component) = &component {
        for (label, args) in [
            (
                "am start --display + NEW_TASK",
                vec![
                    "am", "start", "--display", &disp, "-f", "0x10000000",
                    "-a", "android.intent.action.MAIN",
                    "-c", "android.intent.category.LAUNCHER",
                    "-n", component.as_str(),
                ],
            ),
            (
                "am start --display + NEW_TASK|CLEAR_TOP",
                vec![
                    "am", "start", "--display", &disp, "-f", "0x14000000",
                    "-a", "android.intent.action.MAIN",
                    "-c", "android.intent.category.LAUNCHER",
                    "-n", component.as_str(),
                ],
            ),
            (
                "am start --display",
                vec![
                    "am", "start", "--display", &disp,
                    "-a", "android.intent.action.MAIN",
                    "-c", "android.intent.category.LAUNCHER",
                    "-n", component.as_str(),
                ],
            ),
            (
                "cmd activity start-activity --display",
                vec![
                    "cmd", "activity", "start-activity", "--display", &disp,
                    "-a", "android.intent.action.MAIN",
                    "-c", "android.intent.category.LAUNCHER",
                    "-n", component.as_str(),
                ],
            ),
            (
                "monkey --display",
                vec![
                    "monkey", "-p", package,
                    "-c", "android.intent.category.LAUNCHER",
                    "--display", &disp, "1",
                ],
            ),
        ] {
            attempts.push((
                label.to_string(),
                args.iter().map(|a| a.to_string()).collect(),
            ));
        }
    }
    if let Some(good) = last_good_mechanism() {
        // Stable partition: last-good mechanism first.
        attempts.sort_by_key(|(label, _)| {
            if label.starts_with(&good) { 0 } else { 1 }
        });
    }
    for (label, args) in &attempts {
        let arg_refs: Vec<&str> = args.iter().map(|a| a.as_str()).collect();
        if attempt_verified(adb, serial, package, display_id, &arg_refs) {
            let mechanism = label
                .split(" task ")
                .next()
                .unwrap_or(label)
                .to_string();
            remember_mechanism(&mechanism);
            return Ok(format!(
                "{label} -> display {display_id}（无损，已校验）"
            ));
        }
    }
    // Destructive last resort, ONLY when explicitly enabled:
    // force-stop + relaunch born on the virtual display. Default
    // off — restarting to the virtual display must not be how a
    // jump is routinely fixed.
    if allow_force_restart {
        if let Some(component) = &component {
            let _ = adb.shell(serial, &["am", "force-stop", package]);
            std::thread::sleep(std::time::Duration::from_millis(300));
            let args = [
                "am", "start", "--display", &disp,
                "-a", "android.intent.action.MAIN",
                "-c", "android.intent.category.LAUNCHER",
                "-n", component.as_str(),
            ];
            if attempt_verified(adb, serial, package, display_id, &args) {
                return Ok(format!(
                    "强制重启拉回（force-stop + am start --display {display_id}，已校验；App 状态已重置，用户已启用此最后手段）"
                ));
            }
        }
    }
    Err(format!(
        "无法无损把 {package} 拉回虚拟屏 display {display_id}（move-task/am start/monkey 均已尝试并校验无效，ROM 拒绝；未执行重启到虚拟屏，如需可在「修改默认参数」里开启强制重启最后手段）"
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
            if is_package(base) {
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
                    if is_package(base) {
                        set.insert(base.to_string());
                    }
                }
            }
        }
    }
    set
}

/// Force-stop an app (`am force-stop <pkg>`): task-list 终止 action.
pub fn force_stop(adb: &Adb, serial: &str, package: &str) -> Result<String, String> {
    let out = adb.shell(serial, &["am", "force-stop", package])?;
    if out.success {
        Ok(format!("已终止 {package}（am force-stop）"))
    } else {
        Err(format!("终止 {package} 失败：{}", out.combined()))
    }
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
      state=RESUMED
Display #5 (activities from top to bottom):
  * Task{ccc #42 type=standard A=10200:com.example.video U=0 visible=true sz=1}
    * Hist #0: ActivityRecord{ddd u0 com.example.video/.Main t42}
";
        let tasks = parse_tasks(sample);
        assert!(tasks.iter().any(|t| t.package == "com.example.video"
            && t.display_id == 5
            && t.task_id == Some(42)
            && t.visible == Some(true)));
        assert!(tasks
            .iter()
            .any(|t| t.package == "com.android.launcher" && t.display_id == 0));
        assert!(settled_on(&tasks, "com.example.video", 5));
    }

    #[test]
    fn second_task_jump_is_stray_even_if_old_task_remains() {
        // The reported bug: app opens a new foreground task on the
        // main display while its old task still sits on the virtual
        // display. The old guard saw "a task on the virtual display"
        // and did nothing.
        let sample = "\
Display #0 (activities from top to bottom):
  * Task{aaa #77 type=standard A=10200:com.example.video U=0 visible=true sz=1}
    * Hist #0: ActivityRecord{bbb u0 com.example.video/.Player t77}
      state=RESUMED
Display #5 (activities from top to bottom):
  * Task{ccc #42 type=standard A=10200:com.example.video U=0 visible=false sz=1}
    * Hist #0: ActivityRecord{ddd u0 com.example.video/.Main t42}
";
        let tasks = parse_tasks(sample);
        let stray = stray_tasks(&tasks, "com.example.video", 5);
        assert_eq!(stray.len(), 1);
        assert_eq!(stray[0].display_id, 0);
        assert_eq!(stray[0].task_id, Some(77));
        assert!(!settled_on(&tasks, "com.example.video", 5));
    }

    #[test]
    fn background_leftover_on_main_is_not_stray() {
        let sample = "\
Display #0 (activities from top to bottom):
  * Task{aaa #77 type=standard A=com.example.video U=0 visible=false sz=1}
Display #5 (activities from top to bottom):
  * Task{ccc #42 type=standard affinity=10200:com.example.video U=0 visible=true sz=1}
";
        let tasks = parse_tasks(sample);
        assert!(stray_tasks(&tasks, "com.example.video", 5).is_empty());
        assert!(settled_on(&tasks, "com.example.video", 5));
    }

    #[test]
    fn later_dumpsys_sections_are_ignored() {
        let sample = "\
Display #5 (activities from top to bottom):
  * Task{ccc #42 type=standard A=10200:com.example.video U=0 visible=true sz=1}
ACTIVITY MANAGER RUNNING PROCESSES (dumpsys activity processes):
  * Hist #0: ActivityRecord{zzz u0 com.other.app/.Main t9}
";
        let tasks = parse_tasks(sample);
        assert!(!tasks.iter().any(|t| t.package == "com.other.app"));
    }
}
