/// Redact common secrets and PII (API key prefixes, Bearer tokens, card/ID numbers, and SMS OTP codes)
/// before sending captured text to an external LLM.
pub fn redact_pii_text(input: &str) -> String {
    if input.contains("-----BEGIN ") && input.contains("PRIVATE KEY-----") {
        return "[REDACTED_PRIVATE_KEY]".into();
    }
    let mut s = input.to_string();

    // 1. Bearer <token>
    s = redact_after_keyword(&s, "bearer ", "[REDACTED_TOKEN]");

    // 2. API key prefixes
    for prefix in [
        "sk-proj-",
        "sk-ant-",
        "github_pat_",
        "sk-",
        "ghp_",
        "gho_",
        "ghs_",
        "AIza",
        "AKIA",
    ] {
        s = redact_prefixed_secret(&s, prefix);
    }

    // 3. Long digit runs: 16..=19 digit bank card numbers and 18-digit Chinese ID numbers
    s = redact_digit_and_id_runs(&s);

    // 4. SMS OTP / verification codes near cue phrases
    for cue in [
        "验证码",
        "校验码",
        "动态码",
        "取件码",
        "verification code",
        "security code",
        "passcode",
        "otp",
    ] {
        s = redact_otp_near_cue(&s, cue);
    }

    // Free-form assignments, including quoted values. Structured tool parameters
    // are also checked by field name before serialization.
    if has_credential_assignment(&s) {
        return s.split('\n').map(|line| {
            if has_credential_assignment(line) { "[REDACTED_CREDENTIAL]" } else { line }
        }).collect::<Vec<_>>().join("\n");
    }
    s
}

fn has_credential_assignment(input: &str) -> bool {
    let lower = input.to_ascii_lowercase();
    for key in ["password", "passwd", "密码", "api_key", "apikey", "api-key", "access_token", "refresh_token"] {
        if lower.match_indices(key).any(|(i, _)| {
            lower[i + key.len()..]
                .trim_start_matches(['"', '\'', ' ', '\t'])
                .starts_with(['=', ':', '：'])
        }) {
            return true;
        }
    }
    false
}

/// Trajectory records are independent of the optional outbound PII setting.
pub fn redact_record_text(input: &str) -> String {
    let clean = redact_pii_text(input);
    if crate::shell_audit::audit_skill_content(&clean).is_some() {
        return clean.split('\n').map(|line| {
            if crate::shell_audit::audit_skill_content(line).is_some() {
                "[REDACTED_UNSAFE]"
            } else {
                line
            }
        }).collect::<Vec<_>>().join("\n");
    }
    clean
}

/// Detect plaintext API keys, Bearer tokens, or PEM private key headers before persisting
/// memories or skills to disk.
pub(crate) fn find_persisted_secret_violation(input: &str) -> Option<String> {
    if input.contains("-----BEGIN ") && input.contains("PRIVATE KEY-----") {
        return Some("blocked plaintext PEM private key from persistence".to_string());
    }
    if redact_after_keyword(input, "bearer ", "[REDACTED_TOKEN]") != input {
        return Some("blocked plaintext Bearer token from persistence".to_string());
    }
    for prefix in [
        "sk-proj-",
        "sk-ant-",
        "github_pat_",
        "sk-",
        "ghp_",
        "gho_",
        "ghs_",
        "AIza",
        "AKIA",
    ] {
        if redact_prefixed_secret(input, prefix) != input {
            return Some(format!(
                "blocked plaintext secret/API key ('{}...') from persistence",
                prefix
            ));
        }
    }
    None
}

fn is_secret_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'-' || b == b'.'
}

fn redact_after_keyword(input: &str, kw_lower: &str, replacement: &str) -> String {
    let lower = input.to_ascii_lowercase();
    let mut out = String::with_capacity(input.len());
    let mut pos = 0usize;
    while let Some(rel) = lower[pos..].find(kw_lower) {
        let start = pos + rel;
        let val_start = start + kw_lower.len();
        let bytes = input.as_bytes();
        let mut val_end = val_start;
        while val_end < bytes.len() && is_secret_char(bytes[val_end]) {
            val_end += 1;
        }
        if val_end - val_start >= 8 {
            out.push_str(&input[pos..val_start]);
            out.push_str(replacement);
            pos = val_end;
        } else {
            out.push_str(&input[pos..val_start]);
            pos = val_start;
        }
    }
    out.push_str(&input[pos..]);
    out
}

