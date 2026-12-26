//! Short-lived one-time pairing codes and revocable session tickets.
//!
//! Security properties:
//! - CSPRNG (`ring::rand::SystemRandom`) for all pairing codes (60-bit) and session tickets (256-bit).
//! - Only SHA-256 digests are retained in memory (no plaintext codes or session tokens stored).
//! - Constant-time digest comparison scanning all active entries (no early-exit timing oracle).
//! - Atomic single-use redemption under mutex (no TOCTOU race).
//! - Per-IP and global sliding-window brute-force limits; 10 consecutive global failures burn all pending codes.

use crate::channels::crypto::{constant_time_eq, hex_encode, sha256};
use axum::http::{header, HeaderMap};
use chrono::{DateTime, Duration as ChronoDuration, Utc};
use ring::rand::{SecureRandom, SystemRandom};
use serde::Serialize;
use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::Mutex;
use std::time::{Duration, Instant};
use tokio_util::sync::CancellationToken;

fn normalize_client_ip(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V6(v6) => v6
            .to_ipv4_mapped()
            .map(IpAddr::V4)
            .unwrap_or(IpAddr::V6(v6)),
        IpAddr::V4(v4) => IpAddr::V4(v4),
    }
}

pub const SESSION_COOKIE_NAME: &str = "mh_session";
pub const SESSION_TOKEN_PREFIX: &str = "mhs_";
pub const DEFAULT_PAIR_TTL_SECS: i64 = 120;
pub const MIN_PAIR_TTL_SECS: i64 = 30;
pub const MAX_PAIR_TTL_SECS: i64 = 600;
pub const DEFAULT_SESSION_TTL_SECS: i64 = 3600;
pub const MIN_SESSION_TTL_SECS: i64 = 300;
pub const MAX_SESSION_TTL_SECS: i64 = 86_400;

const CODE_ALPHABET: &[u8; 32] = b"23456789ABCDEFGHJKLMNPQRSTUVWXYZ";
const CODE_LEN: usize = 12; // 32^12 = 2^60 bits entropy
const MAX_PENDING_CODES: usize = 10;
const MAX_ACTIVE_SESSIONS: usize = 32;
const MAX_TRACKED_IPS: usize = 1024;
const FAIL_WINDOW: Duration = Duration::from_secs(60);
const MAX_FAILS_PER_IP: usize = 5;
const MAX_FAILS_GLOBAL: usize = 20;
const BURN_CODES_ON_CONSECUTIVE_FAILS: usize = 10;

/// Authenticated request principal inserted by `auth_middleware`.
#[derive(Debug, Clone)]
pub enum AuthPrincipal {
    Master,
    PairedSession(PairedSessionView),
}

