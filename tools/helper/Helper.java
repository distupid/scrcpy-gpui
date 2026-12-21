package com.scrcpygpui;

import android.app.ActivityManager;
import android.app.TaskStackListener;
import android.content.ComponentName;

import java.io.BufferedReader;
import java.io.File;
import java.io.FileReader;
import java.lang.reflect.Field;
import java.lang.reflect.Method;
import java.util.ArrayList;
import java.util.HashMap;
import java.util.HashSet;
import java.util.List;
import java.util.Map;
import java.util.Set;

/**
 * On-device helper for scrcpy-gpui (own implementation; the design
 * follows the well-known shell-identity app_process pattern that
 * scrcpy-server itself uses).
 *
 * Modes:
 *   lock  <package> <displayId>   keep the package's root tasks on
 *                                 the given virtual display
 *   guard <allowFile>             main-display guard: tasks of
 *                                 non-cast apps appearing on display
 *                                 0 are moved into a cast virtual
 *                                 display when they were launched
 *                                 from a cast app, otherwise closed
 *   icons [package ...]           delegate to IconHelper
 *
 * The PC keeps the adb shell stream open; stdin EOF means "stop"
 * (a watcher thread exits the process). stdout is line-oriented
 * human-readable log, flushed per line. No other protocol.
 *
 * Task access goes through the hidden IActivityTaskManager binder
 * via reflection (shell identity may call it, like scrcpy-server
 * does for display creation). Every reflective lookup is by name +
 * arity with fallbacks across Android versions; if the primary
 * path is unavailable the helper reports it and exits so the PC
 * side can fall back to its dumpsys-based guard.
 */
public final class Helper {

    private Helper() {
    }

    // ---------- shared plumbing ----------

    private static final Object WAKE = new Object();
    private static volatile boolean eventDriven = false;

    private static void log(String s) {
        System.out.println(s);
        System.out.flush();
    }

    private static void wake() {
        synchronized (WAKE) {
            WAKE.notifyAll();
        }
    }

    /** stdin EOF = PC closed the stream = stop. */
    private static void startStdinWatcher() {
        Thread t = new Thread(new Runnable() {
            @Override public void run() {
                try {
                    byte[] buf = new byte[256];
                    while (System.in.read(buf) >= 0) {
                    }
                } catch (Throwable ignored) {
                }
                log("stdin closed, exiting");
                System.exit(0);
            }
        }, "stdin-watcher");
        t.setDaemon(true);
        t.start();
    }

    private static void sleepWake(long ms) {
        synchronized (WAKE) {
            try {
                WAKE.wait(ms);
            } catch (InterruptedException ignored) {
            }
        }
    }

    // ---------- reflection over hidden task APIs ----------

    private static Object atm; // IActivityTaskManager
    private static Object am;  // IActivityManager
    private static Method listMethod;
    private static Method moveMethod;
    private static Method focusedMethod;
    private static Method removeMethod;
    private static Method forceStopMethod;

    private static Object serviceInterface(String service, String stubClass)
            throws Exception {
        Class<?> sm = Class.forName("android.os.ServiceManager");
        Object binder = sm.getMethod("getService", String.class)
                .invoke(null, service);
        if (binder == null) {
            return null;
        }
        Class<?> stub = Class.forName(stubClass);
        Method asInterface = stub.getMethod("asInterface",
                Class.forName("android.os.IBinder"));
        return asInterface.invoke(null, binder);
    }

    private static Method findMethod(Object target, String name, int arity) {
        if (target == null) {
            return null;
        }
        for (Method m : target.getClass().getMethods()) {
            if (m.getName().equals(name)
                    && m.getParameterTypes().length == arity) {
                return m;
            }
        }
        return null;
    }

    private static Method firstMethod(Object target, int arity,
            String... names) {
        for (String name : names) {
            Method m = findMethod(target, name, arity);
            if (m != null) {
                return m;
            }
        }
        return null;
    }

