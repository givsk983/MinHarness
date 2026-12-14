package com.minharness.app;

import android.accessibilityservice.AccessibilityServiceInfo;
import android.app.KeyguardManager;
import android.app.UiAutomation;
import android.content.ClipData;
import android.content.Context;
import android.content.Intent;
import android.content.pm.PackageManager;
import android.content.pm.ResolveInfo;
import android.graphics.Bitmap;
import android.graphics.Canvas;
import android.graphics.Color;
import android.graphics.DashPathEffect;
import android.graphics.Paint;
import android.graphics.PixelFormat;
import android.graphics.Point;
import android.graphics.Rect;
import android.graphics.RectF;
import android.graphics.Typeface;
import android.hardware.display.DisplayManager;
import android.hardware.display.VirtualDisplay;
import android.hardware.display.VirtualDisplayConfig;
import android.media.Image;
import android.media.ImageReader;
import android.os.Build;
import android.os.Handler;
import android.os.HandlerThread;
import android.os.IBinder;
import android.os.Looper;
import android.os.PowerManager;
import android.util.Base64;
import android.util.SparseArray;
import android.view.Display;
import android.view.WindowManager;
import android.view.accessibility.AccessibilityNodeInfo;
import android.view.accessibility.AccessibilityWindowInfo;
import org.json.JSONArray;
import org.json.JSONObject;
import java.io.BufferedReader;
import java.io.ByteArrayOutputStream;
import java.io.File;
import java.io.InputStreamReader;
import java.lang.reflect.Constructor;
import java.lang.reflect.Method;
import java.nio.ByteBuffer;
import java.nio.charset.StandardCharsets;
import java.util.ArrayList;
import java.util.List;

/**
 * Persistent Phase-M2 DEX Bridge launched by the Rust daemon via:
 *   CLASSPATH=<apk> app_process / com.minharness.app.DeviceBridge
 *
 * Speaks newline-delimited JSON over stdin/stdout to keep ART, UiAutomation,
 * IClipboard, and PackageManager warm across steps (cutting observe from ~2.8s to ~150ms).
 * Any ROM-restricted hidden API fails gracefully per-op so the Rust backend falls back to shell.
 */
public final class DeviceBridge {
    private static UiAutomation uiAutomation;
    private static String uiAutomationError = "";
    private static HandlerThread uiThread;
    private static Context systemContext;
    private static Object clipboardService;

    private static VirtualDisplay virtualDisplay;
    private static ImageReader virtualImageReader;
    private static HandlerThread vdisplayThread;
    private static final Object vdisplayLock = new Object();
    private static Image latestVirtualImage;
    private static long virtualFrameSeq = 0L;
    private static int virtualDisplayId = -1;
    private static int virtualWidth = 0;
    private static int virtualHeight = 0;
    private static int virtualDpi = 0;
    private static int virtualFlags = 0;
    private static int virtualTier = 0;
    private static Typeface somTypeface = null;
    private static boolean somTypefaceResolved = false;

    public static void main(String[] args) {
        if (Looper.myLooper() == null) {
            try {
                Looper.prepareMainLooper();
            } catch (Throwable ignored) {
            }
        }
        initSystemContext();
        initClipboard();
        initUiAutomation();

        try {
            JSONObject ready = new JSONObject();
            ready.put("ready", true);
            ready.put("ui_automation", uiAutomation != null);
            if (!uiAutomationError.isEmpty()) {
                ready.put("ui_automation_error", uiAutomationError);
            }
            ready.put("system_context", systemContext != null);
            ready.put("clipboard", clipboardService != null);
            emit(ready);
        } catch (Throwable ignored) {
        }

        try (BufferedReader br = new BufferedReader(
            new InputStreamReader(System.in, StandardCharsets.UTF_8)
        )) {
            String line;
            while ((line = br.readLine()) != null) {
                String trimmed = line.trim();
                if (trimmed.isEmpty()) continue;
                JSONObject resp = handleCommand(trimmed);
                emit(resp);
            }
        } catch (Throwable ignored) {
        } finally {
            shutdown();
            System.exit(0);
        }
    }

    private static void emit(JSONObject obj) {
        System.out.println(obj.toString());
        System.out.flush();
    }

    private static void initSystemContext() {
        try {
            Class<?> atClass = Class.forName("android.app.ActivityThread");
            Method sysMain = atClass.getMethod("systemMain");
            Object at = sysMain.invoke(null);
            if (at != null) {
                Method getSysCtx = atClass.getMethod("getSystemContext");
                systemContext = (Context) getSysCtx.invoke(at);
            }
        } catch (Throwable ignored) {
            systemContext = null;
        }
    }

    private static void initClipboard() {
        try {
            Class<?> smClass = Class.forName("android.os.ServiceManager");
            Method getService = smClass.getMethod("getService", String.class);
            IBinder binder = (IBinder) getService.invoke(null, "clipboard");
            if (binder != null) {
                Class<?> stubClass = Class.forName("android.content.IClipboard$Stub");
                clipboardService = stubClass.getMethod("asInterface", IBinder.class).invoke(null, binder);
            }
        } catch (Throwable ignored) {
            clipboardService = null;
        }
    }

    private static void initUiAutomation() {
        uiAutomationError = "";
        UiAutomation ua = null;
        HandlerThread thread = null;
        try {
            thread = new HandlerThread("MinHarnessUiAuto");
            thread.start();
            Looper looper = thread.getLooper();

            Class<?> connClass = Class.forName("android.app.UiAutomationConnection");
            Object conn = connClass.getDeclaredConstructor().newInstance();

            Class<?> iConnClass = Class.forName("android.app.IUiAutomationConnection");
            ua = instantiateUiAutomation(looper, conn, iConnClass);

            // Connect with FLAG_DONT_SUPPRESS_ACCESSIBILITY_SERVICES (1) if available, else no-arg connect()
            boolean connected = false;
            try {
                Method connectFlags = UiAutomation.class.getDeclaredMethod("connect", int.class);
                connectFlags.setAccessible(true);
                connectFlags.invoke(ua, 1);
                connected = true;
            } catch (Throwable ignored) {
            }
            if (!connected) {
                Method connectNoArg = UiAutomation.class.getDeclaredMethod("connect");
                connectNoArg.setAccessible(true);
                connectNoArg.invoke(ua);
            }

            // Actively verify connection: an unconnected zombie handle (id=-1) throws IllegalStateException
            AccessibilityServiceInfo info = ua.getServiceInfo();
            if (info == null) {
                throw new IllegalStateException("UiAutomation.getServiceInfo() returned null after connect");
            }
            info.flags |= AccessibilityServiceInfo.FLAG_RETRIEVE_INTERACTIVE_WINDOWS
                | AccessibilityServiceInfo.FLAG_REPORT_VIEW_IDS;
            ua.setServiceInfo(info);

            uiAutomation = ua;
            uiThread = thread;
        } catch (Throwable t) {
            Throwable cause = t.getCause() != null ? t.getCause() : t;
            uiAutomationError = cause.getClass().getSimpleName() + ": " + cause.getMessage();
            uiAutomation = null;
            if (ua != null) {
                try {
                    Method disc = UiAutomation.class.getDeclaredMethod("disconnect");
                    disc.setAccessible(true);
                    disc.invoke(ua);
                } catch (Throwable ignored2) {
                }
            }
            if (thread != null) {
                try {
                    thread.quitSafely();
                } catch (Throwable ignored2) {
                }
            }
            uiThread = null;
        }
    }