fn redact_prefixed_secret(input: &str, prefix: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut pos = 0usize;
    let bytes = input.as_bytes();
    while let Some(rel) = input[pos..].find(prefix) {
        let start = pos + rel;
        let prev_ok = start == 0 || !bytes[start - 1].is_ascii_alphanumeric();
        let body_start = start + prefix.len();
        let mut body_end = body_start;
        while body_end < bytes.len() && (bytes[body_end].is_ascii_alphanumeric() || bytes[body_end] == b'_' || bytes[body_end] == b'-') {
            body_end += 1;
        }
        if prev_ok && body_end - body_start >= 7 {
            out.push_str(&input[pos..body_start]);
            out.push_str("[REDACTED]");
            pos = body_end;
        } else {
            out.push_str(&input[pos..body_start]);
            pos = body_start;
        }
    }
    out.push_str(&input[pos..]);
    out
}

fn redact_digit_and_id_runs(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let bytes = input.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i].is_ascii_digit() {
            let start = i;
            while i < bytes.len() && bytes[i].is_ascii_digit() {
                i += 1;
            }
            let trailing_x = i - start == 17
                && i < bytes.len()
                && (bytes[i] == b'X' || bytes[i] == b'x')
                && (i + 1 == bytes.len() || !bytes[i + 1].is_ascii_alphanumeric());
            if trailing_x {
                i += 1;
            }
            let run_len = i - start;
            let prev_is_alnum = start > 0 && bytes[start - 1].is_ascii_alphanumeric();
            let next_is_alnum = i < bytes.len() && bytes[i].is_ascii_alphanumeric();
            if !prev_is_alnum && !next_is_alnum {
                if run_len == 18 && bytes[start] != b'0' {
                    out.push_str("[REDACTED_ID]");
                    continue;
                }
                if (16..=19).contains(&run_len) && !trailing_x {
                    out.push_str("[REDACTED_CARD]");
                    continue;
                }
            }
            out.push_str(&input[start..i]);
        } else {
            let ch_len = input[i..]
                .chars()
                .next()
                .map(|c| c.len_utf8())
                .unwrap_or(1);
            out.push_str(&input[i..i + ch_len]);
            i += ch_len;
        }
    }
    out
}

fn redact_otp_near_cue(input: &str, cue_lower: &str) -> String {
    let lower = input.to_ascii_lowercase();
    let mut out = String::with_capacity(input.len());
    let mut pos = 0usize;
    while let Some(rel) = lower[pos..].find(cue_lower) {
        let start = pos + rel;
        let after_cue = start + cue_lower.len();
        out.push_str(&input[pos..after_cue]);
        // Inspect next <= 24 bytes (aligned cleanly to UTF-8 char boundary) for a 4..=8 digit verification code
        let mut window_end = input.len().min(after_cue + 24);
        while window_end > after_cue && !input.is_char_boundary(window_end) {
            window_end -= 1;
        }
        let window = &input[after_cue..window_end];
        if let Some((d_start, d_end)) = find_digit_token(window, 4, 8) {
            out.push_str(&window[..d_start]);
            out.push_str("[REDACTED_CODE]");
            pos = after_cue + d_end;
        } else {
            pos = after_cue;
        }
    }
    out.push_str(&input[pos..]);
    out
}

fn find_digit_token(s: &str, min_len: usize, max_len: usize) -> Option<(usize, usize)> {
    let b = s.as_bytes();
    let mut i = 0usize;
    while i < b.len() {
        if b[i].is_ascii_digit() {
            let st = i;
            while i < b.len() && b[i].is_ascii_digit() {
                i += 1;
            }
            let len = i - st;
            let prev_ok = st == 0 || !b[st - 1].is_ascii_alphanumeric();
            let next_ok = i == b.len() || !b[i].is_ascii_alphanumeric();
            if prev_ok && next_ok && (min_len..=max_len).contains(&len) {
                return Some((st, i));
            }
        } else {
            i += 1;
        }
    }
    None
}
