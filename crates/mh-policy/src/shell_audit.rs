use crate::config::{FORBIDDEN_SHELL_BYPASSES, FORBIDDEN_SHELL_PATTERNS};

pub(crate) fn audit_pilot_java_source(src: &str) -> Option<String> {
    let lower = src.to_ascii_lowercase();
    for pat in ["/dev/block", "flash_image", "mkfs", "rm -rf /data", "setenforce 0"] {
        if lower.contains(pat) {
            return Some(format!(
                "blocked unsafe pattern '{}' inside LSPilot script source",
                pat
            ));
        }
    }
    None
}

/// Normalize shell command text against simple obfuscation (quote splicing, backslash escaping,
/// extra whitespace) before security auditing.
fn normalize_shell_for_audit(cmd: &str) -> String {
    let mut unquoted = String::with_capacity(cmd.len());
    let mut chars = cmd.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\\' => {
                // Unescape letter escapes like `r\m` -> `rm`
                if let Some(&next) = chars.peek() {
                    if next.is_ascii_alphanumeric() || next == '/' || next == '-' {
                        unquoted.push(chars.next().unwrap());
                        continue;
                    }
                }
                unquoted.push(c);
            }
            '\'' | '"' => {
                // Remove inline quote splicing like `r'm' -rf` -> `rm -rf`
            }
            '\t' | '\r' => unquoted.push(' '),
            _ => unquoted.push(c),
        }
    }

    // Collapse runs of spaces to a single space
    let mut collapsed = String::with_capacity(unquoted.len());
    let mut prev_space = false;
    for ch in unquoted.chars() {
        let lower = ch.to_ascii_lowercase();
        if lower == ' ' {
            if !prev_space {
                collapsed.push(' ');
                prev_space = true;
            }
        } else {
            collapsed.push(lower);
            prev_space = false;
        }
    }
    collapsed.trim().to_string()
}

fn check_destructive_rm(segment: &str) -> Option<String> {
    let tokens: Vec<&str> = segment.split_whitespace().collect();
    // Skip leading `busybox` / `toybox` / `su -c` wrappers
    let mut idx = 0;
    while idx < tokens.len()
        && matches!(
            tokens[idx],
            "busybox" | "toybox" | "env" | "command" | "nohup"
        )
    {
        idx += 1;
    }
    let bin = tokens.get(idx).copied()?;
    let bin_base = bin.rsplit('/').next().unwrap_or(bin);
    if bin_base != "rm" {
        return None;
    }

    let mut has_r = false;
    let mut has_f = false;
    let mut targets = Vec::new();
    for &tok in &tokens[idx + 1..] {
        if tok.starts_with('-') && tok != "--" {
            let t = tok.trim_start_matches('-');
            if t == "recursive" || t.contains('r') {
                has_r = true;
            }
            if t == "force" || t.contains('f') {
                has_f = true;
            }
        } else if tok != "--" {
            targets.push(tok);
        }
    }

    if has_r || has_f {
        for tgt in targets {
            let critical = tgt == "/"
                || tgt == "/*"
                || tgt.starts_with("/data")
                || tgt.starts_with("/system")
                || tgt.starts_with("/vendor")
                || tgt.starts_with("/product")
                || tgt.starts_with("/apex")
                || tgt.starts_with("/dev");
            if critical && !tgt.starts_with("/data/local/tmp/") {
                return Some(format!(
                    "blocked destructive rm targeting critical path '{}'",
                    tgt
                ));
            }
        }
    }
    None
}

pub(crate) fn audit_shell_command(command: &str) -> Option<String> {
    let norm = normalize_shell_for_audit(command);

    for pat in FORBIDDEN_SHELL_PATTERNS {
        if norm.contains(pat) {
            return Some(format!("blocked destructive shell pattern '{}'", pat));
        }
    }

    for pat in FORBIDDEN_SHELL_BYPASSES {
        if norm.contains(pat) {
            return Some(format!(
                "blocked shell bypass/obfuscation pattern '{}' (use typed tools instead)",
                pat
            ));
        }
    }

    // Split by shell separators and inspect individual commands for rm -r -f /data etc.
    for seg in norm.split([';', '\n', '|', '&']) {
        let seg = seg.trim();
        if let Some(msg) = check_destructive_rm(seg) {
            return Some(msg);
        }
    }

    None
}