impl AuthPrincipal {
    pub fn is_master(&self) -> bool {
        matches!(self, Self::Master)
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct PairedSessionView {
    pub session_id: String,
    pub label: String,
    pub client_ip: String,
    pub created_at: String,
    pub expires_at: String,
    pub last_used_at: String,
}

#[derive(Debug, Clone)]
pub struct CreatedPairCode {
    pub pair_id: String,
    pub code: String,
    pub ttl_secs: i64,
    pub session_ttl_secs: i64,
    pub expires_at: String,
}

#[derive(Debug, Clone)]
pub struct RedeemedSession {
    pub session_token: String,
    pub session_ttl_secs: i64,
    pub view: PairedSessionView,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PairError {
    InvalidOrExpired,
    RateLimited(u64),
    TooManyPending,
    TooManySessions,
    RngFailed,
}

struct PendingCode {
    code_hash: [u8; 32],
    session_ttl_secs: i64,
    label: String,
    expires_at: DateTime<Utc>,
}

struct ActiveSession {
    token_hash: [u8; 32],
    session_id: String,
    label: String,
    client_ip: String,
    created_at: DateTime<Utc>,
    expires_at: DateTime<Utc>,
    last_used_at: DateTime<Utc>,
    cancel: CancellationToken,
}

impl ActiveSession {
    fn to_view(&self) -> PairedSessionView {
        PairedSessionView {
            session_id: self.session_id.clone(),
            label: self.label.clone(),
            client_ip: self.client_ip.clone(),
            created_at: self.created_at.to_rfc3339(),
            expires_at: self.expires_at.to_rfc3339(),
            last_used_at: self.last_used_at.to_rfc3339(),
        }
    }
}

struct PairingInner {
    pending: Vec<PendingCode>,
    sessions: Vec<ActiveSession>,
    ip_failures: HashMap<IpAddr, Vec<Instant>>,
    global_failures: Vec<Instant>,
    consecutive_failures: usize,
}

pub struct PairingManager {
    rng: SystemRandom,
    inner: Mutex<PairingInner>,
}

impl Default for PairingManager {
    fn default() -> Self {
        Self::new()
    }
}

impl PairingManager {
    pub fn new() -> Self {
        Self {
            rng: SystemRandom::new(),
            inner: Mutex::new(PairingInner {
                pending: Vec::new(),
                sessions: Vec::new(),
                ip_failures: HashMap::new(),
                global_failures: Vec::new(),
                consecutive_failures: 0,
            }),
        }
    }

    pub fn create_code(
        &self,
        ttl_secs: i64,
        session_ttl_secs: i64,
        label: Option<&str>,
    ) -> Result<CreatedPairCode, PairError> {
        let ttl = ttl_secs.clamp(MIN_PAIR_TTL_SECS, MAX_PAIR_TTL_SECS);
        let sess_ttl = session_ttl_secs.clamp(MIN_SESSION_TTL_SECS, MAX_SESSION_TTL_SECS);
        let code = self.generate_code()?;
        let norm = normalize_code(&code).ok_or(PairError::RngFailed)?;
        let code_hash = sha256(norm.as_bytes());
        let now = Utc::now();
        let expires_at = now + ChronoDuration::seconds(ttl);
        let pair_id = uuid::Uuid::new_v4().to_string();

        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        prune_expired(&mut g, now, Instant::now());
        if g.pending.len() >= MAX_PENDING_CODES {
            return Err(PairError::TooManyPending);
        }
        g.pending.push(PendingCode {
            code_hash,
            session_ttl_secs: sess_ttl,
            label: sanitize_label(label.unwrap_or("")),
            expires_at,
        });
        Ok(CreatedPairCode {
            pair_id,
            code,
            ttl_secs: ttl,
            session_ttl_secs: sess_ttl,
            expires_at: expires_at.to_rfc3339(),
        })
    }

    pub fn redeem_code(
        &self,
        raw_code: &str,
        label: Option<&str>,
        client_ip: Option<IpAddr>,
    ) -> Result<RedeemedSession, PairError> {
        let client_ip = client_ip.map(normalize_client_ip);
        let now_wall = Utc::now();
        let now_mono = Instant::now();

        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        prune_expired(&mut g, now_wall, now_mono);

        // Enforce rate limits before validating code.
        if g.global_failures.len() >= MAX_FAILS_GLOBAL {
            return Err(PairError::RateLimited(FAIL_WINDOW.as_secs()));
        }
        if let Some(ip) = client_ip {
            if let Some(hits) = g.ip_failures.get(&ip) {
                if hits.len() >= MAX_FAILS_PER_IP {
                    return Err(PairError::RateLimited(FAIL_WINDOW.as_secs()));
                }
            }
        }

        // Check active session capacity before matching code to avoid leaking code validity when full.
        if g.sessions.len() >= MAX_ACTIVE_SESSIONS {
            return Err(PairError::TooManySessions);
        }

        let Some(norm) = normalize_code(raw_code) else {
            record_failure(&mut g, client_ip, now_mono);
            return Err(PairError::InvalidOrExpired);
        };
        let candidate_hash = sha256(norm.as_bytes());

        // Scan EVERY pending code with constant-time comparison (no early-return timing oracle).
        let mut matched_idx: Option<usize> = None;
        for (idx, item) in g.pending.iter().enumerate() {
            if constant_time_eq(&item.code_hash, &candidate_hash) {
                matched_idx = Some(idx);
            }
        }

        let Some(idx) = matched_idx else {
            record_failure(&mut g, client_ip, now_mono);
            return Err(PairError::InvalidOrExpired);
        };

        // Single-use atomic removal under lock.
        let consumed = g.pending.swap_remove(idx);
        g.consecutive_failures = 0;

        let chosen_label = {
            let req_lbl = sanitize_label(label.unwrap_or(""));
            if !req_lbl.is_empty() {
                req_lbl
            } else if !consumed.label.is_empty() {
                consumed.label
            } else {
                "Paired Web Client".to_string()
            }
        };

        self.mint_session_locked(
            &mut g,
            chosen_label,
            consumed.session_ttl_secs,
            client_ip,
            now_wall,
        )
    }

    pub fn create_session_from_master(
        &self,
        label: Option<&str>,
        session_ttl_secs: i64,
        client_ip: Option<IpAddr>,
    ) -> Result<RedeemedSession, PairError> {
        let client_ip = client_ip.map(normalize_client_ip);
        let ttl = session_ttl_secs.clamp(MIN_SESSION_TTL_SECS, MAX_SESSION_TTL_SECS);
        let now_wall = Utc::now();
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        prune_expired(&mut g, now_wall, Instant::now());
        if g.sessions.len() >= MAX_ACTIVE_SESSIONS {
            return Err(PairError::TooManySessions);
        }
        let lbl = {
            let s = sanitize_label(label.unwrap_or(""));
            if s.is_empty() {
                "Local Master Session".to_string()
            } else {
                s
            }
        };
        self.mint_session_locked(&mut g, lbl, ttl, client_ip, now_wall)
    }

    pub fn verify_session_token(&self, raw_token: &str) -> Option<PairedSessionView> {
        let trimmed = raw_token.trim();
        if !trimmed.starts_with(SESSION_TOKEN_PREFIX)
            || trimmed.len() != SESSION_TOKEN_PREFIX.len() + 64
        {
            return None;
        }
        let hash = sha256(trimmed.as_bytes());
        let now = Utc::now();
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        retain_unexpired_sessions(&mut g.sessions, now);

        let mut matched_idx: Option<usize> = None;
        for (idx, sess) in g.sessions.iter().enumerate() {
            if constant_time_eq(&sess.token_hash, &hash) {
                matched_idx = Some(idx);
            }
        }
        let idx = matched_idx?;
        g.sessions[idx].last_used_at = now;
        Some(g.sessions[idx].to_view())
    }

    /// Return the live cancellation token and expiry timestamp for an active paired session.
    pub fn session_lifecycle(
        &self,
        session_id: &str,
    ) -> Option<(CancellationToken, DateTime<Utc>)> {
        let now = Utc::now();
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        retain_unexpired_sessions(&mut g.sessions, now);
        g.sessions
            .iter()
            .find(|s| s.session_id == session_id)
            .map(|s| (s.cancel.clone(), s.expires_at))
    }

    pub fn list_sessions(&self) -> Vec<PairedSessionView> {
        let now = Utc::now();
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        retain_unexpired_sessions(&mut g.sessions, now);
        g.sessions.iter().map(ActiveSession::to_view).collect()
    }

    pub fn revoke_session(&self, session_id: &str) -> bool {
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let mut removed = false;
        g.sessions.retain(|s| {
            if s.session_id == session_id {
                s.cancel.cancel();
                removed = true;
                false
            } else {
                true
            }
        });
        removed
    }

    pub fn revoke_all_sessions(&self) -> usize {
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let n = g.sessions.len();
        for s in &g.sessions {
            s.cancel.cancel();
        }
        g.sessions.clear();
        n
    }

    pub fn active_counts(&self) -> (usize, usize) {
        let now = Utc::now();
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        g.pending.retain(|p| p.expires_at > now);
        retain_unexpired_sessions(&mut g.sessions, now);
        (g.pending.len(), g.sessions.len())
    }

    fn generate_code(&self) -> Result<String, PairError> {
        // 32-char alphabet -> masking each random byte by 0x1f is completely uniform (zero modulo bias!).
        let mut bytes = [0u8; CODE_LEN];
        self.rng
            .fill(&mut bytes)
            .map_err(|_| PairError::RngFailed)?;
        let mut out = String::with_capacity(CODE_LEN + 2);
        for (i, b) in bytes.iter().enumerate() {
            if i == 4 || i == 8 {
                out.push('-');
            }
            out.push(CODE_ALPHABET[(b & 0x1f) as usize] as char);
        }
        Ok(out)
    }

    fn mint_session_locked(
        &self,
        g: &mut PairingInner,
        label: String,
        ttl_secs: i64,
        client_ip: Option<IpAddr>,
        now: DateTime<Utc>,
    ) -> Result<RedeemedSession, PairError> {
        let mut rnd = [0u8; 32];
        self.rng.fill(&mut rnd).map_err(|_| PairError::RngFailed)?;
        let session_token = format!("{}{}", SESSION_TOKEN_PREFIX, hex_encode(&rnd));
        let token_hash = sha256(session_token.as_bytes());
        let expires_at = now + ChronoDuration::seconds(ttl_secs);
        let sess = ActiveSession {
            token_hash,
            session_id: uuid::Uuid::new_v4().to_string(),
            label,
            client_ip: client_ip
                .map(|ip| normalize_client_ip(ip).to_string())
                .unwrap_or_else(|| "local".to_string()),
            created_at: now,
            expires_at,
            last_used_at: now,
            cancel: CancellationToken::new(),
        };
        let view = sess.to_view();
        g.sessions.push(sess);
        Ok(RedeemedSession {
            session_token,
            session_ttl_secs: ttl_secs,
            view,
        })
    }
}

fn retain_unexpired_sessions(sessions: &mut Vec<ActiveSession>, now_wall: DateTime<Utc>) {
    sessions.retain(|s| {
        if s.expires_at > now_wall {
            true
        } else {
            s.cancel.cancel();
            false
        }
    });
}

fn prune_expired(g: &mut PairingInner, now_wall: DateTime<Utc>, now_mono: Instant) {
    g.pending.retain(|p| p.expires_at > now_wall);
    retain_unexpired_sessions(&mut g.sessions, now_wall);
    g.global_failures
        .retain(|t| now_mono.duration_since(*t) < FAIL_WINDOW);
    g.ip_failures.retain(|_, hits| {
        hits.retain(|t| now_mono.duration_since(*t) < FAIL_WINDOW);
        !hits.is_empty()
    });
}

fn record_failure(g: &mut PairingInner, client_ip: Option<IpAddr>, now_mono: Instant) {
    g.global_failures.push(now_mono);
    g.consecutive_failures = g.consecutive_failures.saturating_add(1);
    if g.consecutive_failures >= BURN_CODES_ON_CONSECUTIVE_FAILS {
        g.pending.clear();
        g.consecutive_failures = 0;
    }
    if let Some(ip) = client_ip {
        if !g.ip_failures.contains_key(&ip) && g.ip_failures.len() >= MAX_TRACKED_IPS {
            // Bounded memory: drop expired entries already pruned; skip inserting new IP keys under flood
            // while global_failures still enforces hard protection.
            return;
        }
        g.ip_failures.entry(ip).or_default().push(now_mono);
    }
}

pub fn normalize_code(raw: &str) -> Option<String> {
    let mut out = String::with_capacity(CODE_LEN);
    for ch in raw.chars() {
        if ch == '-' || ch == ' ' || ch == '\t' || ch == '\r' || ch == '\n' {
            continue;
        }
        let up = ch.to_ascii_uppercase();
        if !up.is_ascii() || !CODE_ALPHABET.contains(&(up as u8)) {
            return None;
        }
        out.push(up);
    }
    if out.len() != CODE_LEN {
        return None;
    }
    Some(out)
}

fn sanitize_label(raw: &str) -> String {
    raw.chars()
        .filter(|c| !c.is_control())
        .take(64)
        .collect::<String>()
        .trim()
        .to_string()
}

pub fn parse_session_cookie(headers: &HeaderMap) -> Option<String> {
    for val in headers.get_all(header::COOKIE) {
        let Ok(raw) = val.to_str() else {
            continue;
        };
        for part in raw.split(';') {
            let trimmed = part.trim();
            if let Some(v) = trimmed.strip_prefix(&format!("{}=", SESSION_COOKIE_NAME)) {
                let tok = v.trim();
                if tok.starts_with(SESSION_TOKEN_PREFIX) {
                    return Some(tok.to_string());
                }
            }
        }
    }
    None
}

pub fn build_session_cookie(token: &str, max_age_secs: i64, secure: bool) -> String {
    let sec = if secure { "; Secure" } else { "" };
    format!(
        "{}={}; Path=/; HttpOnly; SameSite=Strict; Max-Age={}{}",
        SESSION_COOKIE_NAME,
        token,
        max_age_secs.max(0),
        sec
    )
}

pub fn build_clear_session_cookie(secure: bool) -> String {
    let sec = if secure { "; Secure" } else { "" };
    format!(
        "{}=; Path=/; HttpOnly; SameSite=Strict; Max-Age=0{}",
        SESSION_COOKIE_NAME, sec
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::Ipv4Addr;

    #[test]
    fn pairing_code_is_single_use_and_case_insensitive() {
        let mgr = PairingManager::new();
        let created = mgr.create_code(120, 3600, Some("Laptop")).unwrap();
        assert_eq!(created.code.len(), 14); // XXXX-XXXX-XXXX
        let ip = IpAddr::V4(Ipv4Addr::new(100, 64, 0, 10));

        let lower_no_dash = created.code.to_ascii_lowercase().replace('-', "");
        let sess = mgr
            .redeem_code(&lower_no_dash, Some("Chrome"), Some(ip))
            .unwrap();
        assert!(sess.session_token.starts_with(SESSION_TOKEN_PREFIX));
        assert!(mgr.verify_session_token(&sess.session_token).is_some());

        // Second redemption of the same code fails atomically.
        assert_eq!(
            mgr.redeem_code(&created.code, None, Some(ip)).unwrap_err(),
            PairError::InvalidOrExpired
        );

        assert!(mgr.revoke_session(&sess.view.session_id));
        assert!(mgr.verify_session_token(&sess.session_token).is_none());
    }

    #[test]
    fn pairing_rate_limits_per_ip_and_burns_pending_codes_on_brute_force() {
        let mgr = PairingManager::new();
        let c = mgr.create_code(120, 3600, None).unwrap();
        let ip1 = IpAddr::V4(Ipv4Addr::new(192, 168, 1, 10));
        let ip2 = IpAddr::V4(Ipv4Addr::new(192, 168, 1, 11));

        for _ in 0..MAX_FAILS_PER_IP {
            assert_eq!(
                mgr.redeem_code("2222-2222-2222", None, Some(ip1))
                    .unwrap_err(),
                PairError::InvalidOrExpired
            );
        }
        assert!(matches!(
            mgr.redeem_code(&c.code, None, Some(ip1)),
            Err(PairError::RateLimited(_))
        ));

        // Second IP continues failing; total 10 consecutive failures burns all pending codes.
        for _ in 0..MAX_FAILS_PER_IP {
            let _ = mgr.redeem_code("3333-3333-3333", None, Some(ip2));
        }
        assert_eq!(mgr.active_counts().0, 0);
        let ip3 = IpAddr::V4(Ipv4Addr::new(192, 168, 1, 12));
        assert_eq!(
            mgr.redeem_code(&c.code, None, Some(ip3)).unwrap_err(),
            PairError::InvalidOrExpired
        );
    }
}
