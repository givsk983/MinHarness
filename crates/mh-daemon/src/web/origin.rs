//! Strict Origin allowlist and CIDR matching for localhost, LAN, Tailscale, and WireGuard access.

use crate::config::ServerConfigFile;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use url::{Host, Url};

/// Parsed IPv4/IPv6 CIDR network prefix.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IpCidr {
    network: IpAddr,
    prefix: u8,
}

impl IpCidr {
    /// Parse and validate a CIDR block. Rejects overly broad prefixes (`IPv4 < /8`, `IPv6 < /16`)
    /// so a misconfiguration cannot accidentally trust the entire public Internet.
    pub fn parse_strict(raw: &str) -> Result<Self, String> {
        let trimmed = raw.trim();
        let (ip_str, prefix_str) = trimmed
            .split_once('/')
            .ok_or_else(|| format!("invalid CIDR '{}' (expected e.g. 10.8.0.0/24)", trimmed))?;
        let ip: IpAddr = ip_str
            .trim()
            .parse()
            .map_err(|_| format!("invalid IP in CIDR '{}'", trimmed))?;
        let prefix: u8 = prefix_str
            .trim()
            .parse()
            .map_err(|_| format!("invalid prefix length in CIDR '{}'", trimmed))?;
        match ip {
            IpAddr::V4(v4) => {
                if prefix < 8 || prefix > 32 {
                    return Err(format!(
                        "IPv4 CIDR '{}' prefix must be between /8 and /32",
                        trimmed
                    ));
                }
                let mask = u32::MAX.checked_shl(32 - u32::from(prefix)).unwrap_or(0);
                let net = Ipv4Addr::from(u32::from(v4) & mask);
                Ok(Self {
                    network: IpAddr::V4(net),
                    prefix,
                })
            }
            IpAddr::V6(v6) => {
                if let Some(mapped) = v6.to_ipv4_mapped() {
                    return Err(format!(
                        "IPv4-mapped IPv6 CIDR '{}' is not allowed; use IPv4 '{}' instead",
                        trimmed, mapped
                    ));
                }
                if prefix < 16 || prefix > 128 {
                    return Err(format!(
                        "IPv6 CIDR '{}' prefix must be between /16 and /128",
                        trimmed
                    ));
                }
                let mask = u128::MAX.checked_shl(128 - u32::from(prefix)).unwrap_or(0);
                let net = Ipv6Addr::from(u128::from(v6) & mask);
                Ok(Self {
                    network: IpAddr::V6(net),
                    prefix,
                })
            }
        }
    }

    pub fn contains(&self, addr: IpAddr) -> bool {
        let addr = normalize_ip(addr);
        match (self.network, addr) {
            (IpAddr::V4(net), IpAddr::V4(ip)) => {
                let mask = u32::MAX
                    .checked_shl(32 - u32::from(self.prefix))
                    .unwrap_or(0);
                (u32::from(net) & mask) == (u32::from(ip) & mask)
            }
            (IpAddr::V6(net), IpAddr::V6(ip)) => {
                let mask = u128::MAX
                    .checked_shl(128 - u32::from(self.prefix))
                    .unwrap_or(0);
                (u128::from(net) & mask) == (u128::from(ip) & mask)
            }
            _ => false,
        }
    }
}

/// Validate a list of CIDR strings for `wireguard_cidrs`.
pub fn validate_wireguard_cidrs(cidrs: &[String]) -> Result<Vec<String>, String> {
    if cidrs.len() > 32 {
        return Err("too many wireguard_cidrs (max 32)".to_string());
    }
    let mut out = Vec::with_capacity(cidrs.len());
    for raw in cidrs {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        let parsed = IpCidr::parse_strict(trimmed)?;
        out.push(format!("{}/{}", parsed.network, parsed.prefix));
    }
    Ok(out)
}