    private static void initTaskApis() throws Exception {
        atm = serviceInterface("activity_task",
                "android.app.IActivityTaskManager$Stub");
        am = serviceInterface("activity",
                "android.app.IActivityManager$Stub");
        Object primary = atm != null ? atm : am;
        if (primary == null) {
            throw new IllegalStateException("no activity task service");
        }
        listMethod = firstMethod(primary, 0,
                "getAllRootTaskInfos", "getAllStackInfos");
        moveMethod = firstMethod(primary, 2,
                "moveRootTaskToDisplay", "moveStackToDisplay");
        focusedMethod = firstMethod(primary, 0,
                "getFocusedRootTaskInfo", "getFocusedStackInfo");
        removeMethod = firstMethod(atm, 1, "removeTask");
        if (removeMethod == null) {
            removeMethod = firstMethod(am, 1, "removeTask");
        }
        forceStopMethod = firstMethod(am, 2, "forceStopPackage");
        if (listMethod == null) {
            throw new IllegalStateException(
                    "no root-task list method on this Android version");
        }
        log("task api: list=" + listMethod.getName()
                + " move=" + (moveMethod == null ? "none" : moveMethod.getName())
                + " remove=" + (removeMethod == null ? "none" : "yes")
                + " forceStop=" + (forceStopMethod == null ? "none" : "yes"));
    }

    private static void registerEvents() {
        try {
            Object primary = atm != null ? atm : am;
            Method reg = findMethod(primary, "registerTaskStackListener", 1);
            if (reg == null) {
                log("events: registerTaskStackListener unavailable, polling");
                return;
            }
            reg.invoke(primary, new Events());
            eventDriven = true;
            log("events: task stack listener registered");
        } catch (Throwable t) {
            log("events: registration failed (" + t + "), polling");
        }
    }

    /** Separate class so a missing TaskStackListener on old Android
     *  only fails loading this class, not the whole helper. */
    public static final class Events extends TaskStackListener {
        @Override
        public void onTaskStackChanged() {
            wake();
        }

        @Override
        public void onTaskMovedToFront(
                ActivityManager.RunningTaskInfo taskInfo) {
            wake();
        }

        @Override
        public void onTaskDisplayChanged(int taskId, int newDisplayId) {
            wake();
        }
    }

    // ---------- task model ----------

    private static final class Task {
        int rootId = -1;
        int topId = -1;
        int displayId = -1;
        int activityType = -1;
        boolean visible = true;
        final Set<String> packages = new HashSet<>();
    }

    private static Object field(Object obj, String... names) {
        Class<?> c = obj.getClass();
        while (c != null) {
            for (String name : names) {
                try {
                    Field f = c.getDeclaredField(name);
                    f.setAccessible(true);
                    return f.get(obj);
                } catch (Throwable ignored) {
                }
            }
            c = c.getSuperclass();
        }
        return null;
    }

    private static int intField(Object obj, int fallback, String... names) {
        Object v = field(obj, names);
        return v instanceof Number ? ((Number) v).intValue() : fallback;
    }

    private static Task toTask(Object info) {
        Task t = new Task();
        t.rootId = intField(info, -1, "taskId", "stackId");
        t.displayId = intField(info, -1, "displayId");
        Object vis = field(info, "visible", "isVisible");
        if (vis instanceof Boolean) {
            t.visible = (Boolean) vis;
        }
        t.activityType = intField(info, -1, "topActivityType");
        if (t.activityType < 0) {
            Object config = field(info, "configuration");
            Object wc = config == null ? null
                    : field(config, "windowConfiguration");
            if (wc != null) {
                try {
                    Object type = wc.getClass()
                            .getMethod("getActivityType").invoke(wc);
                    if (type instanceof Number) {
                        t.activityType = ((Number) type).intValue();
                    }
                } catch (Throwable ignored) {
                }
            }
        }
        for (String name : new String[] {
                "topActivity", "baseActivity", "realActivity",
                "origActivity" }) {
            Object cn = field(info, name);
            if (cn instanceof ComponentName) {
                t.packages.add(((ComponentName) cn).getPackageName());
            }
        }
        for (String name : new String[] { "childTaskNames", "taskNames" }) {
            Object arr = field(info, name);
            if (arr instanceof String[]) {
                for (String entry : (String[]) arr) {
                    int slash = entry.indexOf('/');
                    if (slash > 0) {
                        t.packages.add(entry.substring(0, slash));
                    }
                }
            }
        }
        Object ids = field(info, "taskIds", "childTaskIds");
        if (ids instanceof int[] && ((int[]) ids).length > 0) {
            int[] a = (int[]) ids;
            t.topId = a[a.length - 1];
        } else {
            t.topId = t.rootId;
        }
        return t;
    }

    private static List<Task> listTasks() throws Exception {
        Object primary = atm != null ? atm : am;
        Object result = listMethod.invoke(primary);
        List<Task> out = new ArrayList<>();
        if (result instanceof List) {
            for (Object info : (List<?>) result) {
                if (info != null) {
                    out.add(toTask(info));
                }
            }
        }
        return out;
    }