const FORBIDDEN_SSH_SUBSTRINGS: &[&str] = &[
    "systemctl poweroff",
    "systemctl halt",
    "systemctl reboot",
    "init 0",
    "init 6",
    "> /dev/sd",
    ">/dev/sd",
    "> /dev/nvme",
    ">/dev/nvme",
    "> /dev/md",
    ">/dev/md",
    "zpool destroy",
    ":(){",
];

fn check_ssh_destructive_segment(seg: &str) -> Option<String> {
    let tokens: Vec<&str> = seg.split_whitespace().collect();
    let mut idx = 0;
    while idx < tokens.len()
        && matches!(
            tokens[idx],
            "busybox" | "toybox" | "env" | "command" | "nohup" | "sudo" | "doas"
        )
    {
        idx += 1;
    }
    let bin = tokens.get(idx).copied()?;
    let bin_base = bin.rsplit('/').next().unwrap_or(bin);

    if matches!(
        bin_base,
        "shutdown" | "poweroff" | "halt" | "wipefs" | "parted" | "fdisk" | "shred"
    ) {
        return Some(format!("blocked destructive SSH command '{}'", bin_base));
    }

    if bin_base != "rm" {
        return None;
    }

    let mut has_r = false;
    let mut has_f = false;
    let mut targets = Vec::new();
    for &tok in &tokens[idx + 1..] {
        if tok.starts_with('-') && tok != "--" {
            let t = tok.trim_start_matches('-');
            if t == "recursive" || t.contains('r') {
                has_r = true;
            }
            if t == "force" || t.contains('f') {
                has_f = true;
            }
        } else if tok != "--" {
            targets.push(tok);
        }
    }

    if has_r || has_f {
        for tgt in targets {
            let is_home_root = tgt == "~" || tgt == "~/" || tgt == "~/*";
            let is_critical_dir = [
                "/etc", "/usr", "/var", "/boot", "/home", "/root", "/bin", "/sbin", "/lib",
                "/opt", "/srv", "/mnt",
            ]
            .iter()
            .any(|p| tgt == *p || tgt.starts_with(&format!("{}/", p)))
                || tgt == "/volume"
                || tgt.starts_with("/volume");
            if is_home_root || is_critical_dir {
                return Some(format!(
                    "blocked destructive remote rm targeting critical path '{}'",
                    tgt
                ));
            }
        }
    }
    None
}

/// Audit a remote SSH command against obfuscated shell bypasses and host-destructive patterns.
pub(crate) fn audit_ssh_command(command: &str) -> Option<String> {
    if let Some(reason) = audit_shell_command(command) {
        return Some(reason);
    }
    let norm = normalize_shell_for_audit(command);
    for pat in FORBIDDEN_SSH_SUBSTRINGS {
        if norm.contains(pat) {
            return Some(format!("blocked destructive SSH pattern '{}'", pat));
        }
    }
    for seg in norm.split([';', '\n', '|', '&', '(', ')']) {
        let seg = seg.trim();
        if !seg.is_empty() {
            if let Some(msg) = check_ssh_destructive_segment(seg) {
                return Some(msg);
            }
        }
    }
    None
}

/// Detect token-level privilege escalation (`sudo`, `doas`, `su`) in shell/SSH commands.
pub(crate) fn has_privilege_escalation(command: &str) -> bool {
    let norm = normalize_shell_for_audit(command);
    for seg in norm.split([';', '\n', '|', '&', '(', ')', '`']) {
        let tokens: Vec<&str> = seg.split_whitespace().collect();
        let mut idx = 0usize;
        while idx < tokens.len() {
            let t = tokens[idx];
            if matches!(
                t,
                "do" | "then" | "else" | "if" | "elif" | "while" | "until" | "!" | "env"
                    | "command" | "nohup" | "time"
            ) || is_var_assignment(t)
            {
                idx += 1;
                continue;
            }
            break;
        }
        if let Some(cmd) = tokens.get(idx).copied() {
            let bin = cmd.rsplit('/').next().unwrap_or(cmd);
            if matches!(bin, "sudo" | "doas" | "su") {
                return true;
            }
            if bin == "xargs"
                && tokens[idx + 1..]
                    .iter()
                    .any(|a| matches!(a.rsplit('/').next().unwrap_or(a), "sudo" | "doas" | "su"))
            {
                return true;
            }
        }
    }
    false
}