    private static UiAutomation instantiateUiAutomation(Looper looper, Object conn, Class<?> iConnClass)
        throws Exception {
        try {
            Constructor<UiAutomation> ctor =
                UiAutomation.class.getDeclaredConstructor(Looper.class, iConnClass);
            ctor.setAccessible(true);
            return ctor.newInstance(looper, conn);
        } catch (NoSuchMethodException primaryMissing) {
            for (Constructor<?> cand : UiAutomation.class.getDeclaredConstructors()) {
                Class<?>[] params = cand.getParameterTypes();
                cand.setAccessible(true);
                if (params.length == 2 && params[1].isAssignableFrom(iConnClass)) {
                    if (params[0] == Looper.class) {
                        return (UiAutomation) cand.newInstance(looper, conn);
                    }
                    if (params[0] == Handler.class) {
                        return (UiAutomation) cand.newInstance(new Handler(looper), conn);
                    }
                } else if (params.length == 3
                    && systemContext != null
                    && Context.class.isAssignableFrom(params[0])
                    && params[2].isAssignableFrom(iConnClass)) {
                    if (params[1] == Looper.class) {
                        return (UiAutomation) cand.newInstance(systemContext, looper, conn);
                    }
                    if (params[1] == Handler.class) {
                        return (UiAutomation) cand.newInstance(systemContext, new Handler(looper), conn);
                    }
                }
            }
            throw primaryMissing;
        }
    }

    private static void shutdown() {
        destroyVirtualDisplayInternal();
        if (uiAutomation != null) {
            try {
                Method disc = UiAutomation.class.getDeclaredMethod("disconnect");
                disc.setAccessible(true);
                disc.invoke(uiAutomation);
            } catch (Throwable ignored) {
            }
            uiAutomation = null;
        }
        if (uiThread != null) {
            try {
                uiThread.quitSafely();
            } catch (Throwable ignored) {
            }
            uiThread = null;
        }
    }

    private static void destroyVirtualDisplayInternal() {
        synchronized (vdisplayLock) {
            if (latestVirtualImage != null) {
                try {
                    latestVirtualImage.close();
                } catch (Throwable ignored) {
                }
                latestVirtualImage = null;
            }
        }
        if (virtualDisplay != null) {
            try {
                virtualDisplay.release();
            } catch (Throwable ignored) {
            }
            virtualDisplay = null;
        }
        if (virtualImageReader != null) {
            try {
                virtualImageReader.close();
            } catch (Throwable ignored) {
            }
            virtualImageReader = null;
        }
        if (vdisplayThread != null) {
            try {
                vdisplayThread.quitSafely();
            } catch (Throwable ignored) {
            }
            vdisplayThread = null;
        }
        virtualDisplayId = -1;
        virtualWidth = 0;
        virtualHeight = 0;
        virtualDpi = 0;
        virtualFlags = 0;
        virtualTier = 0;
    }

    private static JSONObject handleCommand(String raw) {
        JSONObject out = new JSONObject();
        try {
            JSONObject req = new JSONObject(raw);
            String op = req.optString("op", "");
            switch (op) {
                case "ping":
                    out.put("ok", true);
                    out.put("ui_automation", uiAutomation != null);
                    out.put("virtual_display_id", virtualDisplayId);
                    return out;

                case "display_info":
                    out.put("ok", true);
                    fillDisplayInfo(out);
                    return out;

                case "vdisplay_create":
                    return createVirtualDisplay(
                        req.optInt("width", 1080),
                        req.optInt("height", 2400),
                        req.optInt("dpi", 420)
                    );

                case "vdisplay_info":
                    return getVirtualDisplayInfo();

                case "vdisplay_destroy":
                    destroyVirtualDisplayInternal();
                    out.put("ok", true);
                    out.put("destroyed", true);
                    return out;

                case "clip_set":
                    setClipboard(req.optString("text", ""));
                    out.put("ok", true);
                    return out;

                case "clip_get":
                    out.put("ok", true);
                    out.put("text", getClipboard());
                    return out;

                case "list_apps":
                    out.put("ok", true);
                    out.put("apps", listLaunchableApps());
                    return out;

                case "dump_ui":
                    return dumpUiTree(req.optInt("display_id", 0));

                case "screenshot":
                    return captureScreenshot(
                        req.optInt("quality", 78),
                        req.optInt("display_id", 0),
                        req.optInt("max_dim", 1080)
                    );

                case "vdisplay_screenshot":
                    return captureVirtualDisplayScreenshot(
                        req.optInt("quality", 80),
                        req.optInt("max_dim", 1080),
                        req.optLong("since_seq", 0L)
                    );

                case "screenshot_som":
                    return captureSomScreenshot(
                        req.optInt("quality", 82),
                        req.optInt("display_id", 0),
                        req.optInt("src_width", 0),
                        req.optInt("src_height", 0),
                        req.optJSONArray("marks")
                    );

                case "camera_info":
                    return CameraCaptureHelper.listCameras(resolveAppContext());

                case "camera_capture":
                    return CameraCaptureHelper.captureJpeg(
                        resolveAppContext(),
                        req.optString("lens", "back"),
                        req.optInt("quality", 82),
                        getCurrentDisplayRotation()
                    );

                case "calendar_list_events":
                    return PersonalDataBridge.queryCalendarEvents(
                        resolveAppContext(),
                        req.optLong("start_ms", System.currentTimeMillis() - 86_400_000L),
                        req.optLong("end_ms", System.currentTimeMillis() + 14L * 86_400_000L),
                        req.optString("query", ""),
                        req.optInt("limit", 20)
                    );

                case "contacts_search":
                    return PersonalDataBridge.searchContacts(
                        resolveAppContext(),
                        req.optString("query", ""),
                        req.optInt("limit", 10)
                    );

                case "pdf_render_page":
                    return PersonalDataBridge.renderPdfPage(
                        req.optString("file_path", ""),
                        req.optInt("page_index", 0),
                        req.optInt("max_width", 1200),
                        req.optInt("quality", 82)
                    );

                default:
                    out.put("ok", false);
                    out.put("error", "unknown op: " + op);
                    return out;
            }
        } catch (Throwable t) {
            try {
                out.put("ok", false);
                out.put("error", t.getClass().getSimpleName() + ": " + t.getMessage());
            } catch (Throwable ignored) {
            }
            return out;
        }
    }

