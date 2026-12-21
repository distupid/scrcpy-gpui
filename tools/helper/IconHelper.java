package com.scrcpygpui;

import android.content.Context;
import android.content.pm.ApplicationInfo;
import android.content.pm.PackageManager;
import android.content.res.Configuration;
import android.graphics.Bitmap;
import android.graphics.Canvas;
import android.graphics.drawable.AdaptiveIconDrawable;
import android.graphics.drawable.Drawable;
import android.os.Build;
import android.os.Looper;

import java.io.ByteArrayOutputStream;
import java.io.DataOutputStream;
import java.lang.reflect.Method;
import java.util.ArrayList;
import java.util.LinkedHashSet;
import java.util.List;

/**
 * Icon export helper for scrcpy-gpui, run on-device via app_process:
 *
 *   adb push icon-helper.dex /data/local/tmp/scrcpy-gpui-icons.dex
 *   adb shell CLASSPATH=/data/local/tmp/scrcpy-gpui-icons.dex \
 *       app_process /system/bin com.scrcpygpui.IconHelper [package ...]
 *
 * With no arguments, all non-system packages are exported. With arguments,
 * exactly those packages are exported (duplicates removed, order kept).
 *
 * stdout is a binary protocol (all integers big-endian, DataOutputStream):
 *   4 bytes  magic 'S' 'G' 'P' 'I'
 *   int      protocol version (= 1)
 *   int      entry count N
 *   N times:
 *     writeUTF(packageName)   // 2-byte length + modified UTF-8
 *     int     pngLength
 *     byte[]  png bytes (192x192)
 *
 * Nothing else is ever written to stdout; diagnostics go to stderr.
 * A package that fails for any reason is skipped, never aborting the run.
 * Exit code is 0 if the protocol was written (even with N == 0 due to
 * per-package failures), 1 on a fatal error before/without a full write.
 */
public final class IconHelper {

    private static final int ICON_SIZE = 192;
    private static final int PROTOCOL_VERSION = 1;

    private IconHelper() {
    }

    private static final class Entry {
        final String packageName;
        final byte[] png;

        Entry(String packageName, byte[] png) {
            this.packageName = packageName;
            this.png = png;
        }
    }

    public static void main(String[] args) {
        try {
            PackageManager pm = packageManager();

            List<String> packages = new ArrayList<>();
            if (args != null && args.length > 0) {
                LinkedHashSet<String> seen = new LinkedHashSet<>();
                for (String arg : args) {
                    if (arg != null && !arg.isEmpty() && seen.add(arg)) {
                        packages.add(arg);
                    }
                }
            } else {
                List<ApplicationInfo> apps =
                        pm.getInstalledApplications(PackageManager.GET_META_DATA);
                for (ApplicationInfo app : apps) {
                    if ((app.flags & ApplicationInfo.FLAG_SYSTEM) == 0) {
                        packages.add(app.packageName);
                    }
                }
            }

            // Collect first: the entry count precedes the entries, and a
            // half-written stream must never be mistaken for a valid one.
            List<Entry> entries = new ArrayList<>();
            for (String pkg : packages) {
                try {
                    byte[] png = renderIconPng(pm, pkg);
                    if (png != null && png.length > 0) {
                        entries.add(new Entry(pkg, png));
                    }
                } catch (Throwable t) {
                    System.err.println("IconHelper: skip " + pkg + ": " + t);
                }
            }

            DataOutputStream out = new DataOutputStream(System.out);
            out.writeBytes("SGPI");
            out.writeInt(PROTOCOL_VERSION);
            out.writeInt(entries.size());
            for (Entry entry : entries) {
                out.writeUTF(entry.packageName);
                out.writeInt(entry.png.length);
                out.write(entry.png);
            }
            out.flush();
        } catch (Throwable t) {
            System.err.println("IconHelper: fatal: " + t);
            t.printStackTrace(System.err);
            System.exit(1);
        }
    }

