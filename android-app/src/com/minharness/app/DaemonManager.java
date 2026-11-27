package com.minharness.app;

import android.content.Context;
import org.json.JSONObject;
import java.io.BufferedReader;
import java.io.File;
import java.io.FileInputStream;
import java.io.FileOutputStream;
import java.io.InputStreamReader;
import java.io.RandomAccessFile;
import java.nio.charset.StandardCharsets;
import java.security.SecureRandom;
import java.util.concurrent.TimeUnit;

public final class DaemonManager {
    public static final String BIND_ADDR = "127.0.0.1:18080";
    public static final String BASE_URL = "http://" + BIND_ADDR;
    private static final long MAX_LOG_BYTES = 2 * 1024 * 1024; // 2MB log rotation cap

    public static File getConfigFile(Context ctx) {
        return new File(ctx.getFilesDir(), "minharness.toml");
    }

    public static File getAuthTokenFile(Context ctx) {
        return new File(ctx.getFilesDir(), ".auth_token");
    }

    public static File getLogFile(Context ctx) {
        return new File(ctx.getFilesDir(), "daemon.log");
    }

    public static File getPidFile(Context ctx) {
        return new File(ctx.getFilesDir(), "daemon.pid");
    }

    public static File getTrajectoriesDir(Context ctx) {
        File dir = new File(ctx.getFilesDir(), "trajectories");
        if (!dir.exists()) {
            dir.mkdirs();
        }
        return dir;
    }

    public static File getBinaryFile(Context ctx) {
        return new File(ctx.getApplicationInfo().nativeLibraryDir, "libminharness.so");
    }

    /**
     * Detect whether the running local daemon was launched from an older/replaced APK binary
     * so MainActivity can restart it seamlessly after an APK upgrade.
     */
    public static boolean isRunningDaemonOutdated(Context ctx, JSONObject status) {
        if (status == null) return false;
        File bin = getBinaryFile(ctx);
        if (!bin.exists()) return false;

        String runningBin = status.optString("daemon_binary", "").trim();
        if (runningBin.isEmpty() || runningBin.contains("(deleted)")) {
            return true;
        }
        try {
            String expected = bin.getCanonicalPath();
            String normalizedRunning = new File(runningBin).getCanonicalPath();
            if (!expected.equals(normalizedRunning)) {
                return true;
            }
        } catch (Exception e) {
            if (!bin.getAbsolutePath().equals(runningBin)) {
                return true;
            }
        }

        long runningSize = status.optLong("daemon_binary_size", -1L);
        if (runningSize > 0 && bin.length() != runningSize) {
            return true;
        }
        long runningMtime = status.optLong("daemon_binary_mtime_ms", -1L);
        if (runningMtime > 0 && Math.abs(bin.lastModified() - runningMtime) > 2000L) {
            return true;
        }
        return false;
    }

    /**
     * Get or generate a cryptographically random 256-bit local API bearer token stored in
     * app-private storage (0600, owned by this app's UID) so no third-party Android app can read it.
     */
    public static synchronized String getOrCreateAuthToken(Context ctx) {
        File f = getAuthTokenFile(ctx);
        if (f.exists() && f.length() >= 32) {
            try (FileInputStream fis = new FileInputStream(f)) {
                byte[] buf = new byte[(int) Math.min(f.length(), 256)];
                int n = fis.read(buf);
                if (n > 0) {
                    String tok = new String(buf, 0, n, StandardCharsets.UTF_8).trim();
                    if (tok.length() >= 32) {
                        return tok;
                    }
                }
            } catch (Exception ignored) {
            }
        }
        byte[] rnd = new byte[32];
        new SecureRandom().nextBytes(rnd);
        StringBuilder sb = new StringBuilder(64);
        for (byte b : rnd) {
            sb.append(String.format("%02x", b & 0xff));
        }
        String token = sb.toString();
        try (FileOutputStream fos = new FileOutputStream(f)) {
            fos.write((token + "\n").getBytes(StandardCharsets.UTF_8));
        } catch (Exception ignored) {
        }
        f.setReadable(false, false);
        f.setReadable(true, true);
        f.setWritable(false, false);
        f.setWritable(true, true);
        return token;
    }