    private static boolean moveTask(int rootId, int displayId) {
        if (moveMethod != null) {
            try {
                Object primary = atm != null ? atm : am;
                moveMethod.invoke(primary, rootId, displayId);
                return true;
            } catch (Throwable t) {
                log("move root " + rootId + " -> display " + displayId
                        + " failed: " + t);
                return false;
            }
        }
        return exec("am", "display", "move-stack",
                String.valueOf(rootId), String.valueOf(displayId));
    }

    private static boolean removeTask(int taskId) {
        if (removeMethod == null) {
            return false;
        }
        try {
            Object target = atm != null
                    && findMethod(atm, "removeTask", 1) != null ? atm : am;
            Object r = removeMethod.invoke(target, taskId);
            return !(r instanceof Boolean) || (Boolean) r;
        } catch (Throwable t) {
            log("removeTask " + taskId + " failed: " + t);
            return false;
        }
    }

    private static void forceStop(String pkg) {
        if (forceStopMethod != null && am != null) {
            try {
                forceStopMethod.invoke(am, pkg, -2); // USER_CURRENT
                return;
            } catch (Throwable ignored) {
            }
        }
        exec("am", "force-stop", pkg);
    }

    private static boolean exec(String... cmd) {
        try {
            Process p = new ProcessBuilder(cmd)
                    .redirectErrorStream(true).start();
            // Drain output so the child never blocks on a full pipe.
            final Process proc = p;
            Thread drain = new Thread(new Runnable() {
                @Override public void run() {
                    try {
                        byte[] buf = new byte[4096];
                        while (proc.getInputStream().read(buf) >= 0) {
                        }
                    } catch (Throwable ignored) {
                    }
                }
            });
            drain.setDaemon(true);
            drain.start();
            return p.waitFor() == 0;
        } catch (Throwable t) {
            return false;
        }
    }

    private static String execCapture(String... cmd) {
        try {
            Process p = new ProcessBuilder(cmd)
                    .redirectErrorStream(true).start();
            java.io.ByteArrayOutputStream bos =
                    new java.io.ByteArrayOutputStream();
            byte[] buf = new byte[8192];
            int n;
            while ((n = p.getInputStream().read(buf)) >= 0) {
                bos.write(buf, 0, n);
            }
            p.waitFor();
            return bos.toString("UTF-8");
        } catch (Throwable t) {
            return "";
        }
    }

    private static boolean displayExists(int displayId) {
        try {
            Class<?> dmg = Class.forName(
                    "android.hardware.display.DisplayManagerGlobal");
            Object instance = dmg.getMethod("getInstance").invoke(null);
            Object ids = dmg.getMethod("getDisplayIds").invoke(instance);
            if (ids instanceof int[]) {
                for (int id : (int[]) ids) {
                    if (id == displayId) {
                        return true;
                    }
                }
                return false;
            }
        } catch (Throwable ignored) {
        }
        return true; // unknown: do not exit on a failed probe
    }

    // ---------- lock mode ----------

    private static void runLock(String pkg, int displayId) throws Exception {
        initTaskApis();
        registerEvents();
        log("lock start pkg=" + pkg + " display=" + displayId
                + " events=" + eventDriven);
        Map<Integer, Long> lastMove = new HashMap<>();
        boolean seenDisplay = false;
        int missingStreak = 0;
        long lastDisplayCheck = 0;
        while (true) {
            try {
                long now = System.currentTimeMillis();
                for (Task t : listTasks()) {
                    if (t.rootId < 0 || t.displayId < 0
                            || t.displayId == displayId) {
                        continue;
                    }
                    if (!t.packages.contains(pkg)) {
                        continue;
                    }
                    Long prev = lastMove.get(t.rootId);
                    if (prev != null && now - prev < 250) {
                        continue; // debounce repeated moves of one task
                    }
                    lastMove.put(t.rootId, now);
                    if (moveTask(t.rootId, displayId)) {
                        log("moved root " + t.rootId + " of " + pkg
                                + " from display " + t.displayId
                                + " back to " + displayId);
                    }
                }
                if (now - lastDisplayCheck > 1500) {
                    lastDisplayCheck = now;
                    if (displayExists(displayId)) {
                        seenDisplay = true;
                        missingStreak = 0;
                    } else if (seenDisplay && ++missingStreak >= 3) {
                        log("display " + displayId + " gone, exiting");
                        return;
                    }
                }
            } catch (Throwable t) {
                log("lock scan error: " + t);
                Thread.sleep(2000);
            }
            sleepWake(eventDriven ? 1000 : 150);
        }
    }

