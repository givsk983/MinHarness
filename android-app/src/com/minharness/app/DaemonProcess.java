package com.minharness.app;

/** Only a daemon with this installation's private arguments may receive TERM. */
final class DaemonProcess {
    private DaemonProcess() {}

    static String q(String s) {
        return "'" + s.replace("'", "'\\''") + "'";
    }

    static String stopCommand(String pkg, String binary, String config, String token, String pidFile) {
        // Pin the proc directory so a recycled PID cannot satisfy a later check on the old path.
        // A replaced APK may have a deleted executable under its former package directory.
        return "file=" + q(pidFile) + "; " +
            "[ ! -L \"$file\" ] || exit 1; [ -f \"$file\" ] || exit 0; " +
            "p=$(cat \"$file\") || exit 1; " +
            "case \"$p\" in ''|0*|1|*[!0-9]*|????????*) exit 0;; esac; " +
            "cd /proc/$p 2>/dev/null || exit 0; " +
            "exe=$(readlink exe) || exit 0; " +
            "case \"$exe\" in " + q(binary) + ") ;; " +
            "/data/app/*/" + q(pkg + "-") + "*/lib/arm64/'libminharness.so (deleted)') " +
            "exe=${exe%' (deleted)'};; *) exit 0;; esac; " +
            "grep -q '^Uid:[[:space:]]*0[[:space:]]' status || exit 0; " +
            "addr=$(tr '\\000' '\\n' < cmdline | sed -n '8p'); " +
            "expected=$(printf '%s\\000' \"$exe\" --config " + q(config) +
            " --transport local serve --bind \"$addr\" --auth-token-file " + q(token) +
            " | sha256sum) || exit 1; " +
            "actual=$(sha256sum < cmdline) || exit 0; " +
            "[ -n \"$expected\" ] && [ \"$actual\" = \"$expected\" ] || exit 0; " +
            "[ -e stat ] || exit 0; kill -TERM \"$p\" || exit 1; " +
            "i=0; while [ -L exe ] && [ $i -lt 60 ]; do sleep 0.05; i=$((i+1)); done; " +
            "[ ! -L exe ] || exit 1; " +
            "[ \"$(cat \"$file\")\" != \"$p\" ] || rm -f \"$file\"";
    }
}