/// Audit persisted Skill or Memory text against destructive shell patterns, shell bypasses,
/// and plaintext API keys / tokens / private keys.
pub fn audit_persisted_text(text: &str) -> Option<String> {
    if let Some(secret_err) = crate::privacy::find_persisted_secret_violation(text) {
        return Some(secret_err);
    }
    audit_skill_content(text)
}

pub(crate) fn audit_skill_content(text: &str) -> Option<String> {
    let norm = normalize_shell_for_audit(text);
    for pat in FORBIDDEN_SHELL_PATTERNS {
        if norm.contains(pat) {
            return Some(format!(
                "blocked unsafe destructive pattern '{}' inside skill instructions",
                pat
            ));
        }
    }
    for pat in FORBIDDEN_SHELL_BYPASSES {
        if norm.contains(pat) {
            return Some(format!(
                "blocked shell bypass pattern '{}' inside skill instructions",
                pat
            ));
        }
    }
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let nline = normalize_shell_for_audit(trimmed);
        for seg in nline.split([';', '|', '&']) {
            let tokens: Vec<&str> = seg.split_whitespace().collect();
            for i in 0..tokens.len() {
                let bin_base = tokens[i].rsplit('/').next().unwrap_or(tokens[i]);
                if bin_base == "rm" {
                    let tail = tokens[i..].join(" ");
                    if let Some(msg) = check_destructive_rm(&tail) {
                        return Some(format!("blocked unsafe skill content: {}", msg));
                    }
                }
            }
        }
    }
    None
}

pub(crate) fn audit_ksu_scripts(
    service_sh: Option<&str>,
    post_fs_data_sh: Option<&str>,
    action_sh: Option<&str>,
) -> Option<String> {
    for (name, body_opt) in [
        ("service.sh", service_sh),
        ("post-fs-data.sh", post_fs_data_sh),
        ("action.sh", action_sh),
    ] {
        let Some(body) = body_opt.filter(|s| !s.trim().is_empty()) else {
            continue;
        };
        let norm = normalize_shell_for_audit(body);
        for pat in FORBIDDEN_SHELL_PATTERNS {
            if norm.contains(pat) {
                return Some(format!(
                    "blocked unsafe pattern '{}' inside generated KSU module script '{}'",
                    pat, name
                ));
            }
        }
        for line in body.lines() {
            let trimmed = line.trim();
            if trimmed.starts_with('#') || trimmed.is_empty() {
                continue;
            }
            let nline = normalize_shell_for_audit(trimmed);
            for seg in nline.split([';', '|', '&']) {
                if let Some(msg) = check_destructive_rm(seg.trim()) {
                    return Some(format!("in {}: {}", name, msg));
                }
            }
        }
    }

    // Bootloop guard: post-fs-data.sh runs synchronously during early boot and MUST NOT block forever!
    if let Some(pfs) = post_fs_data_sh {
        let lower = pfs.to_ascii_lowercase();
        if (lower.contains("while true") || lower.contains("while :") || lower.contains("until "))
            && !lower.contains('&')
        {
            return Some(
                "blocked potential bootloop: unbounded blocking loop in post-fs-data.sh (move boot loops into late_start service.sh)"
                    .to_string(),
            );
        }
    }

    None
}

pub(crate) fn clip_chars(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        s.to_string()
    } else {
        let mut out: String = s.chars().take(max_chars.saturating_sub(1)).collect();
        out.push('…');
        out
    }
}