    // ---------- guard mode ----------

    // Never closed by the guard (calls, permission UI, installer...).
    private static boolean alwaysAllow(String pkg) {
        if (pkg.equals("android") || pkg.equals("com.android.systemui")
                || pkg.equals("com.android.shell")
                || pkg.startsWith("com.genymobile.scrcpy")) {
            return true;
        }
        String[] needles = { "incallui", "dialer", "telecom",
                "permissioncontroller", "packageinstaller", "emergency" };
        for (String n : needles) {
            if (pkg.contains(n)) {
                return true;
            }
        }
        return pkg.contains(".phone");
    }

    // Never moved either: these stay on the main display.
    private static boolean neverMove(String pkg) {
        if (pkg.equals("com.android.systemui")
                || pkg.equals("com.android.shell")
                || pkg.startsWith("com.genymobile.scrcpy")) {
            return true;
        }
        String[] needles = { "incallui", "dialer", "telecom", "emergency" };
        for (String n : needles) {
            if (pkg.contains(n)) {
                return true;
            }
        }
        return pkg.contains(".phone");
    }

    private static Set<String> readAllowFile(File file) {
        Set<String> out = new HashSet<>();
        try (BufferedReader r = new BufferedReader(new FileReader(file))) {
            String line;
            while ((line = r.readLine()) != null) {
                for (String part : line.split("[,\\s]+")) {
                    if (!part.isEmpty()) {
                        out.add(part.trim());
                    }
                }
            }
        } catch (Throwable ignored) {
        }
        return out;
    }

    private static Set<String> systemPackages() {
        Set<String> out = new HashSet<>();
        String text = execCapture("pm", "list", "packages", "-s");
        for (String line : text.split("\n")) {
            String s = line.trim();
            if (s.startsWith("package:")) {
                out.add(s.substring("package:".length()).trim());
            }
        }
        return out;
    }

    /** Which cast display launched this main-display task, or -1. */
    private static int originDisplay(Task candidate,
            Map<String, Integer> pkgOnVd, Set<String> systemPkgs,
            int lastVd, long lastVdAt) {
        for (String pkg : candidate.packages) {
            Integer d = pkgOnVd.get(pkg);
            if (d != null) {
                return d;
            }
        }
        long now = System.currentTimeMillis();
        String dump = execCapture("dumpsys", "activity", "activities");
        String launchedFrom = null;
        boolean inTask = false;
        for (String line : dump.split("\n")) {
            String s = line.trim();
            if (s.startsWith("* Task") || s.startsWith("* Hist")) {
                inTask = s.contains("id=" + candidate.topId)
                        || s.contains("#" + candidate.topId)
                        || s.contains("taskId=" + candidate.topId);
                if (inTask) {
                    launchedFrom = null;
                }
                continue;
            }
            if (inTask && s.startsWith("launchedFromPackage=")) {
                launchedFrom = s.substring("launchedFromPackage=".length())
                        .trim();
            }
        }
        if (launchedFrom != null && !launchedFrom.isEmpty()) {
            Integer d = pkgOnVd.get(launchedFrom);
            if (d != null) {
                return d;
            }
            if (systemPkgs.contains(launchedFrom)
                    && !candidate.packages.contains(launchedFrom)
                    && lastVd > 0 && now - lastVdAt < 3000) {
                return lastVd;
            }
            return -1;
        }
        if (lastVd > 0 && now - lastVdAt < 10000) {
            return lastVd;
        }
        return -1;
    }