/// Validate and canonicalize explicit `allowed_origins` entries (`scheme://host[:port]`).
pub fn validate_allowed_origins(origins: &[String]) -> Result<Vec<String>, String> {
    if origins.len() > 32 {
        return Err("too many allowed_origins (max 32)".to_string());
    }
    let mut out = Vec::with_capacity(origins.len());
    for raw in origins {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        if trimmed == "*" {
            return Err("wildcard '*' is forbidden in allowed_origins".to_string());
        }
        let parsed = parse_strict_origin(trimmed).ok_or_else(|| {
            format!(
                "invalid origin '{}' (expected scheme://host[:port])",
                trimmed
            )
        })?;
        let canon = parsed.canonical();
        if !out.contains(&canon) {
            out.push(canon);
        }
    }
    Ok(out)
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ParsedOrigin {
    scheme: String,
    host_kind: OriginHost,
    port: u16,
    default_port: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum OriginHost {
    Domain(String),
    Ip(IpAddr),
}

impl ParsedOrigin {
    fn authority(&self) -> String {
        let host = match &self.host_kind {
            OriginHost::Domain(d) => d.clone(),
            OriginHost::Ip(IpAddr::V4(v4)) => v4.to_string(),
            OriginHost::Ip(IpAddr::V6(v6)) => format!("[{}]", v6),
        };
        if self.default_port {
            host
        } else {
            format!("{}:{}", host, self.port)
        }
    }

    fn canonical(&self) -> String {
        format!("{}://{}", self.scheme, self.authority())
    }

    fn matches_host_header(&self, host_header: Option<&str>) -> bool {
        let Some(raw_host) = host_header.map(str::trim).filter(|s| !s.is_empty()) else {
            return false;
        };
        if raw_host.contains('/') || raw_host.contains('@') || raw_host.contains('\\') {
            return false;
        }
        let probe = format!("{}://{}", self.scheme, raw_host);
        let Some(parsed_host) = parse_strict_origin(&probe) else {
            return false;
        };
        self.host_kind == parsed_host.host_kind && self.port == parsed_host.port
    }
}

fn parse_strict_origin(raw: &str) -> Option<ParsedOrigin> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.eq_ignore_ascii_case("null")
        || trimmed
            .bytes()
            .any(|b| b.is_ascii_control() || b.is_ascii_whitespace())
    {
        return None;
    }
    let (_, after_scheme) = trimmed.split_once("://")?;
    // RFC 6454 serialized Origin never contains a path or trailing slash.
    if after_scheme.contains('/') {
        return None;
    }
    let url = Url::parse(trimmed).ok()?;
    let scheme = url.scheme();
    if scheme != "http" && scheme != "https" {
        return None;
    }
    if !url.username().is_empty() || url.password().is_some() {
        return None;
    }
    if url.query().is_some() || url.fragment().is_some() {
        return None;
    }
    let path = url.path();
    if !path.is_empty() && path != "/" {
        return None;
    }
    let port = url.port_or_known_default()?;
    let default_port = url.port().is_none()
        || (scheme == "http" && port == 80)
        || (scheme == "https" && port == 443);

    let host_kind = match url.host()? {
        Host::Ipv4(v4) => OriginHost::Ip(IpAddr::V4(v4)),
        Host::Ipv6(v6) => OriginHost::Ip(normalize_ip(IpAddr::V6(v6))),
        Host::Domain(domain) => {
            let lower = domain.to_ascii_lowercase();
            // Reject trailing dot, empty labels, and invalid hostname characters.
            if lower.is_empty() || lower.ends_with('.') || lower.starts_with('.') {
                return None;
            }
            if let Ok(ip) = lower.parse::<IpAddr>() {
                OriginHost::Ip(normalize_ip(ip))
            } else {
                if !is_valid_dns_name(&lower) {
                    return None;
                }
                OriginHost::Domain(lower)
            }
        }
    };

    Some(ParsedOrigin {
        scheme: scheme.to_string(),
        host_kind,
        port,
        default_port,
    })
}

fn normalize_ip(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V6(v6) => v6
            .to_ipv4_mapped()
            .map(IpAddr::V4)
            .unwrap_or(IpAddr::V6(v6)),
        IpAddr::V4(v4) => IpAddr::V4(v4),
    }
}

pub fn is_valid_dns_name(name: &str) -> bool {
    if name.is_empty() || name.len() > 253 {
        return false;
    }
    for label in name.split('.') {
        if label.is_empty() || label.len() > 63 {
            return false;
        }
        if label.starts_with('-') || label.ends_with('-') {
            return false;
        }
        if !label
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        {
            return false;
        }
    }
    true
}

