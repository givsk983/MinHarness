/// Returns true for loopback, private LAN, link-local, CGNAT, multicast, unspecified, or reserved IPs.
pub fn is_forbidden_ssrf_ip(ip: std::net::IpAddr) -> bool {
    match ip {
        std::net::IpAddr::V4(v4) => {
            let o = v4.octets();
            let is_cgnat = o[0] == 100 && (o[1] & 0b1100_0000) == 64;
            let is_benchmark = o[0] == 198 && (o[1] == 18 || o[1] == 19);
            let is_ietf_prot = o[0] == 192 && o[1] == 0 && o[2] == 0;
            v4.is_loopback()
                || v4.is_private()
                || v4.is_link_local()
                || v4.is_unspecified()
                || v4.is_broadcast()
                || v4.is_multicast()
                || v4.is_documentation()
                || is_cgnat
                || is_benchmark
                || is_ietf_prot
                || o[0] == 0
                || o[0] >= 240
        }
        std::net::IpAddr::V6(v6) => {
            let segs = v6.segments();
            let is_ula = (segs[0] & 0xfe00) == 0xfc00;
            let is_link_local = (segs[0] & 0xffc0) == 0xfe80;
            let is_site_local = (segs[0] & 0xffc0) == 0xfec0;
            v6.is_loopback()
                || v6.is_unspecified()
                || v6.is_multicast()
                || is_ula
                || is_link_local
                || is_site_local
                || v6
                    .to_ipv4_mapped()
                    .is_some_and(|v4| is_forbidden_ssrf_ip(std::net::IpAddr::V4(v4)))
                || v6
                    .to_ipv4()
                    .is_some_and(|v4| is_forbidden_ssrf_ip(std::net::IpAddr::V4(v4)))
        }
    }
}

/// Validate an outbound HTTP(S) URL for `web_fetch`, rejecting non-http(s), credentials,
/// localhost/internal hostnames, numeric IP obfuscations, and private/loopback IP literals.
pub fn validate_outbound_url(raw_url: &str) -> Result<String, String> {
    let trimmed = raw_url.trim();
    if trimmed.is_empty() {
        return Err("URL cannot be empty".to_string());
    }
    if trimmed.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err("URL contains invalid whitespace or control characters".to_string());
    }
    let lower = trimmed.to_ascii_lowercase();
    let rest = if lower.starts_with("https://") {
        &trimmed[8..]
    } else if lower.starts_with("http://") {
        &trimmed[7..]
    } else {
        return Err(format!(
            "SSRF policy allows only http:// or https:// URLs (got '{}')",
            trimmed
        ));
    };

    let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..authority_end];
    if authority.is_empty() {
        return Err("URL is missing host".to_string());
    }
    if authority.contains('@') {
        return Err("SSRF policy blocks embedded userinfo (@) in URL".to_string());
    }

    let host_raw = if let Some(after_bracket) = authority.strip_prefix('[') {
        let close = after_bracket
            .find(']')
            .ok_or_else(|| "invalid bracketed IPv6 host".to_string())?;
        let ipv6_str = &after_bracket[..close];
        let trailing = &after_bracket[close + 1..];
        if !trailing.is_empty() {
            let port_str = trailing
                .strip_prefix(':')
                .ok_or_else(|| "invalid authority after IPv6 host".to_string())?;
            let port: u16 = port_str
                .parse()
                .map_err(|_| "invalid port number".to_string())?;
            if port == 0 {
                return Err("port 0 is forbidden".to_string());
            }
        }
        let ip6: std::net::Ipv6Addr = ipv6_str
            .parse()
            .map_err(|_| format!("invalid IPv6 literal '{}'", ipv6_str))?;
        if is_forbidden_ssrf_ip(std::net::IpAddr::V6(ip6)) {
            return Err(format!(
                "SSRF policy blocked loopback/private IPv6 host '{}'",
                ipv6_str
            ));
        }
        return Ok(trimmed.to_string());
    } else if let Some((h, port_str)) = authority.rsplit_once(':') {
        let port: u16 = port_str
            .parse()
            .map_err(|_| "invalid port number".to_string())?;
        if port == 0 {
            return Err("port 0 is forbidden".to_string());
        }
        h
    } else {
        authority
    };

    let host_norm = host_raw.trim_end_matches('.').to_ascii_lowercase();
    if host_norm.is_empty() {
        return Err("URL host cannot be empty".to_string());
    }
    if host_norm == "localhost"
        || host_norm == "ip6-localhost"
        || host_norm == "ip6-loopback"
        || host_norm == "metadata.google.internal"
        || host_norm.ends_with(".localhost")
        || host_norm.ends_with(".local")
        || host_norm.ends_with(".internal")
        || host_norm.ends_with(".home.arpa")
        || host_norm.ends_with(".localdomain")
    {
        return Err(format!(
            "SSRF policy blocked local/internal hostname '{}'",
            host_norm
        ));
    }

    if let Ok(ip) = host_norm.parse::<std::net::IpAddr>() {
        if is_forbidden_ssrf_ip(ip) {
            return Err(format!(
                "SSRF policy blocked loopback/private IP '{}'",
                ip
            ));
        }
        return Ok(trimmed.to_string());
    }

    // Reject obfuscated IPv4 numeric forms (integer 2130706433, hex 0x7f.1, octal 0177.0.0.1, shorthand 127.1)
    let all_numeric_labels = host_norm.split('.').all(|lbl| {
        if lbl.is_empty() {
            return true;
        }
        if let Some(hex) = lbl.strip_prefix("0x") {
            !hex.is_empty() && hex.chars().all(|c| c.is_ascii_hexdigit())
        } else {
            lbl.chars().all(|c| c.is_ascii_digit())
        }
    });
    if all_numeric_labels {
        return Err(format!(
            "SSRF policy blocked obfuscated numeric host '{}'",
            host_norm
        ));
    }

    Ok(trimmed.to_string())
}
