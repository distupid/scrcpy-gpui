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
//!    `cmd activity display move-stack <rootTaskId> <displayId>`
//!    (all stray roots moved, then one verification),
//!    `cmd activity stack move-task` into the pinned root task,
//!    `am start --display` (+CLEAR_TOP variant), and as a last resort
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
    /// Android user id (`U=0` / `u999` clone/work profile).
    /// Clone-profile tasks of the same package must not be
    /// treated as this card's stray tasks.
    pub user_id: Option<u32>,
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
    stray_tasks_excluding(tasks, package, pinned_display, &HashSet::new())
}

/// As `stray_tasks`, but tasks on displays owned by other cards
/// (second virtual screen of the same package) and tasks of a
/// different Android user (clone/work profile) are never stray:
/// otherwise two guards fight over each other's tasks forever.
pub fn stray_tasks_excluding<'a>(
    tasks: &'a [TaskInfo],
    package: &str,
    pinned_display: u32,
    occupied_displays: &HashSet<u32>,
) -> Vec<&'a TaskInfo> {
    let pinned_users: HashSet<u32> = tasks
        .iter()
        .filter(|t| t.package == package && t.display_id == pinned_display)
        .filter_map(|t| t.user_id)
        .collect();
    let mine: Vec<&TaskInfo> = tasks
        .iter()
        .filter(|t| t.package == package)
        .filter(|t| {
            pinned_users.is_empty()
                || t.user_id.map(|u| pinned_users.contains(&u)).unwrap_or(true)
        })
        .collect();
    let any_on_pinned = mine.iter().any(|t| t.display_id == pinned_display);
    mine.into_iter()
        .filter(|t| {
            t.display_id != pinned_display
                && !occupied_displays.contains(&t.display_id)
                && (t.is_foreground() || !any_on_pinned)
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
pub fn list_display_ids(adb: &Adb, serial: &str) -> Option<HashSet<u32>> {
    let out = adb.shell(serial, &["dumpsys", "activity", "displays"]).ok()?;
    if !out.success || dump_incomplete(&out.combined()) {
        return None;
    }
    let mut ids = HashSet::new();
    for line in out.stdout.lines() {
        let line = line.trim();
        // Anchored section headers only: arbitrary mDisplayId=
        // references elsewhere may name removed displays.
        if let Some(rest) = line.strip_prefix("Display #") {
            if let Some(id) = leading_u32(rest) {
                ids.insert(id);
            }
        } else if line.starts_with("Display:") || line.starts_with("Display id=") {
            if let Some(pos) = line.find("mDisplayId=") {
                if let Some(id) = leading_u32(&line[pos + "mDisplayId=".len()..]) {
                    ids.insert(id);
                }
            } else if let Some(pos) = line.find("Display id=") {
                if let Some(id) = leading_u32(&line[pos + "Display id=".len()..]) {
                    ids.insert(id);
                }
            }
        }
    }
    ids.contains(&0).then_some(ids)
}

/// A dumpsys dump that failed / was truncated must never be read
/// as "app exited" or "settled": permission denials and the
/// dumpsys timeout marker mean the task list is incomplete.
fn dump_incomplete(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    lower.contains("permission denial")
        || lower.contains("securityexception")
        || lower.contains("dumpsys: timeout")
        || lower.contains("timeout expired")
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

fn user_id_of(line: &str) -> Option<u32> {
    for token in line.split_whitespace() {
        let token = token.trim_matches(|c| c == '{' || c == '}');
        if let Some(rest) = token.strip_prefix("U=") {
            if let Some(id) = leading_u32(rest) {
                return Some(id);
            }
        }
        if let Some(rest) = token.strip_prefix('u') {
            if !rest.is_empty() && rest.chars().all(|c| c.is_ascii_digit()) {
                return leading_u32(rest);
            }
        }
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
    let mut prev_was_hist = false;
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
        if line.starts_with("Display:") {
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
            if prev_was_hist {
                if let Some(idx) = last_idx {
                    tasks[idx].visible = Some(true);
                }
            }
            continue;
        }
        let this_is_hist = line.starts_with("* Hist");
        if !this_is_hist && !line.starts_with("* Task") && !line.starts_with("Task") {
            // Summary/other lines break RESUMED attribution.
            if line.contains("ActivityRecord{") || line.contains("Task{") {
                last_idx = None;
            }
        }
        prev_was_hist = this_is_hist;
        // Anchored task lines only. Summary lines elsewhere in
        // the dump (frontOfTask=, resultTo=, mResumedActivity:,
        // Activities=[...]) also contain Task{/ActivityRecord{
        // and must not create ghost tasks attributed to the last
        // display section (that made settled_on lie).
        if line.starts_with("* Task{")
            || line.starts_with("* TaskRecord{")
            || line.starts_with("Task{")
            || line.starts_with("TaskRecord{")
        {
            task_id = task_id_of(line);
            if let Some(pkg) = task_package(line) {
                let visible = visible_of(line);
                if let Some(idx) = task_id.and_then(|tid| {
                    tasks.iter().position(|t| {
                        t.display_id == display_id && t.task_id == Some(tid)
                    })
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
                        user_id: user_id_of(line),
                    });
                    last_idx = Some(tasks.len() - 1);
                }
                continue;
            }
        }
        if line.starts_with("* Hist") && line.contains("ActivityRecord{") {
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
                if let Some(idx) = tid.and_then(|tid| {
                    tasks.iter().position(|t| {
                        t.display_id == display_id && t.task_id == Some(tid)
                    })
                }) {
                    if tasks[idx].user_id.is_none() {
                        tasks[idx].user_id = user_id_of(line);
                    }
                    last_idx = Some(idx);
                } else {
                    tasks.push(TaskInfo {
                        task_id: tid,
                        package,
                        display_id,
                        visible: None,
                        user_id: user_id_of(line),
                    });
                    last_idx = Some(tasks.len() - 1);
                }
            }
        }
    }
    tasks
}

/// None = dump failed/incomplete (adb error, permission,
/// truncation): callers must not read that as "app exited".
pub fn fetch_tasks(adb: &Adb, serial: &str) -> Option<Vec<TaskInfo>> {
    let out = adb.shell(serial, &["dumpsys", "activity", "activities"]).ok()?;
    if !out.success || dump_incomplete(&out.combined()) {
        return None;
    }
    if !out.stdout.contains("Display #0") && !out.stdout.contains("mDisplayId=0") {
        return None;
    }
    Some(parse_tasks(&out.stdout))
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

/// One root task from `cmd activity stack list`:
///   RootTask id=5 displayId=0 ...
///     taskId=12: com.example/.Main
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RootTask {
    pub root_id: u32,
    pub display_id: u32,
    pub task_ids: Vec<u32>,
    pub packages: Vec<String>,
}

pub fn parse_stack_list(stdout: &str) -> Vec<RootTask> {
    let mut roots: Vec<RootTask> = Vec::new();
    for raw in stdout.lines() {
        let line = raw.trim();
        if line.contains("RootTask") {
            let root_id = line
                .find("id=")
                .and_then(|pos| leading_u32(&line[pos + 3..]));
            let display_id = line
                .find("displayId=")
                .and_then(|pos| leading_u32(&line[pos + "displayId=".len()..]));
            if let (Some(root_id), Some(display_id)) = (root_id, display_id) {
                roots.push(RootTask { root_id, display_id, task_ids: Vec::new(), packages: Vec::new() });
                continue;
            }
        }
        if let Some(pos) = line.find("taskId=") {
            if let (Some(root), Some(tid)) = (
                roots.last_mut(),
                leading_u32(&line[pos + "taskId=".len()..]),
            ) {
                if !root.task_ids.contains(&tid) {
                    root.task_ids.push(tid);
                }
                for token in line.split_whitespace() {
                    let token = token.trim_matches(|c| c == '{' || c == '}');
                    if let Some(slash) = token.find('/') {
                        let cand = &token[..slash];
                        if is_package(cand) && !root.packages.iter().any(|p| p == cand) {
                            root.packages.push(cand.to_string());
                        }
                    }
                }
            }
        }
    }
    roots
}

fn fetch_stack_list(adb: &Adb, serial: &str) -> Vec<RootTask> {
    adb.shell(serial, &["cmd", "activity", "stack", "list"])
        .map(|out| parse_stack_list(&out.stdout))
        .unwrap_or_default()
}

#[derive(Debug, PartialEq, Eq)]
enum AttemptOutcome {
    Settled,
    /// Package tasks all gone: app exited, nothing to pin. Must
    /// not be logged as a successful pull-back.
    Exited,
    /// Command itself was rejected (unknown command / permission /
    /// launchDisplay ignored): fail fast, no verify polling.
    /// (reason, permanent: unknown command/option only — state
    /// dependent rejections must not poison the negative cache)
    Rejected(String, bool),
    Failed,
}

fn rejection_reason(text: &str) -> Option<(String, bool)> {
    let lower = text.to_ascii_lowercase();
    for needle in [
        "unknown command",
        "unknown option",
        "error: unknown",
        "exception occurred",
        "securityexception",
        "permission denial",
        "error type 3",
        "does not exist",
        "activity not started",
        // launchDisplayId ignored, task re-fronted where it was:
        "current task has been brought to the front",
    ] {
        if lower.contains(needle) {
            let excerpt: String = text.trim().chars().take(160).collect();
            let permanent = needle.starts_with("unknown");
            return Some((excerpt, permanent));
        }
    }
    None
}

/// Run one mechanism (possibly several commands, e.g. moving every
/// stray root task first) and verify once against a fresh task
/// list. First verify check is immediate (move is a synchronous
/// binder call; dumpsys itself takes longer than any sleep).
fn run_attempt(
    adb: &Adb,
    serial: &str,
    package: &str,
    display_id: u32,
    cmds: &[Vec<String>],
) -> AttemptOutcome {
    // Run every command even if one is rejected (multi-root move:
    // first root may succeed while the second is refused), then
    // verify once. Only report Rejected if verification fails.
    let mut rejection: Option<(String, bool)> = None;
    for args in cmds {
        let arg_refs: Vec<&str> = args.iter().map(|a| a.as_str()).collect();
        match adb.shell(serial, &arg_refs) {
            Ok(out) => {
                if rejection.is_none() {
                    rejection = rejection_reason(&out.combined());
                }
            }
            Err(e) => {
                if rejection.is_none() {
                    rejection = Some((e, false));
                }
            }
        }
    }
    // Verify window ~1s with backoff: slow ROMs / cold starts
    // settle later than the old 180ms, which falsely escalated
    // to CLEAR_TOP. Incomplete dumps prove nothing either way.
    for (check, wait_ms) in [0u64, 60, 180, 420].into_iter().enumerate() {
        if check > 0 {
            std::thread::sleep(std::time::Duration::from_millis(wait_ms));
        }
        let Some(tasks) = fetch_tasks(adb, serial) else {
            continue;
        };
        if settled_on(&tasks, package, display_id) {
            return AttemptOutcome::Settled;
        }
        if check == 3 && !tasks.iter().any(|t| t.package == package) {
            return AttemptOutcome::Exited;
        }
    }
    match rejection {
        Some((reason, permanent)) => AttemptOutcome::Rejected(reason, permanent),
        None => AttemptOutcome::Failed,
    }
}

/// Per-serial mechanism cache: last verified mechanism first, and
/// mechanisms this ROM rejected are not retried this session
/// (negative cache). Per-serial so devices don't pollute each
/// other; exact labels, no prefix matching.
#[derive(Default)]
struct MechCache {
    good: Option<String>,
    rejected: HashSet<String>,
}

static MECH_CACHE: std::sync::Mutex<Option<std::collections::HashMap<String, MechCache>>> =
    std::sync::Mutex::new(None);

fn mech_cache<R>(serial: &str, f: impl FnOnce(&mut MechCache) -> R) -> R {
    let mut guard = MECH_CACHE.lock().unwrap_or_else(|e| e.into_inner());
    let map = guard.get_or_insert_with(Default::default);
    f(map.entry(serial.to_string()).or_default())
}

/// Launcher component cache: resolve-activity is a shell round
/// trip that must not sit in the black-screen path on every jump.
static LAUNCHER_CACHE: std::sync::Mutex<
    Option<std::collections::HashMap<(String, String), String>>,
> = std::sync::Mutex::new(None);

fn resolve_launcher_cached(adb: &Adb, serial: &str, package: &str) -> Option<String> {
    let key = (serial.to_string(), package.to_string());
    if let Ok(guard) = LAUNCHER_CACHE.lock() {
        if let Some(component) = guard.as_ref().and_then(|m| m.get(&key)) {
            return Some(component.clone());
        }
    }
    let component = resolve_launcher(adb, serial, package)?;
    if let Ok(mut guard) = LAUNCHER_CACHE.lock() {
        guard
            .get_or_insert_with(Default::default)
            .insert(key, component.clone());
    }
    Some(component)
}

/// Pull `package`'s stray task(s) back onto `display_id`, strongest
/// lossless mechanism first, every step verified:
/// 1. `cmd activity display move-stack <rootTaskId> <displayId>`
///    (the real AOSP move; `am display move-stack` spelling too) —
///    all stray roots moved first, then one verification.
/// 2. `cmd activity stack move-task <taskId> <pinnedRootId> true`
///    into the root task already on the virtual display.
/// 3. `am start --display` plain (shell always adds NEW_TASK, so
///    flag variants are the same mechanism), then +CLEAR_TOP
///    (labelled: may finish activities above the target).
/// The old `move-task-to-display` / `monkey --display` spellings do
/// not exist in AOSP and were removed: they only burned black-screen
/// time on unknown-command round trips.
/// Force-stop + relaunch runs only when explicitly enabled.
/// Returns what actually worked, with elapsed time and the
/// mechanisms tried, so the log never claims more than happened.
pub fn pull_back(
    adb: &Adb,
    serial: &str,
    package: &str,
    task_ids: &[u32],
    display_id: u32,
    allow_force_restart: bool,
) -> Result<String, String> {
    // Serialize pull-backs for the same app: the bind thread's
    // initial pull and the guard poll must not run mechanisms
    // concurrently against the same tasks.
    static PULL_LOCKS: std::sync::Mutex<
        Option<std::collections::HashMap<String, std::sync::Arc<std::sync::Mutex<()>>>>,
    > = std::sync::Mutex::new(None);
    let pull_lock = {
        let mut guard = PULL_LOCKS.lock().unwrap_or_else(|e| e.into_inner());
        guard
            .get_or_insert_with(Default::default)
            .entry(format!("{serial}:{package}"))
            .or_insert_with(|| std::sync::Arc::new(std::sync::Mutex::new(())))
            .clone()
    };
    let _pull_guard = pull_lock.lock().unwrap_or_else(|e| e.into_inner());
    let started = std::time::Instant::now();
    let disp = display_id.to_string();
    let roots = fetch_stack_list(adb, serial);
    // Root task for each stray task (fullscreen: root == task;
    // split/freeform: resolved via stack list). Fall back to the
    // task id itself when stack list is unparsable on this ROM.
    let mut stray_roots: Vec<u32> = Vec::new();
    for task in task_ids {
        let root = roots
            .iter()
            .find(|r| r.task_ids.contains(task) || r.root_id == *task)
            .map(|r| r.root_id)
            .unwrap_or(*task);
        if !stray_roots.contains(&root) {
            stray_roots.push(root);
        }
    }
    // Pinned root must actually contain this package's task:
    // the first root on the display may be the launcher, and
    // move-task into it would merge into the wrong stack.
    let pinned_root = roots
        .iter()
        .find(|r| {
            r.display_id == display_id && r.packages.iter().any(|p| p == package)
        })
        .map(|r| r.root_id);

    let mut attempts: Vec<(String, Vec<Vec<String>>)> = Vec::new();
    if !stray_roots.is_empty() {
        for (label, head) in [
            ("cmd activity display move-stack", ["cmd", "activity", "display", "move-stack"]),
            ("am display move-stack", ["am", "display", "move-stack", ""]),
        ] {
            let cmds: Vec<Vec<String>> = stray_roots
                .iter()
                .map(|root| {
                    let mut args: Vec<String> = head
                        .iter()
                        .filter(|a| !a.is_empty())
                        .map(|a| a.to_string())
                        .collect();
                    args.push(root.to_string());
                    args.push(disp.clone());
                    args
                })
                .collect();
            attempts.push((label.to_string(), cmds));
        }
    }
    if let Some(root) = pinned_root {
        if !task_ids.is_empty() {
            for (label, head) in [
                ("cmd activity stack move-task", ["cmd", "activity", "stack", "move-task"]),
                ("am stack move-task", ["am", "stack", "move-task", ""]),
            ] {
                let cmds: Vec<Vec<String>> = task_ids
                    .iter()
                    .map(|task| {
                        let mut args: Vec<String> = head
                            .iter()
                            .filter(|a| !a.is_empty())
                            .map(|a| a.to_string())
                            .collect();
                        args.push(task.to_string());
                        args.push(root.to_string());
                        args.push("true".to_string());
                        args
                    })
                    .collect();
                attempts.push((label.to_string(), cmds));
            }
        }
    }

    let mut tried: Vec<String> = Vec::new();
    let mut component: Option<String> = None;
    let mut stage = 0usize;
    loop {
        // Stage 0: move mechanisms. Stage 1: am start fallbacks
        // (launcher resolved lazily only here, cached afterwards).
        if stage == 1 {
            component = resolve_launcher_cached(adb, serial, package);
            if let Some(component) = &component {
                for (label, flags) in [
                    ("am start --display", None),
                    ("am start --display +CLEAR_TOP（可能清上层栈）", Some("0x14000000")),
                ] {
                    let mut args: Vec<String> = vec![
                        "am".into(), "start".into(), "--display".into(), disp.clone(),
                    ];
                    if let Some(flags) = flags {
                        args.push("-f".into());
                        args.push(flags.into());
                    }
                    args.extend([
                        "-a".into(),
                        "android.intent.action.MAIN".into(),
                        "-c".into(),
                        "android.intent.category.LAUNCHER".into(),
                        "-n".into(),
                        component.clone(),
                    ]);
                    attempts.push((label.to_string(), vec![args]));
                }
            }
        }
        if attempts.is_empty() {
            if stage == 0 {
                stage = 1;
                continue;
            }
            break;
        }
        // Last-good first (exact label), rejected skipped.
        let (good, rejected) = mech_cache(serial, |c| (c.good.clone(), c.rejected.clone()));
        attempts.sort_by_key(|(label, _)| {
            if Some(label) == good.as_ref() { 0 } else { 1 }
        });
        let batch = std::mem::take(&mut attempts);
        for (label, cmds) in batch {
            if rejected.contains(&label) && Some(&label) != good.as_ref() {
                tried.push(format!("{label}（本会话已被 ROM 拒绝，跳过）"));
                continue;
            }
            match run_attempt(adb, serial, package, display_id, &cmds) {
                AttemptOutcome::Settled => {
                    mech_cache(serial, |c| c.good = Some(label.clone()));
                    return Ok(format!(
                        "{label} -> display {display_id}（已校验，耗时 {}ms，尝试：{}）",
                        started.elapsed().as_millis(),
                        if tried.is_empty() { "无".into() } else { tried.join("；") }
                    ));
                }
                AttemptOutcome::Exited => {
                    return Ok(format!(
                        "{package} 任务已全部消失（App 已退出，无需拉回，耗时 {}ms）",
                        started.elapsed().as_millis()
                    ));
                }
                AttemptOutcome::Rejected(reason, permanent) => {
                    if permanent {
                        mech_cache(serial, |c| {
                            c.rejected.insert(label.clone());
                        });
                    }
                    tried.push(format!("{label} 被拒绝：{reason}"));
                }
                AttemptOutcome::Failed => {
                    tried.push(format!("{label} 校验未落回虚拟屏"));
                }
            }
        }
        stage += 1;
        if stage > 1 {
            break;
        }
    }

    if allow_force_restart {
        if let Some(component) = component
            .clone()
            .or_else(|| resolve_launcher_cached(adb, serial, package))
        {
            let _ = adb.shell(serial, &["am", "force-stop", package]);
            std::thread::sleep(std::time::Duration::from_millis(300));
            let args = vec![vec![
                "am".to_string(),
                "start".to_string(),
                "--display".to_string(),
                disp.clone(),
                "-a".to_string(),
                "android.intent.action.MAIN".to_string(),
                "-c".to_string(),
                "android.intent.category.LAUNCHER".to_string(),
                "-n".to_string(),
                component,
            ]];
            if run_attempt(adb, serial, package, display_id, &args)
                == AttemptOutcome::Settled
            {
                return Ok(format!(
                    "强制重启拉回（force-stop + am start --display {display_id}，已校验，耗时 {}ms；App 状态已重置，用户已启用此最后手段）",
                    started.elapsed().as_millis()
                ));
            }
            tried.push("强制重启校验未落回".to_string());
        }
    }
    Err(format!(
        "无法把 {package} 拉回虚拟屏 display {display_id}（耗时 {}ms；尝试：{}；未执行重启到虚拟屏，如需可在「修改默认参数」里开启强制重启最后手段）",
        started.elapsed().as_millis(),
        if tried.is_empty() { "无可用手段（无 task id 且 launcher 解析失败）".into() } else { tried.join("；") }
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
    fn parses_stack_list_roots() {
        let sample = "\
RootTask id=1 bounds=[0,0][1080,2400] displayId=0 userId=0
  taskId=77: com.example.video/.Player
RootTask id=9 displayId=5 userId=0
  taskId=42: com.example.video/.Main
";
        let roots = parse_stack_list(sample);
        assert_eq!(roots.len(), 2);
        assert_eq!(roots[0].root_id, 1);
        assert_eq!(roots[0].display_id, 0);
        assert_eq!(roots[0].task_ids, vec![77]);
        assert_eq!(roots[1].root_id, 9);
        assert_eq!(roots[1].display_id, 5);
        assert_eq!(roots[1].task_ids, vec![42]);
    }

    #[test]
    fn rejection_words_cover_ignored_launch_display() {
        assert!(rejection_reason(
            "Warning: Activity not started, its current task has been brought to the front"
        )
        .is_some_and(|(_, permanent)| !permanent));
        assert!(rejection_reason("Error: Unknown command: move-task-to-display").is_some());
        assert!(rejection_reason("Starting: Intent { act=android.intent.action.MAIN }").is_none());
    }

    #[test]
    fn summary_lines_do_not_create_ghost_tasks() {
        // App fully on main display; summary tail mentioning its
        // ActivityRecord must not invent a virtual-display task.
        let sample = "\
Display #0 (activities from top to bottom):
  * Task{aaa #77 type=standard A=10200:com.example.video U=0 visible=true sz=1}
    * Hist #0: ActivityRecord{bbb u0 com.example.video/.Player t77}
      state=RESUMED
Display #5 (activities from top to bottom):
  * Task{ccc #42 type=standard A=10100:com.android.launcher U=0 visible=true sz=1}
  mResumedActivity: ActivityRecord{bbb u0 com.example.video/.Player t77}
  topResumedActivity=ActivityRecord{bbb u0 com.example.video/.Player t77}
";
        let tasks = parse_tasks(sample);
        assert_eq!(
            tasks.iter().filter(|t| t.package == "com.example.video").count(),
            1
        );
        assert!(!settled_on(&tasks, "com.example.video", 5));
        assert_eq!(stray_tasks(&tasks, "com.example.video", 5).len(), 1);
    }

    #[test]
    fn clone_user_task_is_not_stray() {
        let sample = "\
Display #0 (activities from top to bottom):
  * Task{aaa #88 type=standard A=99910200:com.example.video U=999 visible=true sz=1}
Display #5 (activities from top to bottom):
  * Task{ccc #42 type=standard A=10200:com.example.video U=0 visible=true sz=1}
";
        let tasks = parse_tasks(sample);
        assert!(stray_tasks(&tasks, "com.example.video", 5).is_empty());
    }

    #[test]
    fn parses_legacy_mdisplayid_and_taskrecord() {
        // Older Android / some OEM ROMs: `Display:` + mDisplayId=
        // headers and TaskRecord lines instead of Display #/Task{.
        let sample = "\
Display: mDisplayId=0 rootTaskId=1
  * TaskRecord{aaa #10 A=10100:com.android.launcher U=0 visible=true}
Display: mDisplayId=7 rootTaskId=9
  * TaskRecord{ccc #42 A=10200:com.example.video U=0 visible=true}
    * Hist #0: ActivityRecord{ddd u0 com.example.video/.Main t42}
";
        let tasks = parse_tasks(sample);
        assert!(tasks.iter().any(|t| t.package == "com.example.video"
            && t.display_id == 7
            && t.task_id == Some(42)));
        assert!(settled_on(&tasks, "com.example.video", 7));
    }

    #[test]
    fn visible_requested_is_not_visible_and_crlf_ok() {
        // visibleRequested must not be read as visible; CRLF line
        // endings (adb on some hosts) must not break parsing.
        let sample = "Display #0 (activities from top to bottom):\r\n  * Task{aaa #77 type=standard A=10200:com.example.video U=0 visibleRequested=true visible=false sz=1}\r\nDisplay #5 (activities from top to bottom):\r\n  * Task{ccc #42 type=standard A=10200:com.example.video U=0 visible=true sz=1}\r\n";
        let tasks = parse_tasks(sample);
        assert!(stray_tasks(&tasks, "com.example.video", 5).is_empty());
        assert!(settled_on(&tasks, "com.example.video", 5));
    }

    #[test]
    fn truncated_or_empty_dump_yields_no_tasks() {
        assert!(parse_tasks("").is_empty());
        assert!(parse_tasks("Display #0 (activities").is_empty());
        assert!(parse_tasks("error: device offline").is_empty());
        // Header present but task line cut mid-way: no ghost task,
        // and settled_on must be false rather than lying.
        let tasks = parse_tasks(
            "Display #5 (activities from top to bottom):\n  * Task{ccc #42 A=10200:com.exam",
        );
        assert!(!settled_on(&tasks, "com.example.video", 5));
    }

    #[test]
    fn resumed_state_marks_foreground_without_visible_field() {
        // ROMs that omit visible= on the Task line: state=RESUMED
        // under the Hist line is the foreground signal.
        let sample = "\
Display #0 (activities from top to bottom):
  * Task{aaa #77 type=standard A=10200:com.example.video U=0 sz=1}
    * Hist #0: ActivityRecord{bbb u0 com.example.video/.Player t77}
      state=RESUMED
Display #5 (activities from top to bottom):
  * Task{ccc #42 type=standard A=10200:com.example.video U=0 sz=1}
    * Hist #0: ActivityRecord{ddd u0 com.example.video/.Main t42}
      state=PAUSED
";
        let tasks = parse_tasks(sample);
        assert_eq!(stray_tasks(&tasks, "com.example.video", 5).len(), 1);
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