/// Tailscale CGNAT IPv4 `100.64.0.0/10` or Tailscale ULA IPv6 `fd7a:115c:a1e0::/48`.
pub fn is_tailscale_ip(ip: IpAddr) -> bool {
    match normalize_ip(ip) {
        IpAddr::V4(v4) => {
            let o = v4.octets();
            o[0] == 100 && (o[1] & 0xC0) == 64
        }
        IpAddr::V6(v6) => {
            let seg = v6.segments();
            seg[0] == 0xfd7a && seg[1] == 0x115c && seg[2] == 0xa1e0
        }
    }
}

/// RFC 1918 private IPv4 (`10/8`, `172.16/12`, `192.168/16`) or IPv6 ULA (`fc00::/7`)
/// excluding Tailscale's dedicated `fd7a:115c:a1e0::/48` prefix so switches stay orthogonal.
pub fn is_private_lan_ip(ip: IpAddr) -> bool {
    match normalize_ip(ip) {
        IpAddr::V4(v4) => v4.is_private(),
        IpAddr::V6(v6) => {
            if is_tailscale_ip(IpAddr::V6(v6)) {
                return false;
            }
            let first = v6.segments()[0];
            (first & 0xfe00) == 0xfc00
        }
    }
}

fn is_loopback_host(host: &OriginHost) -> bool {
    match host {
        OriginHost::Domain(d) => d == "localhost",
        OriginHost::Ip(IpAddr::V4(v4)) => v4.is_loopback(),
        OriginHost::Ip(IpAddr::V6(v6)) => v6.is_loopback(),
    }
}

fn is_tailscale_host(host: &OriginHost) -> bool {
    match host {
        OriginHost::Ip(ip) => is_tailscale_ip(*ip),
        OriginHost::Domain(d) => {
            if let Some(prefix) = d.strip_suffix(".ts.net") {
                !prefix.is_empty() && is_valid_dns_name(d)
            } else {
                false
            }
        }
    }
}

/// Strictly validate an HTTP `Host` header value and return its canonical authority string.
pub fn validate_host_authority(raw_host: &str) -> Option<String> {
    let trimmed = raw_host.trim();
    if trimmed.is_empty()
        || trimmed
            .bytes()
            .any(|b| b.is_ascii_control() || b.is_ascii_whitespace())
        || trimmed.contains('/')
        || trimmed.contains('@')
        || trimmed.contains('\\')
        || trimmed.contains('?')
        || trimmed.contains('#')
    {
        return None;
    }
    let probe = format!("https://{}", trimmed);
    parse_strict_origin(&probe).map(|p| p.authority())
}

/// Returns true only when `origin_header` exactly matches an entry in `cfg.allowed_origins`
/// (and uses `https://` when TLS is active).
pub fn is_explicit_allowed_origin(
    origin_header: &str,
    cfg: &ServerConfigFile,
    tls_active: bool,
) -> bool {
    let Some(parsed) = parse_strict_origin(origin_header) else {
        return false;
    };
    if tls_active && parsed.scheme != "https" {
        return false;
    }
    let canonical = parsed.canonical();
    cfg.allowed_origins.iter().any(|entry| {
        parse_strict_origin(entry)
            .map(|e| e.canonical() == canonical)
            .unwrap_or(false)
    })
}