    /**
     * Obtain a PackageManager under app_process (shell identity), the same
     * way scrcpy-server does: reflectively reach ActivityThread's system
     * context, since android.app.ActivityThread is not in the public SDK.
     */
    private static PackageManager packageManager() throws Exception {
        // Some resource/drawable loading paths expect a main looper to exist.
        try {
            if (Looper.myLooper() == null) {
                Looper.prepareMainLooper();
            }
        } catch (Throwable ignored) {
            // Not fatal: PackageManager binder calls do not need a looper.
        }

        Class<?> activityThread = Class.forName("android.app.ActivityThread");
        Object thread = null;
        try {
            Method systemMain = activityThread.getMethod("systemMain");
            thread = systemMain.invoke(null);
        } catch (Throwable t) {
            System.err.println("IconHelper: systemMain failed, trying "
                    + "currentActivityThread: " + t);
        }
        if (thread == null) {
            Method current = activityThread.getMethod("currentActivityThread");
            thread = current.invoke(null);
        }
        if (thread == null) {
            throw new IllegalStateException("no ActivityThread available");
        }

        Method getSystemContext = activityThread.getMethod("getSystemContext");
        Context ctx = (Context) getSystemContext.invoke(thread);
        if (ctx == null) {
            throw new IllegalStateException("getSystemContext returned null");
        }

        // The system context reports a low default density, which would make
        // PackageManager hand back low-density bitmap icons that then get
        // upscaled to 192px. Ask for xxxhdpi (640dpi) resources instead so
        // bitmap icons are picked at a density matching the output size.
        // Vector/adaptive icons are resolution independent either way.
        try {
            Configuration config =
                    new Configuration(ctx.getResources().getConfiguration());
            config.densityDpi = 640; // DisplayMetrics.DENSITY_XXXHIGH
            Context denseCtx = ctx.createConfigurationContext(config);
            if (denseCtx != null) {
                ctx = denseCtx;
            }
        } catch (Throwable t) {
            System.err.println("IconHelper: density override failed, "
                    + "using system context as-is: " + t);
        }

        return ctx.getPackageManager();
    }

    private static byte[] renderIconPng(PackageManager pm, String pkg)
            throws Exception {
        Drawable drawable = pm.getApplicationIcon(pkg);
        if (drawable == null) {
            return null;
        }

        Bitmap bitmap = Bitmap.createBitmap(
                ICON_SIZE, ICON_SIZE, Bitmap.Config.ARGB_8888);
        try {
            Canvas canvas = new Canvas(bitmap);
            if (Build.VERSION.SDK_INT >= 26
                    && drawable instanceof AdaptiveIconDrawable) {
                // Adaptive icon layers are designed on a 108dp canvas of
                // which only the center 72dp is visible; the outer 18dp on
                // each side is cropped by the launcher mask. To make the
                // visible 72dp fill our 192px output, draw the layers at
                // 192 * 108 / 72 = 288px, offset by -48px, i.e. bounds
                // (-48, -48, 240, 240) on the 192px canvas. (Equivalently:
                // draw full-bleed at 192 and crop the center 128, then
                // scale back up -- same framing, worse resolution.)
                // No mask is applied: the caller gets the square icon.
                AdaptiveIconDrawable adaptive = (AdaptiveIconDrawable) drawable;
                int inset = ICON_SIZE / 4; // 48
                drawLayer(canvas, adaptive.getBackground(), inset);
                drawLayer(canvas, adaptive.getForeground(), inset);
            } else {
                drawable.setBounds(0, 0, ICON_SIZE, ICON_SIZE);
                drawable.draw(canvas);
            }

            ByteArrayOutputStream baos = new ByteArrayOutputStream();
            if (!bitmap.compress(Bitmap.CompressFormat.PNG, 100, baos)) {
                return null;
            }
            return baos.toByteArray();
        } finally {
            bitmap.recycle();
        }
    }

    private static void drawLayer(Canvas canvas, Drawable layer, int inset) {
        if (layer == null) {
            return;
        }
        layer.setBounds(-inset, -inset, ICON_SIZE + inset, ICON_SIZE + inset);
        layer.draw(canvas);
    }
}