    private static void runGuard(String allowPath) throws Exception {
        initTaskApis();
        registerEvents();
        File allowFile = new File(allowPath);
        Set<String> allow = readAllowFile(allowFile);
        long allowMtime = allowFile.lastModified();
        Set<String> systemPkgs = systemPackages();
        // Tasks already invisible on the main display at startup are
        // left alone until they come to the front.
        Set<Integer> exempt = new HashSet<>();
        for (Task t : listTasks()) {
            if (t.displayId == 0 && !t.visible) {
                exempt.add(t.rootId);
            }
        }
        log("guard start allow=" + allow + " events=" + eventDriven);
        Map<Integer, Long> handledAt = new HashMap<>();
        Map<Integer, Integer> moveTries = new HashMap<>();
        int lastVd = -1;
        long lastVdAt = 0;
        while (true) {
            try {
                long mtime = allowFile.lastModified();
                if (mtime != allowMtime) {
                    allowMtime = mtime;
                    allow = readAllowFile(allowFile);
                    log("guard allow updated: " + allow);
                }
                List<Task> tasks = listTasks();
                // Cast virtual displays and what lives on them.
                Set<Integer> castDisplays = new HashSet<>();
                for (Task t : tasks) {
                    if (t.displayId > 0) {
                        for (String pkg : t.packages) {
                            if (allow.contains(pkg)) {
                                castDisplays.add(t.displayId);
                            }
                        }
                    }
                }
                Map<String, Integer> pkgOnVd = new HashMap<>();
                for (Task t : tasks) {
                    if (castDisplays.contains(t.displayId)) {
                        for (String pkg : t.packages) {
                            pkgOnVd.put(pkg, t.displayId);
                        }
                    }
                }
                if (focusedMethod != null) {
                    try {
                        Object primary = atm != null ? atm : am;
                        Object info = focusedMethod.invoke(primary);
                        if (info != null) {
                            Task focused = toTask(info);
                            if (castDisplays.contains(focused.displayId)) {
                                lastVd = focused.displayId;
                                lastVdAt = System.currentTimeMillis();
                            }
                        }
                    } catch (Throwable ignored) {
                    }
                }
                long now = System.currentTimeMillis();
                for (Task t : tasks) {
                    if (t.displayId != 0 || t.rootId < 0) {
                        continue;
                    }
                    // STANDARD(1)/UNDEFINED(0) only; launcher, recents,
                    // assistant etc. are never touched.
                    if (t.activityType != -1 && t.activityType != 0
                            && t.activityType != 1) {
                        continue;
                    }
                    if (exempt.contains(t.rootId)) {
                        if (!t.visible) {
                            continue;
                        }
                        exempt.remove(t.rootId);
                    }
                    String pkg = t.packages.isEmpty() ? null
                            : t.packages.iterator().next();
                    if (pkg == null || allow.contains(pkg)
                            || neverMove(pkg)) {
                        continue;
                    }
                    Long prev = handledAt.get(t.rootId);
                    if (prev != null && now - prev < 1500) {
                        continue;
                    }
                    handledAt.put(t.rootId, now);
                    int tries = moveTries.getOrDefault(t.rootId, 0);
                    int origin = tries < 3
                            ? originDisplay(t, pkgOnVd, systemPkgs,
                                    lastVd, lastVdAt)
                            : -1;
                    if (origin > 0) {
                        moveTries.put(t.rootId, tries + 1);
                        if (moveTask(t.rootId, origin)) {
                            log("guard moved " + pkg + " root " + t.rootId
                                    + " from main display into virtual "
                                    + origin);
                            continue;
                        }
                    }
                    if (alwaysAllow(pkg)) {
                        continue; // movable but never closed
                    }
                    boolean removed = removeTask(t.topId);
                    if (!systemPkgs.contains(pkg)) {
                        forceStop(pkg);
                    } else if (!removed) {
                        exec("input", "keyevent", "3"); // HOME
                    }
                    log("guard closed " + pkg + " root " + t.rootId
                            + " on main display (removed=" + removed + ")");
                }
                if (handledAt.size() > 200) {
                    handledAt.clear();
                    moveTries.clear();
                }
            } catch (Throwable t) {
                log("guard scan error: " + t);
                Thread.sleep(2000);
            }
            sleepWake(eventDriven ? 1000 : 200);
        }
    }

    // ---------- entry ----------

    public static void main(String[] args) {
        if (args == null || args.length == 0) {
            System.err.println("usage: Helper lock <pkg> <displayId>"
                    + " | guard <allowFile> | icons [pkg ...]");
            System.exit(2);
        }
        try {
            switch (args[0]) {
                case "icons": {
                    String[] rest = new String[args.length - 1];
                    System.arraycopy(args, 1, rest, 0, rest.length);
                    IconHelper.main(rest);
                    return;
                }
                case "lock": {
                    if (args.length < 3) {
                        System.exit(2);
                    }
                    startStdinWatcher();
                    runLock(args[1], Integer.parseInt(args[2]));
                    return;
                }
                case "guard": {
                    if (args.length < 2) {
                        System.exit(2);
                    }
                    startStdinWatcher();
                    runGuard(args[1]);
                    return;
                }
                default:
                    System.err.println("unknown mode: " + args[0]);
                    System.exit(2);
            }
        } catch (Throwable t) {
            log("fatal: " + t);
            t.printStackTrace(System.err);
            System.exit(1);
        }
    }
}
