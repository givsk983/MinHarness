package com.minharness.app;

import java.nio.file.Files;
import java.nio.file.Path;
import java.util.List;

/** Run on a POSIX host. All proc files and the signal recipient are simulated. */
public final class DaemonProcessTest {
    private static final String PKG = "com.minharness.app";
    private static final String BIN = "/data/app/~~x/" + PKG + "-abc/lib/arm64/libminharness.so";
    private static final String CFG = "/data/user/0/" + PKG + "/files/minharness.toml";
    private static final String TOKEN = "/data/user/0/" + PKG + "/files/.auth_token";

    private static void check(Path dir, String pid, String exe, String cfg, String token,
                              int uid, boolean expected) throws Exception {
        Files.writeString(dir.resolve("pid"), pid + "\n");
        Files.writeString(dir.resolve("status"), "Uid:\t" + uid + "\t" + uid + "\n");
        Files.writeString(dir.resolve("cmdline"), String.join("\0", exe.replace(" (deleted)", ""),
                "--config", cfg, "--transport", "local", "serve", "--bind", "127.0.0.1:18081",
                "--auth-token-file", token, ""));
        String cmd = DaemonProcess.stopCommand(PKG, BIN, CFG, TOKEN, "pid");
        if (cmd.contains("killall") || cmd.contains("pkill")) throw new AssertionError("global signal");
        cmd = cmd.replace("cd /proc/$p", "test \"$p\" = 12345")
                .replace("readlink exe", "echo " + DaemonProcess.q(exe))
                .replace("kill -TERM", "echo TERM");
        if (cmd.contains("kill ")) throw new AssertionError("unmocked signal");
        Process p = new ProcessBuilder("sh", "-s").directory(dir.toFile())
                .redirectErrorStream(true).start();
        try (java.io.OutputStream out = p.getOutputStream()) {
            out.write(cmd.getBytes(java.nio.charset.StandardCharsets.UTF_8));
        }
        String result = new String(p.getInputStream().readAllBytes()).trim();
        if (p.waitFor() != 0 || !result.equals(expected ? "TERM 12345" : "")
                || Files.exists(dir.resolve("pid")) == expected) throw new AssertionError(pid + ": " + result);
    }

    public static void main(String[] args) throws Exception {
        Path dir = Files.createTempDirectory("daemon-test");
        try {
            Files.createFile(dir.resolve("stat"));
            check(dir, "12345", BIN, CFG, TOKEN, 0, true);
            check(dir, "12345", BIN.replace("-abc", "-old") + " (deleted)", CFG, TOKEN, 0, true);
            for (String pid : List.of("", "-1", "0", "1", "001", "2 3", "12345\n7", "12345678", "9999"))
                check(dir, pid, BIN, CFG, TOKEN, 0, false);
            for (String exe : List.of(BIN.replace(PKG, "com.minharness.m7test"),
                    BIN.replace(PKG, "com.minharness.m7test") + " (deleted)", "/system/bin/minharness"))
                check(dir, "12345", exe, CFG, TOKEN, 0, false);
            check(dir, "12345", BIN, CFG + ".other", TOKEN, 0, false);
            check(dir, "12345", BIN, CFG, TOKEN + ".other", 0, false);
            check(dir, "12345", BIN, CFG, TOKEN, 10532, false);
            System.out.println("17 daemon ownership cases passed");
        } finally {
            for (String file : List.of("stat", "pid", "cmdline", "status")) Files.deleteIfExists(dir.resolve(file));
            Files.delete(dir);
        }
    }
}