/// Validate an HTTP `Origin` header against the explicit server policy.
///
/// Rules:
/// 1. Malformed origins, `Origin: null`, trailing slash, userinfo, paths, queries, fragments -> deny.
/// 2. Explicit `allowed_origins` exact canonical match -> allow (HTTPS-only when `tls_active`).
/// 3. When `tls_active == true`, reject `http://` origins for all built-in network rules.
/// 4. Loopback (`localhost`, `127.0.0.0/8`, `::1`) AND non-loopback LAN / Tailscale / WireGuard
///    origins must match the request `Host` header authority (prevents cross-port/cross-host CSRF & CSWSH).
/// 5. Non-loopback network classes also require their explicit switch enabled (all default `false`).
pub fn is_allowed_origin(
    origin_header: &str,
    host_header: Option<&str>,
    cfg: &ServerConfigFile,
    tls_active: bool,
) -> bool {
    let Some(parsed) = parse_strict_origin(origin_header) else {
        return false;
    };

    // Exact explicit allowlist checked first (allows intentional reverse-proxy / cross-origin setups).
    if is_explicit_allowed_origin(origin_header, cfg, tls_active) {
        return true;
    }

    // Prevent cross-scheme HTTP -> HTTPS downgrade CSRF when TLS listener is active.
    if tls_active && parsed.scheme != "https" {
        return false;
    }

    // Built-in loopback and non-loopback classes ALL require matching Host header authority.
    if !parsed.matches_host_header(host_header) {
        return false;
    }

    if is_loopback_host(&parsed.host_kind) {
        return true;
    }

    if cfg.allow_tailscale_origins && is_tailscale_host(&parsed.host_kind) {
        return true;
    }

    if cfg.allow_lan_origins {
        if let OriginHost::Ip(ip) = parsed.host_kind {
            if is_private_lan_ip(ip) {
                return true;
            }
        }
    }

    if cfg.allow_wireguard_origins {
        if let OriginHost::Ip(ip) = parsed.host_kind {
            if cfg
                .wireguard_cidrs
                .iter()
                .filter_map(|c| IpCidr::parse_strict(c).ok())
                .any(|cidr| cidr.contains(ip))
            {
                return true;
            }
        }
    }

    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn localhost_only_by_default_and_blocks_bypass_attempts() {
        let cfg = ServerConfigFile::default();
        assert!(is_allowed_origin(
            "http://127.0.0.1:18080",
            Some("127.0.0.1:18080"),
            &cfg,
            false
        ));
        assert!(is_allowed_origin(
            "http://localhost:18080",
            Some("localhost:18080"),
            &cfg,
            false
        ));
        assert!(is_allowed_origin(
            "http://[::1]:18080",
            Some("[::1]:18080"),
            &cfg,
            false
        ));
        assert!(is_allowed_origin(
            "https://127.0.0.1:18080",
            Some("127.0.0.1:18080"),
            &cfg,
            true
        ));
        // Cross-port / cross-host loopback CSRF rejected
        assert!(!is_allowed_origin(
            "http://127.0.0.1:3000",
            Some("127.0.0.1:18080"),
            &cfg,
            false
        ));
        assert!(!is_allowed_origin(
            "http://localhost:18080",
            Some("127.0.0.1:18080"),
            &cfg,
            false
        ));
        assert!(!is_allowed_origin(
            "http://127.0.0.1:18080",
            None,
            &cfg,
            false
        ));
        // Scheme downgrade rejected under TLS
        assert!(!is_allowed_origin(
            "http://127.0.0.1:18080",
            Some("127.0.0.1:18080"),
            &cfg,
            true
        ));
        // Classic bypass attempts (including trailing slash)
        assert!(!is_allowed_origin(
            "http://127.0.0.1.evil.com",
            Some("127.0.0.1.evil.com"),
            &cfg,
            false
        ));
        assert!(!is_allowed_origin(
            "http://localhost@evil.com",
            Some("evil.com"),
            &cfg,
            false
        ));
        assert!(!is_allowed_origin(
            "http://localhost./",
            Some("localhost"),
            &cfg,
            false
        ));
        assert!(!is_allowed_origin(
            "http://localhost:18080/",
            Some("localhost:18080"),
            &cfg,
            false
        ));
        assert!(!is_allowed_origin(
            "null",
            Some("127.0.0.1:18080"),
            &cfg,
            false
        ));
        assert!(!is_allowed_origin(
            "http://127.0.0.1:18080/path",
            Some("127.0.0.1:18080"),
            &cfg,
            false
        ));
        assert!(!is_allowed_origin(
            "chrome-extension://abcdef",
            Some("127.0.0.1:18080"),
            &cfg,
            false
        ));
        // Strict Host authority validator
        assert_eq!(
            validate_host_authority("127.0.0.1:18080").as_deref(),
            Some("127.0.0.1:18080")
        );
        assert_eq!(
            validate_host_authority("phone.tailnet.ts.net:18080").as_deref(),
            Some("phone.tailnet.ts.net:18080")
        );
        assert_eq!(
            validate_host_authority("[::1]:18080").as_deref(),
            Some("[::1]:18080")
        );
        assert!(validate_host_authority("evil.com?x=1").is_none());
        assert!(validate_host_authority("evil.com#frag").is_none());
        assert!(validate_host_authority("user@host:18080").is_none());
        // LAN / Tailscale / WireGuard all off by default
        assert!(!is_allowed_origin(
            "http://192.168.1.20:18080",
            Some("192.168.1.20:18080"),
            &cfg,
            false
        ));
        assert!(!is_allowed_origin(
            "https://100.64.1.2:18080",
            Some("100.64.1.2:18080"),
            &cfg,
            true
        ));
        assert!(!is_allowed_origin(
            "https://phone.tail1234.ts.net:18080",
            Some("phone.tail1234.ts.net:18080"),
            &cfg,
            true
        ));
    }

    #[test]
    fn explicit_tailscale_lan_wireguard_and_host_match() {
        let mut cfg = ServerConfigFile::default();
        cfg.allow_tailscale_origins = true;
        assert!(is_allowed_origin(
            "https://100.64.1.2:18080",
            Some("100.64.1.2:18080"),
            &cfg,
            true
        ));
        assert!(is_allowed_origin(
            "https://[fd7a:115c:a1e0::1]:18080",
            Some("[fd7a:115c:a1e0::1]:18080"),
            &cfg,
            true
        ));
        assert!(is_allowed_origin(
            "https://[::ffff:100.64.1.2]:18080",
            Some("100.64.1.2:18080"),
            &cfg,
            true
        ));
        assert!(is_allowed_origin(
            "https://phone.tailnet.ts.net:18080",
            Some("phone.tailnet.ts.net:18080"),
            &cfg,
            true
        ));
        // Cross-host / spoofed domain rejected
        assert!(!is_allowed_origin(
            "https://100.64.1.99:9999",
            Some("100.64.1.2:18080"),
            &cfg,
            true
        ));
        assert!(!is_allowed_origin(
            "https://evil-ts.net:18080",
            Some("evil-ts.net:18080"),
            &cfg,
            true
        ));
        assert!(!is_allowed_origin(
            "https://phone.ts.net.evil.com",
            Some("phone.ts.net.evil.com"),
            &cfg,
            true
        ));
        assert!(!is_allowed_origin(
            "https://100.128.0.1:18080",
            Some("100.128.0.1:18080"),
            &cfg,
            true
        ));
        // LAN remains closed when only Tailscale is enabled
        assert!(!is_allowed_origin(
            "https://192.168.1.20:18080",
            Some("192.168.1.20:18080"),
            &cfg,
            true
        ));
        assert!(!is_allowed_origin(
            "https://[fd7a:115c:a1e0::1]:18080",
            Some("[fd7a:115c:a1e0::1]:18080"),
            &ServerConfigFile {
                allow_lan_origins: true,
                ..Default::default()
            },
            true
        ));

        // LAN switch
        cfg.allow_lan_origins = true;
        assert!(is_allowed_origin(
            "https://192.168.1.20:18080",
            Some("192.168.1.20:18080"),
            &cfg,
            true
        ));
        assert!(!is_allowed_origin(
            "https://169.254.169.254:18080",
            Some("169.254.169.254:18080"),
            &cfg,
            true
        ));
        assert!(!is_allowed_origin(
            "https://192.168.1.50:18080",
            Some("192.168.1.20:18080"),
            &cfg,
            true
        ));

        // WireGuard switch requires explicit strict CIDRs
        let mut wg = ServerConfigFile::default();
        wg.allow_wireguard_origins = true;
        assert!(!is_allowed_origin(
            "https://10.8.0.2:18080",
            Some("10.8.0.2:18080"),
            &wg,
            true
        ));
        wg.wireguard_cidrs = vec!["10.8.0.0/24".to_string()];
        assert!(is_allowed_origin(
            "https://10.8.0.2:18080",
            Some("10.8.0.2:18080"),
            &wg,
            true
        ));
        assert!(!is_allowed_origin(
            "https://10.9.0.2:18080",
            Some("10.9.0.2:18080"),
            &wg,
            true
        ));

        assert!(IpCidr::parse_strict("0.0.0.0/0").is_err());
        assert!(IpCidr::parse_strict("::/0").is_err());
        assert!(IpCidr::parse_strict("10.0.0.0/4").is_err());
        assert!(validate_allowed_origins(&["*".to_string()]).is_err());
    }
}