    private static Context resolveAppContext() {
        if (systemContext != null) {
            try {
                Context pkgCtx = systemContext.createPackageContext(
                    "com.minharness.app",
                    Context.CONTEXT_IGNORE_SECURITY
                );
                if (pkgCtx != null) return pkgCtx;
            } catch (Throwable ignored) {
            }
            return systemContext;
        }
        throw new IllegalStateException("systemContext unavailable");
    }

    private static int getCurrentDisplayRotation() {
        try {
            if (systemContext != null) {
                DisplayManager dm = (DisplayManager) systemContext.getSystemService(Context.DISPLAY_SERVICE);
                if (dm != null) {
                    Display d = dm.getDisplay(Display.DEFAULT_DISPLAY);
                    if (d != null) return d.getRotation();
                }
            }
        } catch (Throwable ignored) {
        }
        return 0;
    }

    private static JSONObject getVirtualDisplayInfo() throws Exception {
        JSONObject out = new JSONObject();
        boolean active = virtualDisplay != null && virtualDisplayId > 0;
        out.put("ok", true);
        out.put("active", active);
        out.put("display_id", active ? virtualDisplayId : 0);
        out.put("width", active ? virtualWidth : 0);
        out.put("height", active ? virtualHeight : 0);
        out.put("dpi", active ? virtualDpi : 0);
        out.put("flags", active ? virtualFlags : 0);
        out.put("tier", active ? virtualTier : 0);
        return out;
    }

    private static JSONObject createVirtualDisplay(int reqW, int reqH, int reqDpi) throws Exception {
        if (virtualDisplay != null && virtualDisplayId > 0) {
            return getVirtualDisplayInfo();
        }
        destroyVirtualDisplayInternal();
        if (systemContext == null) {
            throw new IllegalStateException("systemContext unavailable");
        }
        DisplayManager dm = (DisplayManager) systemContext.getSystemService(Context.DISPLAY_SERVICE);
        if (dm == null) {
            throw new IllegalStateException("DisplayManager unavailable");
        }

        int w = Math.max(360, Math.min(2160, reqW));
        int h = Math.max(640, Math.min(3840, reqH));
        int dpi = Math.max(160, Math.min(640, reqDpi));

        vdisplayThread = new HandlerThread("MinHarnessVDisplay");
        vdisplayThread.start();
        Handler vdHandler = new Handler(vdisplayThread.getLooper());

        ImageReader reader = ImageReader.newInstance(w, h, PixelFormat.RGBA_8888, 4);
        reader.setOnImageAvailableListener(r -> {
            try {
                Image img = r.acquireLatestImage();
                if (img != null) {
                    synchronized (vdisplayLock) {
                        if (latestVirtualImage != null) {
                            try {
                                latestVirtualImage.close();
                            } catch (Throwable ignored) {
                            }
                        }
                        latestVirtualImage = img;
                        virtualFrameSeq++;
                    }
                }
            } catch (Throwable ignored) {
            }
        }, vdHandler);

        int[] tierFlags = new int[] {
            1 | 8 | 64 | 128 | 256 | 512 | 1024 | 2048 | 4096 | 16384,
            1 | 8 | 64 | 128 | 256 | 1024,
            1 | 8 | 2
        };

        VirtualDisplay created = null;
        int usedFlags = 0;
        int usedTier = 0;
        Throwable lastErr = null;

        for (int i = 0; i < tierFlags.length; i++) {
            int f = tierFlags[i];
            try {
                VirtualDisplay vd = null;
                if (Build.VERSION.SDK_INT >= 33) {
                    try {
                        VirtualDisplayConfig cfg = new VirtualDisplayConfig.Builder("MinHarnessVirtual", w, h, dpi)
                            .setSurface(reader.getSurface())
                            .setFlags(f)
                            .build();
                        vd = dm.createVirtualDisplay(cfg, vdHandler, null);
                    } catch (Throwable configErr) {
                        lastErr = configErr;
                    }
                }
                if (vd == null) {
                    vd = dm.createVirtualDisplay(
                        "MinHarnessVirtual",
                        w,
                        h,
                        dpi,
                        reader.getSurface(),
                        f,
                        null,
                        vdHandler
                    );
                }
                if (vd != null && vd.getDisplay() != null && vd.getDisplay().getDisplayId() > 0) {
                    created = vd;
                    usedFlags = f;
                    usedTier = i + 1;
                    break;
                }
                if (vd != null) {
                    try {
                        vd.release();
                    } catch (Throwable ignored) {
                    }
                }
            } catch (Throwable t) {
                lastErr = t;
            }
        }

        if (created == null) {
            try {
                reader.close();
            } catch (Throwable ignored) {
            }
            destroyVirtualDisplayInternal();
            String errMsg = lastErr != null
                ? (lastErr.getClass().getSimpleName() + ": " + lastErr.getMessage())
                : "DisplayManager.createVirtualDisplay returned null";
            throw new IllegalStateException("createVirtualDisplay failed across all tiers: " + errMsg);
        }

        virtualImageReader = reader;
        virtualDisplay = created;
        virtualDisplayId = created.getDisplay().getDisplayId();
        virtualWidth = w;
        virtualHeight = h;
        virtualDpi = dpi;
        virtualFlags = usedFlags;
        virtualTier = usedTier;

        return getVirtualDisplayInfo();
    }