    public static void ensureDefaultConfig(Context ctx) throws Exception {
        File cfg = getConfigFile(ctx);
        if (cfg.exists() && cfg.length() > 10) {
            return;
        }
        File trajDir = getTrajectoriesDir(ctx);
        String toml =
            "[model]\n" +
            "base_url = \"https://api.deepseek.com\"\n" +
            "model = \"deepseek-flash\"\n" +
            "reasoning_effort = \"high\"\n" +
            "provider_dialect = \"auto\"\n" +
            "api_key = \"\"\n" +
            "temperature = 0.1\n" +
            "max_tokens = 16384\n" +
            "timeout_secs = 120\n\n" +
            "[device]\n" +
            "transport = \"local\"\n" +
            "serial = \"\"\n" +
            "use_root = true\n" +
            "text_input = \"auto\"\n" +
            "capture_screenshots = true\n" +
            "enable_dex_bridge = true\n" +
            "command_timeout_secs = 25\n" +
            "github_proxy = \"\"\n\n" +
            "[agent]\n" +
            "max_steps = 40\n" +
            "settle_delay_ms = 650\n" +
            "stuck_threshold = 2\n" +
            "include_shell_tool = true\n" +
            "enable_vision = false\n" +
            "enable_streaming = true\n" +
            "max_sessions = 60\n" +
            "data_dir = \"" + trajDir.getAbsolutePath().replace("\\", "\\\\") + "\"\n\n" +
            "[policy]\n" +
            "mode = \"safe_gui\"\n" +
            "enable_volume_killswitch = true\n" +
            "full_auto_protect_payments = true\n" +
            "extra_sensitive_keywords = []\n\n" +
            "[server]\n" +
            "bind = \"" + BIND_ADDR + "\"\n\n" +
            "[dev]\n" +
            "enabled = true\n" +
            "sdk_dir = \"/data/local/tmp/mh-sdk\"\n" +
            "projects_dir = \"/data/local/tmp/mh-projects\"\n" +
            "build_timeout_secs = 180\n";
        try (FileOutputStream fos = new FileOutputStream(cfg)) {
            fos.write(toml.getBytes(StandardCharsets.UTF_8));
        }
    }

    public static boolean checkRoot() {
        try {
            String out = execSu("id -u");
            return "0".equals(out.trim());
        } catch (Exception e) {
            return false;
        }
    }