/// Generate a friendly Chinese fallback summary when the LLM omits `purpose` on a `shell` call.
pub fn summarize_shell_fallback(command: &str, is_readonly: bool) -> String {
    let lower = command.to_ascii_lowercase();
    let mut topics: Vec<&'static str> = Vec::new();
    let mut push_topic = |label: &'static str| {
        if !topics.contains(&label) {
            topics.push(label);
        }
    };

    if lower.contains("cpufreq") || lower.contains("/walt") || lower.contains("cpu_boost") {
        push_topic("CPU 频率/WALT 调度参数");
    }
    if lower.contains("kgsl") || lower.contains("devfreq") || lower.contains("mali") {
        push_topic("GPU 频率/功耗参数");
    }
    if lower.contains("/sys/block") || lower.contains("scheduler") || lower.contains("nr_requests") {
        push_topic("存储 I/O 调度参数");
    }
    if lower.contains("thermal") {
        push_topic("温控策略与传感器");
    }
    if lower.contains("uclamp") || lower.contains("cpuctl") || lower.contains("msm_performance") {
        push_topic("调度器 uclamp/性能参数");
    }
    if lower.contains("power_supply") || lower.contains("battery") || lower.contains("bms") {
        push_topic("电池电量计信息");
    }
    if lower.contains("getprop") {
        push_topic("Android 系统属性");
    }
    if lower.contains("dumpsys") {
        push_topic("系统服务状态");
    }
    if lower.contains("pm list") || lower.contains("pm path") || lower.contains("pm dump") {
        push_topic("已安装应用信息");
    }
    if lower.contains("/data/adb") || lower.contains("module.prop") {
        push_topic("Root/模块目录信息");
    }

    if topics.is_empty() {
        if is_readonly {
            "查询设备系统/硬件信息".to_string()
        } else {
            "执行自定义命令行脚本".to_string()
        }
    } else {
        let verb = if is_readonly { "读取" } else { "操作" };
        format!("{}{}", verb, topics.join("、"))
    }
}

fn is_shell_delim(c: char) -> bool {
    c.is_whitespace() || matches!(c, ';' | '|' | '&' | ')' | '}' | '\n' | '\r')
}

fn match_literal_at(chars: &[char], idx: usize, lit: &str) -> Option<usize> {
    let mut i = idx;
    for expected in lit.chars() {
        if chars.get(i).copied() != Some(expected) {
            return None;
        }
        i += 1;
    }
    match chars.get(i).copied() {
        None => Some(i),
        Some(next) if is_shell_delim(next) => Some(i),
        _ => None,
    }
}