    @SuppressWarnings("deprecation")
    private static void fillDisplayInfo(JSONObject out) {
        int width = 0;
        int height = 0;
        int rotation = 0;
        boolean screenOn = true;
        boolean screenLocked = false;
        try {
            if (systemContext != null) {
                WindowManager wm = (WindowManager) systemContext.getSystemService(Context.WINDOW_SERVICE);
                if (wm != null) {
                    Display disp = wm.getDefaultDisplay();
                    if (disp != null) {
                        Point pt = new Point();
                        disp.getRealSize(pt);
                        width = pt.x;
                        height = pt.y;
                        rotation = disp.getRotation();
                    }
                }
                PowerManager pm = (PowerManager) systemContext.getSystemService(Context.POWER_SERVICE);
                if (pm != null) {
                    screenOn = pm.isInteractive();
                }
                KeyguardManager km = (KeyguardManager) systemContext.getSystemService(Context.KEYGUARD_SERVICE);
                if (km != null) {
                    screenLocked = km.isKeyguardLocked();
                }
            }
        } catch (Throwable ignored) {
        }
        try {
            if (width > 0 && height > 0) {
                out.put("width", width);
                out.put("height", height);
            }
            out.put("rotation", rotation);
            out.put("screen_on", screenOn);
            out.put("screen_locked", screenLocked);
        } catch (Throwable ignored) {
        }
    }

    private static JSONObject dumpUiTree(int displayId) throws Exception {
        JSONObject out = new JSONObject();
        if (uiAutomation == null) {
            initUiAutomation();
        }
        if (uiAutomation == null) {
            out.put("ok", false);
            out.put(
                "error",
                "UiAutomation unavailable"
                    + (uiAutomationError.isEmpty() ? "" : " (" + uiAutomationError + ")")
            );
            return out;
        }

        if (displayId > 0) {
            int w = (displayId == virtualDisplayId && virtualWidth > 0) ? virtualWidth : 1080;
            int h = (displayId == virtualDisplayId && virtualHeight > 0) ? virtualHeight : 2400;
            int rot = 0;
            try {
                if (systemContext != null) {
                    DisplayManager dm = (DisplayManager) systemContext.getSystemService(Context.DISPLAY_SERVICE);
                    Display disp = dm != null ? dm.getDisplay(displayId) : null;
                    if (disp != null) {
                        Point pt = new Point();
                        disp.getRealSize(pt);
                        if (pt.x > 0 && pt.y > 0) {
                            w = pt.x;
                            h = pt.y;
                        }
                        rot = disp.getRotation();
                    }
                }
            } catch (Throwable ignored) {
            }
            out.put("width", w);
            out.put("height", h);
            out.put("rotation", rot);
            out.put("screen_on", true);
            out.put("screen_locked", false);
            out.put("display_id", displayId);

            StringBuilder xml = new StringBuilder(16384);
            xml.append("<?xml version='1.0' encoding='UTF-8' standalone='yes' ?>\n");
            xml.append("<hierarchy rotation=\"").append(rot).append("\">");

            String fgPackage = "";
            int dumpedRoots = 0;
            int windowsCount = 0;
            try {
                AccessibilityServiceInfo info = uiAutomation.getServiceInfo();
                if (info != null
                    && (info.flags & AccessibilityServiceInfo.FLAG_RETRIEVE_INTERACTIVE_WINDOWS) == 0) {
                    info.flags |= AccessibilityServiceInfo.FLAG_RETRIEVE_INTERACTIVE_WINDOWS
                        | AccessibilityServiceInfo.FLAG_REPORT_VIEW_IDS;
                    uiAutomation.setServiceInfo(info);
                }

                List<AccessibilityWindowInfo> windows = null;
                for (int attempt = 0; attempt < 3; attempt++) {
                    SparseArray<List<AccessibilityWindowInfo>> all = uiAutomation.getWindowsOnAllDisplays();
                    windows = (all != null) ? all.get(displayId) : null;
                    if (windows != null && !windows.isEmpty()) {
                        break;
                    }
                    if (attempt < 2) {
                        try {
                            Thread.sleep(150);
                        } catch (InterruptedException ie) {
                            Thread.currentThread().interrupt();
                            break;
                        }
                    }
                }

                if (windows != null && !windows.isEmpty()) {
                    windowsCount = windows.size();
                    for (AccessibilityWindowInfo win : windows) {
                        if (win == null) continue;
                        AccessibilityNodeInfo root = win.getRoot();
                        if (root != null) {
                            if (win.getType() == AccessibilityWindowInfo.TYPE_APPLICATION && fgPackage.isEmpty()) {
                                CharSequence pkg = root.getPackageName();
                                if (pkg != null) fgPackage = pkg.toString();
                            }
                            appendNodeXml(xml, root, 0, true);
                            root.recycle();
                            dumpedRoots++;
                        }
                    }
                }

                if (dumpedRoots == 0) {
                    AccessibilityNodeInfo activeRoot = uiAutomation.getRootInActiveWindow();
                    if (activeRoot != null) {
                        AccessibilityWindowInfo activeWin = activeRoot.getWindow();
                        if (activeWin != null && activeWin.getDisplayId() == displayId) {
                            if (fgPackage.isEmpty()) {
                                CharSequence pkg = activeRoot.getPackageName();
                                if (pkg != null) fgPackage = pkg.toString();
                            }
                            appendNodeXml(xml, activeRoot, 0, true);
                            dumpedRoots++;
                        }
                        activeRoot.recycle();
                    }
                }
            } catch (Throwable t) {
                if (t instanceof IllegalStateException) {
                    uiAutomationError = t.getClass().getSimpleName() + ": " + t.getMessage();
                    uiAutomation = null;
                    if (uiThread != null) {
                        try {
                            uiThread.quitSafely();
                        } catch (Throwable ignored) {
                        }
                        uiThread = null;
                    }
                }
                out.put("ok", false);
                out.put("error", t.getClass().getSimpleName() + ": " + t.getMessage());
                return out;
            }

            xml.append("</hierarchy>");
            out.put("ok", true);
            out.put("xml", xml.toString());
            out.put("package", fgPackage);
            out.put("windows_count", windowsCount);
            return out;
        }

        fillDisplayInfo(out);
        out.put("display_id", 0);
        int rotation = out.optInt("rotation", 0);

        StringBuilder xml = new StringBuilder(16384);
        xml.append("<?xml version='1.0' encoding='UTF-8' standalone='yes' ?>\n");
        xml.append("<hierarchy rotation=\"").append(rotation).append("\">");

        String fgPackage = "";
        int dumpedRoots = 0;

        try {
            List<AccessibilityWindowInfo> windows = null;
            try {
                SparseArray<List<AccessibilityWindowInfo>> all = uiAutomation.getWindowsOnAllDisplays();
                if (all != null) {
                    windows = all.get(0);
                }
            } catch (Throwable ignored) {
            }
            if (windows == null) {
                windows = uiAutomation.getWindows();
            }
            if (windows != null && !windows.isEmpty()) {
                for (AccessibilityWindowInfo win : windows) {
                    if (win == null) continue;
                    if (win.getDisplayId() != 0) continue;
                    AccessibilityNodeInfo root = win.getRoot();
                    if (root != null) {
                        if (win.getType() == AccessibilityWindowInfo.TYPE_APPLICATION && fgPackage.isEmpty()) {
                            CharSequence pkg = root.getPackageName();
                            if (pkg != null) fgPackage = pkg.toString();
                        }
                        appendNodeXml(xml, root, 0, false);
                        root.recycle();
                        dumpedRoots++;
                    }
                }
            }
        } catch (Throwable ignored) {
        }

        if (dumpedRoots == 0) {
            AccessibilityNodeInfo root = uiAutomation.getRootInActiveWindow();
            // The globally active window may belong to a secondary display.
            AccessibilityWindowInfo window = root != null ? root.getWindow() : null;
            if (root == null || (Build.VERSION.SDK_INT >= 30
                    && (window == null || window.getDisplayId() != Display.DEFAULT_DISPLAY))) {
                if (root != null) root.recycle();
                out.put("ok", false);
                out.put("error", "no active main-display accessibility window");
                return out;
            }
            CharSequence pkg = root.getPackageName();
            if (pkg != null) fgPackage = pkg.toString();
            appendNodeXml(xml, root, 0, false);
            root.recycle();
        }

        xml.append("</hierarchy>");
        out.put("ok", true);
        out.put("xml", xml.toString());
        out.put("package", fgPackage);
        return out;
    }