    public static String startDaemon(Context ctx) throws Exception {
        ensureDefaultConfig(ctx);
        String token = getOrCreateAuthToken(ctx);
        HarnessApi.setAuthToken(token);

        File bin = getBinaryFile(ctx);
        if (!bin.exists()) {
            throw new IllegalStateException("找不到内置 Rust 引擎: " + bin.getAbsolutePath());
        }
        if (!checkRoot()) {
            throw new IllegalStateException("未获取 Root 权限，请先在 KernelSU 管理器中为 MinHarness 授予超级用户权限");
        }

        File cfg = getConfigFile(ctx);
        File tokFile = getAuthTokenFile(ctx);
        File log = getLogFile(ctx);
        File pid = getPidFile(ctx);
        File traj = getTrajectoriesDir(ctx);

        // Rotate oversized daemon log so it never consumes unlimited storage
        if (log.exists() && log.length() > MAX_LOG_BYTES) {
            File oldLog = new File(ctx.getFilesDir(), "daemon.log.old");
            if (oldLog.exists()) oldLog.delete();
            log.renameTo(oldLog);
        }

        // Stop any previous instance cleanly (including KSU module `minharness` binary if conflicting on port 18080)
        String cmd =
            "if [ -f " + q(pid.getAbsolutePath()) + " ]; then kill $(cat " + q(pid.getAbsolutePath()) + ") 2>/dev/null || true; fi; " +
            "killall libminharness.so 2>/dev/null || true; " +
            "killall minharness 2>/dev/null || true; " +
            "sleep 0.25; " +
            "chmod 755 " + q(bin.getAbsolutePath()) + " 2>/dev/null || true; " +
            "mkdir -p " + q(traj.getAbsolutePath()) + "; " +
            "echo '=== MinHarness daemon launch ===' >> " + q(log.getAbsolutePath()) + "; " +
            "MH_TRANSPORT=local MH_DATA_DIR=" + q(traj.getAbsolutePath()) + " " +
            "nohup " + q(bin.getAbsolutePath()) + " --config " + q(cfg.getAbsolutePath()) +
            " --transport local serve --bind " + BIND_ADDR +
            " --auth-token-file " + q(tokFile.getAbsolutePath()) +
            " >> " + q(log.getAbsolutePath()) + " 2>&1 </dev/null & " +
            "PID=$!; echo $PID > " + q(pid.getAbsolutePath()) + "; " +
            "echo -900 > /proc/$PID/oom_score_adj 2>/dev/null || true; " +
            "echo $PID";

        String startedPid = execSu(cmd).trim();

        for (int i = 0; i < 25; i++) {
            if (HarnessApi.isAlive()) {
                return "引擎已就绪 (PID " + startedPid + ")";
            }
            Thread.sleep(150);
        }
        throw new IllegalStateException("引擎启动超时，日志如下:\n" + readLogTail(ctx, 1200));
    }

    public static void stopDaemon(Context ctx) {
        try {
            File pid = getPidFile(ctx);
            execSu(
                "if [ -f " + q(pid.getAbsolutePath()) + " ]; then kill $(cat " + q(pid.getAbsolutePath()) + ") 2>/dev/null || true; rm -f " + q(pid.getAbsolutePath()) + "; fi; " +
                "killall libminharness.so 2>/dev/null || true; " +
                "killall minharness 2>/dev/null || true"
            );
        } catch (Exception ignored) {
        }
    }

    public static String readLogTail(Context ctx, int maxBytes) {
        File log = getLogFile(ctx);
        if (!log.exists()) {
            return "(暂无日志)";
        }
        try (RandomAccessFile raf = new RandomAccessFile(log, "r")) {
            long len = raf.length();
            long start = Math.max(0, len - maxBytes);
            raf.seek(start);
            byte[] buf = new byte[(int) (len - start)];
            raf.readFully(buf);
            String raw = new String(buf, StandardCharsets.UTF_8);
            return raw.replaceAll("\u001B\\[[;\\d]*[ -/]*[@-~]", "");
        } catch (Exception e) {
            return "读取日志失败: " + e.getMessage();
        }
    }

    public static String execSu(String command) throws Exception {
        Process proc = new ProcessBuilder("su", "-c", command)
            .redirectErrorStream(true)
            .start();
        StringBuilder sb = new StringBuilder();
        Thread reader = new Thread(() -> {
            try (BufferedReader br = new BufferedReader(new InputStreamReader(proc.getInputStream(), StandardCharsets.UTF_8))) {
                String line;
                while ((line = br.readLine()) != null) {
                    sb.append(line).append('\n');
                }
            } catch (Exception ignored) {
            }
        });
        reader.start();
        boolean finished = proc.waitFor(15, TimeUnit.SECONDS);
        if (!finished) {
            proc.destroyForcibly();
            throw new IllegalStateException("su 命令执行超时（15秒），请检查 KernelSU 超级用户授权");
        }
        reader.join(1000);
        int code = proc.exitValue();
        if (code != 0) {
            throw new IllegalStateException("su 命令退出码 " + code + ": " + sb.toString().trim());
        }
        return sb.toString();
    }

    private static String q(String s) {
        return "'" + s.replace("'", "'\\''") + "'";
    }
}