fn is_valid_ident(s: &str) -> bool {
    let mut cs = s.chars();
    let Some(first) = cs.next() else {
        return false;
    };
    (first.is_ascii_alphabetic() || first == '_')
        && cs.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn is_var_assignment(tok: &str) -> bool {
    tok.split_once('=')
        .map(|(lhs, _)| is_valid_ident(lhs))
        .unwrap_or(false)
}

fn is_readonly_simple_command(tokens: &[String]) -> bool {
    let mut idx = 0usize;
    while idx < tokens.len() {
        let t = tokens[idx].as_str();
        if matches!(t, "do" | "then" | "else" | "if" | "elif" | "while" | "until" | "!") {
            idx += 1;
            continue;
        }
        if is_var_assignment(t) {
            idx += 1;
            continue;
        }
        break;
    }

    if idx >= tokens.len() {
        return true;
    }

    let first = tokens[idx].as_str();
    if matches!(first, "done" | "fi" | "esac" | ";;") {
        return true;
    }
    // `for <var> in ...` iteration header (command substitutions inside items are already checked)
    if first == "for" {
        return tokens
            .get(idx + 1)
            .map(|v| is_valid_ident(v))
            .unwrap_or(false);
    }

    // Dynamic executable name like `$CMD` cannot be statically proven read-only.
    if first.starts_with('$') {
        return false;
    }

    // Unwrap safe applet wrappers only when followed by a concrete command.
    while idx < tokens.len() {
        let base = tokens[idx].rsplit('/').next().unwrap_or(tokens[idx].as_str());
        if matches!(base, "busybox" | "toybox" | "command") {
            idx += 1;
            if base == "command" && tokens.get(idx).map(String::as_str) == Some("-p") {
                idx += 1;
            }
            if idx >= tokens.len() {
                return false;
            }
        } else {
            break;
        }
    }

    let cmd = tokens[idx].as_str();
    if cmd.starts_with('$') {
        return false;
    }
    let bin = cmd.rsplit('/').next().unwrap_or(cmd);
    let args: Vec<&str> = tokens[idx + 1..].iter().map(String::as_str).collect();

    match bin {
        // Strictly read-only POSIX / Android inspection commands
        "echo" | "printf" | "true" | "false" | "cat" | "head" | "tail" | "ls" | "stat"
        | "readlink" | "realpath" | "basename" | "dirname" | "pwd" | "wc" | "grep" | "egrep"
        | "fgrep" | "cut" | "tr" | "sort" | "uniq" | "strings" | "hexdump" | "od"
        | "sha256sum" | "md5sum" | "cksum" | "file" | "which" | "test" | "[" | "[[" | "id"
        | "whoami" | "uname" | "uptime" | "date" | "df" | "du" | "free" | "ps" | "pgrep"
        | "pidof" | "lsof" | "getprop" | "getenforce" | "lsmod" | "nproc" | "lscpu" | "ss"
        | "netstat" | "read" | "seq" | "hostname" | "lsblk" | "blkid" | "mountpoint"
        | "vmstat" | "iostat" | "mpstat" | "sensors" | "w" | "who" | "last" => true,

        "systemctl" => {
            let mut sub_idx = 0usize;
            while let Some(arg) = args.get(sub_idx) {
                if matches!(
                    *arg,
                    "--no-pager" | "-l" | "--full" | "-a" | "--all" | "-q" | "--quiet"
                ) {
                    sub_idx += 1;
                } else {
                    break;
                }
            }
            matches!(
                args.get(sub_idx).copied(),
                Some(
                    "status"
                        | "is-active"
                        | "is-enabled"
                        | "is-failed"
                        | "list-units"
                        | "list-unit-files"
                        | "list-timers"
                        | "show"
                )
            )
        }
        "journalctl" => !args.iter().any(|a| {
            a.starts_with("--vacuum")
                || matches!(
                    *a,
                    "--rotate"
                        | "--flush"
                        | "--relinquish-var"
                        | "-f"
                        | "--follow"
                        | "--setup-keys"
                        | "--update-catalog"
                )
        }),
        "docker" => {
            matches!(
                args.first().copied(),
                Some(
                    "ps" | "images" | "info" | "version" | "stats" | "logs" | "inspect" | "top"
                        | "port"
                )
            ) && !args.iter().any(|a| matches!(*a, "-f" | "--follow"))
        }
        "git" => {
            if args.iter().any(|a| {
                matches!(
                    *a,
                    "-c" | "--config-env"
                        | "--upload-pack"
                        | "--exec-path"
                        | "-d"
                        | "-D"
                        | "--delete"
                        | "-m"
                        | "-M"
                        | "--output"
                ) || a.starts_with("--upload-pack=")
                    || a.starts_with("--exec-path=")
                    || a.starts_with("--output=")
            }) {
                false
            } else {
                match args.first().copied() {
                    Some("status" | "log" | "diff" | "rev-parse" | "show") => true,
                    Some("branch") => args[1..].iter().all(|a| {
                        matches!(
                            *a,
                            "-a" | "--all"
                                | "-r"
                                | "--remotes"
                                | "-v"
                                | "-vv"
                                | "--verbose"
                                | "--list"
                                | "--show-current"
                        )
                    }),
                    Some("tag") => args[1..].iter().all(|a| matches!(*a, "-l" | "--list")),
                    Some("remote") => {
                        args.len() == 1
                            || matches!(args.get(1).copied(), Some("-v" | "--verbose" | "show"))
                    }
                    _ => false,
                }
            }
        }
        "zpool" => matches!(args.first().copied(), Some("status" | "list" | "iostat")),
        "zfs" => matches!(args.first().copied(), Some("list" | "get")),

        "sed" => !args.iter().any(|a| {
            *a == "-i"
                || a.starts_with("-i")
                || a.starts_with("--in-place")
                || a.contains("system(")
        }),
        "find" => !args.iter().any(|a| {
            matches!(
                *a,
                "-delete"
                    | "-exec"
                    | "-execdir"
                    | "-ok"
                    | "-okdir"
                    | "-fls"
                    | "-fprint"
                    | "-fprint0"
                    | "-fprintf"
            )
        }),
        "pm" => matches!(args.first().copied(), Some("list" | "path" | "dump")),
        "settings" => matches!(args.first().copied(), Some("get" | "list")),
        "dumpsys" => !args.iter().any(|a| {
            let l = a.to_ascii_lowercase();
            matches!(
                l.as_str(),
                "set" | "reset" | "unplug" | "force-idle" | "enable" | "disable" | "kill"
                    | "clear" | "write" | "step"
            )
        }),
        "dmesg" => !args
            .iter()
            .any(|a| matches!(*a, "-c" | "-C" | "--clear" | "--read-clear")),
        "logcat" => !args
            .iter()
            .any(|a| matches!(*a, "-c" | "--clear" | "-f") || a.starts_with("-f")),
        "sysctl" => !args.iter().any(|a| *a == "-w" || a.contains('=')),
        "ip" => !args.iter().any(|a| {
            matches!(
                *a,
                "add" | "del" | "delete" | "set" | "replace" | "flush" | "change"
            )
        }),
        "awk" => !args
            .iter()
            .any(|a| a.contains("system") || a.contains('>') || a.contains("getline")),

        _ => false,
    }
}

/// Conservatively determine whether a shell command is strictly read-only.
/// Returns `true` ONLY when every command (including nested `$(...)` substitutions) belongs to
/// the strict read-only allowlist and there are zero file-writing redirections.
pub fn is_readonly_shell_command(command: &str) -> bool {
    is_readonly_shell_inner(command, 0)
}

fn is_readonly_shell_inner(command: &str, depth: usize) -> bool {
    if depth > 6 {
        return false;
    }
    let trimmed = command.trim();
    if trimmed.is_empty() {
        return false;
    }

    let chars: Vec<char> = trimmed.chars().collect();
    let len = chars.len();
    let mut i = 0usize;
    let mut in_single = false;
    let mut in_double = false;
    let mut commands: Vec<Vec<String>> = Vec::new();
    let mut cur_cmd: Vec<String> = Vec::new();
    let mut cur_tok = String::new();
    let mut tok_quoted = false;

    let flush_tok = |cur_cmd: &mut Vec<String>, cur_tok: &mut String, tok_quoted: &mut bool| {
        if !cur_tok.is_empty() || *tok_quoted {
            cur_cmd.push(std::mem::take(cur_tok));
            *tok_quoted = false;
        }
    };
    let flush_cmd = |commands: &mut Vec<Vec<String>>,
                     cur_cmd: &mut Vec<String>,
                     cur_tok: &mut String,
                     tok_quoted: &mut bool| {
        flush_tok(cur_cmd, cur_tok, tok_quoted);
        if !cur_cmd.is_empty() {
            commands.push(std::mem::take(cur_cmd));
        }
    };

    while i < len {
        let c = chars[i];

        if in_single {
            if c == '\'' {
                in_single = false;
            } else {
                cur_tok.push(c);
            }
            i += 1;
            continue;
        }

        if in_double {
            if c == '\\' {
                if i + 1 < len {
                    cur_tok.push(chars[i + 1]);
                    i += 2;
                    continue;
                }
                return false;
            }
            if c == '"' {
                in_double = false;
                i += 1;
                continue;
            }
            if c == '`' {
                return false;
            }
            if c == '$' && i + 1 < len && chars[i + 1] == '(' {
                let Some((inner, next_i)) = extract_cmd_subst(&chars, i + 2) else {
                    return false;
                };
                if !is_readonly_shell_inner(&inner, depth + 1) {
                    return false;
                }
                cur_tok.push_str("_SUB_");
                i = next_i;
                continue;
            }
            cur_tok.push(c);
            i += 1;
            continue;
        }

        // Unquoted context
        match c {
            '\\' => {
                if i + 1 < len {
                    cur_tok.push(chars[i + 1]);
                    i += 2;
                } else {
                    i += 1;
                }
            }
            '\'' => {
                in_single = true;
                tok_quoted = true;
                i += 1;
            }
            '"' => {
                in_double = true;
                tok_quoted = true;
                i += 1;
            }
            '`' => return false,
            '#' if cur_tok.is_empty() && !tok_quoted => {
                while i < len && chars[i] != '\n' {
                    i += 1;
                }
            }
            '$' if i + 1 < len && chars[i + 1] == '(' => {
                let Some((inner, next_i)) = extract_cmd_subst(&chars, i + 2) else {
                    return false;
                };
                if !is_readonly_shell_inner(&inner, depth + 1) {
                    return false;
                }
                cur_tok.push_str("_SUB_");
                i = next_i;
            }
            '<' => {
                // Reject read-write `<>`
                if i + 1 < len && chars[i + 1] == '>' {
                    return false;
                }
                flush_tok(&mut cur_cmd, &mut cur_tok, &mut tok_quoted);
                i += 1;
            }
            '>' => {
                // Reject append `>>` or clobber `>|`
                if i + 1 < len && matches!(chars[i + 1], '>' | '|') {
                    return false;
                }
                // Consume optional fd prefix ("1" or "2") if it's the sole unquoted token
                if !tok_quoted && (cur_tok == "1" || cur_tok == "2") {
                    cur_tok.clear();
                } else {
                    flush_tok(&mut cur_cmd, &mut cur_tok, &mut tok_quoted);
                }
                let mut j = i + 1;
                while j < len && matches!(chars[j], ' ' | '\t') {
                    j += 1;
                }
                if let Some(next_j) = match_literal_at(&chars, j, "/dev/null")
                    .or_else(|| match_literal_at(&chars, j, "&1"))
                    .or_else(|| match_literal_at(&chars, j, "&2"))
                {
                    i = next_j;
                } else {
                    return false;
                }
            }
            '&' if i + 1 < len && chars[i + 1] == '>' => return false,
            ';' | '\n' | '\r' | '|' | '&' | '{' | '}' | '(' | ')' => {
                flush_cmd(&mut commands, &mut cur_cmd, &mut cur_tok, &mut tok_quoted);
                i += 1;
            }
            w if w.is_whitespace() => {
                flush_tok(&mut cur_cmd, &mut cur_tok, &mut tok_quoted);
                i += 1;
            }
            _ => {
                cur_tok.push(c);
                i += 1;
            }
        }
    }

    if in_single || in_double {
        return false;
    }

    flush_cmd(&mut commands, &mut cur_cmd, &mut cur_tok, &mut tok_quoted);
    if commands.is_empty() {
        return false;
    }

    commands.iter().all(|cmd| is_readonly_simple_command(cmd))
}

/// Extract inner content of `$(...)` starting right after `$(`, returning `(inner, index_after_rparen)`.
fn extract_cmd_subst(chars: &[char], start: usize) -> Option<(String, usize)> {
    let len = chars.len();
    let mut i = start;
    let mut depth = 1usize;
    let mut in_single = false;
    let mut in_double = false;

    while i < len {
        let c = chars[i];
        if in_single {
            if c == '\'' {
                in_single = false;
            }
            i += 1;
            continue;
        }
        if in_double {
            if c == '\\' {
                i += 2;
                continue;
            }
            if c == '"' {
                in_double = false;
            } else if c == '$' && i + 1 < len && chars[i + 1] == '(' {
                depth += 1;
                i += 2;
                continue;
            } else if c == ')' && depth > 1 {
                // Closing a nested $(...) inside double quotes
                depth -= 1;
            }
            i += 1;
            continue;
        }
        match c {
            '\\' => {
                i += 2;
            }
            '\'' => {
                in_single = true;
                i += 1;
            }
            '"' => {
                in_double = true;
                i += 1;
            }
            '(' => {
                depth += 1;
                i += 1;
            }
            ')' => {
                depth -= 1;
                if depth == 0 {
                    let inner: String = chars[start..i].iter().collect();
                    return Some((inner, i + 1));
                }
                i += 1;
            }
            _ => i += 1,
        }
    }
    None
}