    private static void appendNodeXml(StringBuilder sb, AccessibilityNodeInfo node, int depth, boolean isVirtual) {
        if (node == null || depth > 40) return;

        Rect bounds = new Rect();
        node.getBoundsInScreen(bounds);

        if (!node.isVisibleToUser()) {
            if (!isVirtual || (bounds.isEmpty() && node.getChildCount() <= 0)) {
                return;
            }
        }

        sb.append("<node");
        appendAttr(sb, "text", csToStr(node.getText()));
        appendAttr(sb, "resource-id", csToStr(node.getViewIdResourceName()));
        appendAttr(sb, "class", csToStr(node.getClassName()));
        appendAttr(sb, "package", csToStr(node.getPackageName()));
        appendAttr(sb, "content-desc", csToStr(node.getContentDescription()));
        appendAttr(sb, "checkable", node.isCheckable() ? "true" : "false");
        appendAttr(sb, "checked", node.isChecked() ? "true" : "false");
        appendAttr(sb, "clickable", node.isClickable() ? "true" : "false");
        appendAttr(sb, "enabled", node.isEnabled() ? "true" : "false");
        appendAttr(sb, "focused", node.isFocused() ? "true" : "false");
        appendAttr(sb, "scrollable", node.isScrollable() ? "true" : "false");
        appendAttr(sb, "long-clickable", node.isLongClickable() ? "true" : "false");
        appendAttr(sb, "password", node.isPassword() ? "true" : "false");
        appendAttr(sb, "editable", node.isEditable() ? "true" : "false");
        sb.append(" bounds=\"[")
            .append(bounds.left).append(',').append(bounds.top)
            .append("][")
            .append(bounds.right).append(',').append(bounds.bottom)
            .append("]\"");

        int childCount = node.getChildCount();
        if (childCount <= 0) {
            sb.append("/>");
            return;
        }
        sb.append('>');
        for (int i = 0; i < childCount; i++) {
            AccessibilityNodeInfo child = node.getChild(i);
            if (child != null) {
                appendNodeXml(sb, child, depth + 1, isVirtual);
                child.recycle();
            }
        }
        sb.append("</node>");
    }

    private static String csToStr(CharSequence cs) {
        return cs == null ? "" : cs.toString();
    }

    private static void appendAttr(StringBuilder sb, String key, String val) {
        sb.append(' ').append(key).append("=\"");
        for (int i = 0; i < val.length(); i++) {
            char c = val.charAt(i);
            switch (c) {
                case '&': sb.append("&amp;"); break;
                case '<': sb.append("&lt;"); break;
                case '>': sb.append("&gt;"); break;
                case '"': sb.append("&quot;"); break;
                case '\'': sb.append("&apos;"); break;
                default:
                    if (c >= 0x20 || c == '\t' || c == '\n' || c == '\r') {
                        sb.append(c);
                    }
                    break;
            }
        }
        sb.append('"');
    }

    private static Bitmap copyImageToBitmap(Image img) {
        if (img == null) return null;
        Image.Plane[] planes = img.getPlanes();
        if (planes == null || planes.length == 0) {
            return null;
        }
        ByteBuffer buffer = planes[0].getBuffer();
        buffer.rewind();
        int pixelStride = planes[0].getPixelStride();
        int rowStride = planes[0].getRowStride();
        int imgW = img.getWidth();
        int imgH = img.getHeight();
        int rowPadding = rowStride - pixelStride * imgW;
        int bufW = imgW + (pixelStride > 0 ? rowPadding / pixelStride : 0);
        Bitmap full = Bitmap.createBitmap(bufW, imgH, Bitmap.Config.ARGB_8888);
        full.copyPixelsFromBuffer(buffer);
        if (bufW != imgW) {
            Bitmap cropped = Bitmap.createBitmap(full, 0, 0, imgW, imgH);
            full.recycle();
            return cropped;
        }
        return full;
    }

    private static Bitmap acquireRawScreenshotBitmap(int displayId, JSONObject errOut) throws Exception {
        if (displayId > 0) {
            if (displayId != virtualDisplayId || virtualImageReader == null) {
                errOut.put("ok", false);
                errOut.put("error", "virtual display #" + displayId + " is not active");
                return null;
            }
            synchronized (vdisplayLock) {
                try {
                    Image fresh = virtualImageReader.acquireLatestImage();
                    if (fresh != null) {
                        if (latestVirtualImage != null) {
                            try {
                                latestVirtualImage.close();
                            } catch (Throwable ignored) {
                            }
                        }
                        latestVirtualImage = fresh;
                        virtualFrameSeq++;
                    }
                } catch (Throwable ignored) {
                }
                if (latestVirtualImage == null) {
                    errOut.put("ok", false);
                    errOut.put("error", "virtual display has no rendered frame yet; launch an app first");
                    return null;
                }
                Bitmap copied = copyImageToBitmap(latestVirtualImage);
                if (copied == null) {
                    errOut.put("ok", false);
                    errOut.put("error", "virtual display image has no planes");
                    return null;
                }
                return copied;
            }
        }
        if (uiAutomation == null) {
            errOut.put("ok", false);
            errOut.put("error", "UiAutomation unavailable");
            return null;
        }
        Bitmap shot = uiAutomation.takeScreenshot();
        if (shot == null) {
            errOut.put("ok", false);
            errOut.put("error", "takeScreenshot returned null");
            return null;
        }
        return shot;
    }

    private static JSONObject captureScreenshot(int quality, int displayId) throws Exception {
        return captureScreenshot(quality, displayId, 1080);
    }

    private static JSONObject captureScreenshot(int quality, int displayId, int maxDim) throws Exception {
        JSONObject out = new JSONObject();
        Bitmap bmp = acquireRawScreenshotBitmap(displayId, out);
        if (bmp == null) {
            return out;
        }

        Bitmap target = bmp;
        try {
            int effMaxDim = Math.max(240, Math.min(2160, maxDim));
            int w = bmp.getWidth();
            int h = bmp.getHeight();
            if (Math.max(w, h) > effMaxDim) {
                float scale = (float) effMaxDim / Math.max(w, h);
                target = Bitmap.createScaledBitmap(
                    bmp,
                    Math.max(1, Math.round(w * scale)),
                    Math.max(1, Math.round(h * scale)),
                    true
                );
            }
            ByteArrayOutputStream bos = new ByteArrayOutputStream(65536);
            int q = Math.max(30, Math.min(95, quality));
            target.compress(Bitmap.CompressFormat.JPEG, q, bos);
            String b64 = Base64.encodeToString(bos.toByteArray(), Base64.NO_WRAP);
            out.put("ok", true);
            out.put("mime", "image/jpeg");
            out.put("b64", b64);
            return out;
        } finally {
            if (target != bmp) target.recycle();
            bmp.recycle();
        }
    }

    private static JSONObject captureVirtualDisplayScreenshot(int quality, int maxDim, long sinceSeq) throws Exception {
        JSONObject out = new JSONObject();
        if (virtualDisplay == null || virtualDisplayId <= 0 || virtualImageReader == null) {
            out.put("ok", true);
            out.put("state", "inactive");
            return out;
        }

        Bitmap bmp;
        long seq;
        int dispId;
        int vw;
        int vh;
        synchronized (vdisplayLock) {
            if (virtualDisplay == null || virtualDisplayId <= 0 || virtualImageReader == null) {
                out.put("ok", true);
                out.put("state", "inactive");
                return out;
            }
            try {
                Image fresh = virtualImageReader.acquireLatestImage();
                if (fresh != null) {
                    if (latestVirtualImage != null) {
                        try {
                            latestVirtualImage.close();
                        } catch (Throwable ignored) {
                        }
                    }
                    latestVirtualImage = fresh;
                    virtualFrameSeq++;
                }
            } catch (Throwable ignored) {
            }
            dispId = virtualDisplayId;
            vw = virtualWidth;
            vh = virtualHeight;
            if (latestVirtualImage == null) {
                out.put("ok", true);
                out.put("state", "waiting_frame");
                out.put("display_id", dispId);
                out.put("width", vw);
                out.put("height", vh);
                return out;
            }
            if (sinceSeq > 0 && virtualFrameSeq == sinceSeq) {
                out.put("ok", true);
                out.put("state", "unchanged");
                out.put("frame_seq", virtualFrameSeq);
                out.put("display_id", dispId);
                out.put("width", vw);
                out.put("height", vh);
                return out;
            }
            bmp = copyImageToBitmap(latestVirtualImage);
            seq = virtualFrameSeq;
        }

        if (bmp == null) {
            out.put("ok", false);
            out.put("error", "virtual display image has no planes");
            return out;
        }

        Bitmap target = bmp;
        try {
            int effMaxDim = Math.max(240, Math.min(2160, maxDim));
            int w = bmp.getWidth();
            int h = bmp.getHeight();
            if (Math.max(w, h) > effMaxDim) {
                float scale = (float) effMaxDim / Math.max(w, h);
                target = Bitmap.createScaledBitmap(
                    bmp,
                    Math.max(1, Math.round(w * scale)),
                    Math.max(1, Math.round(h * scale)),
                    true
                );
            }
            ByteArrayOutputStream bos = new ByteArrayOutputStream(32768);
            int q = Math.max(30, Math.min(95, quality));
            target.compress(Bitmap.CompressFormat.JPEG, q, bos);
            String b64 = Base64.encodeToString(bos.toByteArray(), Base64.NO_WRAP);
            out.put("ok", true);
            out.put("state", "frame");
            out.put("mime", "image/jpeg");
            out.put("b64", b64);
            out.put("frame_seq", seq);
            out.put("display_id", dispId);
            out.put("width", vw);
            out.put("height", vh);
            return out;
        } finally {
            if (target != bmp) target.recycle();
            bmp.recycle();
        }
    }

    private static JSONObject captureSomScreenshot(
        int quality,
        int displayId,
        int srcWidth,
        int srcHeight,
        JSONArray marks
    ) throws Exception {
        JSONObject out = new JSONObject();
        Bitmap bmp = acquireRawScreenshotBitmap(displayId, out);
        if (bmp == null) {
            return out;
        }

        Bitmap scaled = bmp;
        Bitmap canvasBmp = null;
        try {
            int maxDim = 1080;
            int rawW = bmp.getWidth();
            int rawH = bmp.getHeight();
            if (Math.max(rawW, rawH) > maxDim) {
                float scale = (float) maxDim / Math.max(rawW, rawH);
                scaled = Bitmap.createScaledBitmap(
                    bmp,
                    Math.max(1, Math.round(rawW * scale)),
                    Math.max(1, Math.round(rawH * scale)),
                    true
                );
            }
            if (scaled.isMutable() && scaled.getConfig() == Bitmap.Config.ARGB_8888) {
                canvasBmp = scaled;
            } else {
                canvasBmp = scaled.copy(Bitmap.Config.ARGB_8888, true);
            }
            if (canvasBmp == null) {
                out.put("ok", false);
                out.put("error", "failed to allocate mutable ARGB_8888 bitmap for SoM");
                return out;
            }

            int effSrcW = srcWidth > 0 ? srcWidth : rawW;
            int effSrcH = srcHeight > 0 ? srcHeight : rawH;
            int drawnCount = drawSomMarks(canvasBmp, effSrcW, effSrcH, marks);

            ByteArrayOutputStream bos = new ByteArrayOutputStream(65536);
            int q = Math.max(45, Math.min(95, quality));
            canvasBmp.compress(Bitmap.CompressFormat.JPEG, q, bos);
            String b64 = Base64.encodeToString(bos.toByteArray(), Base64.NO_WRAP);
            out.put("ok", true);
            out.put("mime", "image/jpeg");
            out.put("b64", b64);
            out.put("som_count", drawnCount);
            out.put("width", canvasBmp.getWidth());
            out.put("height", canvasBmp.getHeight());
            return out;
        } finally {
            if (canvasBmp != null && canvasBmp != scaled && canvasBmp != bmp) {
                canvasBmp.recycle();
            }
            if (scaled != bmp) {
                scaled.recycle();
            }
            bmp.recycle();
        }
    }

    private static int drawSomMarks(Bitmap canvasBmp, int srcWidth, int srcHeight, JSONArray marks) {
        if (marks == null || marks.length() == 0) {
            return 0;
        }
        int canvasW = canvasBmp.getWidth();
        int canvasH = canvasBmp.getHeight();
        float sx = (float) canvasW / Math.max(1, srcWidth);
        float sy = (float) canvasH / Math.max(1, srcHeight);

        final int[] palette = new int[] {
            0xFFE53935,
            0xFF1E88E5,
            0xFF2E7D32,
            0xFFF4511E,
            0xFF8E24AA,
            0xFF00897B
        };

        Canvas canvas = new Canvas(canvasBmp);
        Paint haloPaint = new Paint(Paint.ANTI_ALIAS_FLAG);
        haloPaint.setStyle(Paint.Style.STROKE);
        haloPaint.setStrokeWidth(4.5f);
        haloPaint.setColor(0xCCFFFFFF);

        Paint boxPaint = new Paint(Paint.ANTI_ALIAS_FLAG);
        boxPaint.setStyle(Paint.Style.STROKE);
        boxPaint.setStrokeWidth(2.6f);
        DashPathEffect scrollDash = new DashPathEffect(new float[] {10f, 6f}, 0f);

        Paint badgeBgPaint = new Paint(Paint.ANTI_ALIAS_FLAG);
        badgeBgPaint.setStyle(Paint.Style.FILL);

        Paint badgeBorderPaint = new Paint(Paint.ANTI_ALIAS_FLAG);
        badgeBorderPaint.setStyle(Paint.Style.STROKE);
        badgeBorderPaint.setStrokeWidth(1.5f);
        badgeBorderPaint.setColor(Color.WHITE);

        float textSize = Math.max(15f, Math.min(24f, canvasW * 0.022f));
        Paint textPaint = new Paint(Paint.ANTI_ALIAS_FLAG);
        textPaint.setColor(Color.WHITE);
        textPaint.setTextSize(textSize);
        Typeface tf = resolveSomTypeface();
        if (tf != null) {
            textPaint.setTypeface(tf);
        }
        if (tf == null || !tf.isBold()) {
            textPaint.setFakeBoldText(true);
        }

        Paint.FontMetrics fm = textPaint.getFontMetrics();
        float textH = fm.descent - fm.ascent;
        float padV = Math.max(3f, textSize * 0.18f);
        float padH = Math.max(6f, textSize * 0.34f);
        float badgeH = textH + padV * 2f;

        ArrayList<RectF> placedBadges = new ArrayList<>();
        int drawn = 0;

        for (int i = 0; i < marks.length(); i++) {
            JSONObject m = marks.optJSONObject(i);
            if (m == null) continue;
            int id = m.optInt("id", -1);
            if (id <= 0) continue;

            float x1 = Math.max(1f, Math.min(canvasW - 1f, m.optInt("l", 0) * sx));
            float y1 = Math.max(1f, Math.min(canvasH - 1f, m.optInt("t", 0) * sy));
            float x2 = Math.max(1f, Math.min(canvasW - 1f, m.optInt("r", 0) * sx));
            float y2 = Math.max(1f, Math.min(canvasH - 1f, m.optInt("b", 0) * sy));
            if (x2 - x1 < 4f || y2 - y1 < 4f) continue;

            String kind = m.optString("k", "click");
            int baseColor = "edit".equals(kind)
                ? 0xFF1565C0
                : palette[(id - 1) % palette.length];
            boolean isScroll = "scroll".equals(kind);

            haloPaint.setPathEffect(isScroll ? scrollDash : null);
            boxPaint.setPathEffect(isScroll ? scrollDash : null);
            boxPaint.setColor(baseColor);

            RectF boxRect = new RectF(x1, y1, x2, y2);
            canvas.drawRoundRect(boxRect, 6f, 6f, haloPaint);
            canvas.drawRoundRect(boxRect, 6f, 6f, boxPaint);

            String label = String.valueOf(id);
            float textW = textPaint.measureText(label);
            float badgeW = Math.max(badgeH, textW + padH * 2f);

            float maxBx = Math.max(2f, canvasW - badgeW - 2f);
            float maxBy = Math.max(2f, canvasH - badgeH - 2f);

            float[][] candidates = new float[][] {
                { x1, y1 - badgeH - 1f },
                { x1 + 2f, y1 + 2f },
                { x2 - badgeW, y1 - badgeH - 1f },
                { x2 - badgeW - 2f, y1 + 2f },
                { x1 + 2f, y2 - badgeH - 2f },
                { x1, y2 + 1f }
            };

            RectF bestRect = null;
            float bestOverlap = Float.MAX_VALUE;
            for (float[] cand : candidates) {
                float bx = Math.max(2f, Math.min(maxBx, cand[0]));
                float by = Math.max(2f, Math.min(maxBy, cand[1]));
                RectF r = new RectF(bx, by, bx + badgeW, by + badgeH);
                float overlap = totalBadgeOverlap(r, placedBadges);
                if (overlap < bestOverlap) {
                    bestOverlap = overlap;
                    bestRect = r;
                    if (overlap == 0f) break;
                }
            }

            if (bestRect != null) {
                placedBadges.add(bestRect);
                int badgeColor = (baseColor & 0x00FFFFFF) | 0xEA000000;
                badgeBgPaint.setColor(badgeColor);
                canvas.drawRoundRect(bestRect, 6f, 6f, badgeBgPaint);
                canvas.drawRoundRect(bestRect, 6f, 6f, badgeBorderPaint);
                float tx = bestRect.left + (badgeW - textW) * 0.5f;
                float ty = bestRect.top + padV - fm.ascent;
                canvas.drawText(label, tx, ty, textPaint);
            }
            drawn++;
        }
        return drawn;
    }

    private static Typeface resolveSomTypeface() {
        if (somTypefaceResolved) {
            return somTypeface;
        }
        somTypefaceResolved = true;
        if (Typeface.DEFAULT_BOLD == null && Typeface.SANS_SERIF == null) {
            try {
                Method m = Typeface.class.getDeclaredMethod("loadPreinstalledSystemFontMap");
                m.setAccessible(true);
                m.invoke(null);
            } catch (Throwable ignored) {
            }
        }
        if (Typeface.DEFAULT_BOLD != null) {
            somTypeface = Typeface.DEFAULT_BOLD;
            return somTypeface;
        }
        if (Typeface.SANS_SERIF != null) {
            try {
                Typeface bold = Typeface.create(Typeface.SANS_SERIF, Typeface.BOLD);
                if (bold != null) {
                    somTypeface = bold;
                    return somTypeface;
                }
            } catch (Throwable ignored) {
            }
        }
        String[] fontPaths = new String[] {
            "/system/fonts/Roboto-Bold.ttf",
            "/system/fonts/DroidSans-Bold.ttf",
            "/system/fonts/Roboto-Regular.ttf",
            "/system/fonts/DroidSans.ttf",
            "/system/fonts/DroidSansMono.ttf",
            "/system/fonts/NotoSansCJK-Bold.ttc"
        };
        for (String path : fontPaths) {
            try {
                File f = new File(path);
                if (f.isFile()) {
                    Typeface tf = Typeface.createFromFile(f);
                    if (tf != null) {
                        somTypeface = tf;
                        return somTypeface;
                    }
                }
            } catch (Throwable ignored) {
            }
        }
        return null;
    }

    private static float totalBadgeOverlap(RectF cand, ArrayList<RectF> placed) {
        float sum = 0f;
        for (int i = 0; i < placed.size(); i++) {
            RectF p = placed.get(i);
            float ox = Math.min(cand.right, p.right) - Math.max(cand.left, p.left);
            float oy = Math.min(cand.bottom, p.bottom) - Math.max(cand.top, p.top);
            if (ox > 0f && oy > 0f) {
                sum += ox * oy;
            }
        }
        return sum;
    }

    private static JSONArray listLaunchableApps() throws Exception {
        JSONArray arr = new JSONArray();
        if (systemContext == null) {
            throw new IllegalStateException("systemContext unavailable");
        }
        PackageManager pm = systemContext.getPackageManager();
        Intent intent = new Intent(Intent.ACTION_MAIN);
        intent.addCategory(Intent.CATEGORY_LAUNCHER);
        List<ResolveInfo> list = pm.queryIntentActivities(intent, 0);
        if (list != null) {
            for (ResolveInfo ri : list) {
                if (ri.activityInfo == null) continue;
                String pkg = ri.activityInfo.packageName;
                String cls = ri.activityInfo.name;
                CharSequence labelCs = ri.loadLabel(pm);
                String label = labelCs != null ? labelCs.toString().trim() : "";
                JSONObject item = new JSONObject();
                item.put("package", pkg);
                item.put("label", label);
                item.put("activity", pkg + "/" + cls);
                arr.put(item);
            }
        }
        return arr;
    }

    private static void setClipboard(String text) throws Exception {
        if (clipboardService == null) {
            throw new IllegalStateException("clipboard binder unavailable");
        }
        ClipData clip = ClipData.newPlainText("minharness", text);
        String pkg = "com.android.shell";
        for (Method m : clipboardService.getClass().getMethods()) {
            if (!"setPrimaryClip".equals(m.getName())) continue;
            Object[] callArgs = buildClipArgs(m.getParameterTypes(), clip, pkg);
            if (callArgs != null) {
                m.invoke(clipboardService, callArgs);
                return;
            }
        }
        throw new NoSuchMethodException("no compatible IClipboard.setPrimaryClip signature");
    }

    private static String getClipboard() throws Exception {
        if (clipboardService == null) {
            throw new IllegalStateException("clipboard binder unavailable");
        }
        String pkg = "com.android.shell";
        for (Method m : clipboardService.getClass().getMethods()) {
            if (!"getPrimaryClip".equals(m.getName())) continue;
            Object[] callArgs = buildGetClipArgs(m.getParameterTypes(), pkg);
            if (callArgs != null) {
                Object res = m.invoke(clipboardService, callArgs);
                if (res instanceof ClipData) {
                    ClipData cd = (ClipData) res;
                    if (cd.getItemCount() > 0 && cd.getItemAt(0).getText() != null) {
                        return cd.getItemAt(0).getText().toString();
                    }
                }
                return "";
            }
        }
        throw new NoSuchMethodException("no compatible IClipboard.getPrimaryClip signature");
    }

    private static Object[] buildClipArgs(Class<?>[] params, ClipData clip, String pkg) {
        if (params.length == 0 || !ClipData.class.isAssignableFrom(params[0])) return null;
        Object[] args = new Object[params.length];
        args[0] = clip;
        int strCount = 0;
        for (int i = 1; i < params.length; i++) {
            Class<?> p = params[i];
            if (p == String.class) {
                args[i] = (strCount == 0) ? pkg : null;
                strCount++;
            } else if (p == int.class || p == Integer.class) {
                args[i] = 0;
            } else if (p == boolean.class || p == Boolean.class) {
                args[i] = false;
            } else {
                args[i] = null;
            }
        }
        return args;
    }

    private static Object[] buildGetClipArgs(Class<?>[] params, String pkg) {
        Object[] args = new Object[params.length];
        int strCount = 0;
        for (int i = 0; i < params.length; i++) {
            Class<?> p = params[i];
            if (p == String.class) {
                args[i] = (strCount == 0) ? pkg : null;
                strCount++;
            } else if (p == int.class || p == Integer.class) {
                args[i] = 0;
            } else if (p == boolean.class || p == Boolean.class) {
                args[i] = false;
            } else {
                args[i] = null;
            }
        }
        return args;
    }
}
