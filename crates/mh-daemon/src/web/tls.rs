//! Optional tokio-rustls HTTPS/WSS server runtime and offline pure-Rust P-256 self-signed X.509 v3 generator.

use crate::channels::crypto::sha256;
use crate::config::ServerConfigFile;
use crate::web::origin::is_valid_dns_name;
use anyhow::{anyhow, Context, Result};
use axum::{extract::ConnectInfo, Router};
use base64::Engine as _;
use chrono::{Datelike, Duration as ChronoDuration, Timelike, Utc};
use hyper::server::conn::http1;
use hyper_util::rt::TokioIo;
use hyper_util::service::TowerToHyperService;
use ring::{
    rand::{SecureRandom, SystemRandom},
    signature::{EcdsaKeyPair, KeyPair, ECDSA_P256_SHA256_ASN1_SIGNING},
};
use rustls::ServerConfig;
use rustls_pki_types::{pem::PemObject, CertificateDer, PrivateKeyDer};
use serde::{Deserialize, Serialize};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tokio::net::TcpListener;
use tokio::sync::Semaphore;
use tokio_rustls::TlsAcceptor;
use tracing::{debug, warn};

const MAX_CONCURRENT_TLS_HANDSHAKES: usize = 64;
const MAX_CONCURRENT_HTTPS_CONNECTIONS: usize = 256;
const TLS_HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
const HTTPS_HEADER_READ_TIMEOUT: Duration = Duration::from_secs(15);
const MAX_TLS_PEM_BYTES: usize = 1024 * 1024;
const SELF_SIGNED_VALID_DAYS: i64 = 365;
const SELF_SIGNED_RENEW_BEFORE_DAYS: i64 = 7;

#[derive(Clone)]
pub struct TlsRuntime {
    pub acceptor: TlsAcceptor,
    pub fingerprint_sha256: String,
    pub cert_path: PathBuf,
    #[allow(dead_code)]
    pub key_path: PathBuf,
    pub self_signed: bool,
    pub expires_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct SelfSignedMeta {
    fingerprint_sha256: String,
    sans: Vec<String>,
    created_at: String,
    expires_at: String,
}

/// Validate extra SAN entries (IPv4/IPv6 or DNS hostname, no wildcards/control chars).
pub fn validate_tls_extra_sans(raw_sans: &[String]) -> Result<Vec<String>, String> {
    if raw_sans.len() > 24 {
        return Err("too many tls_extra_sans entries (max 24)".to_string());
    }
    let mut out = Vec::with_capacity(raw_sans.len());
    for raw in raw_sans {
        let t = raw.trim().trim_start_matches('[').trim_end_matches(']');
        if t.is_empty() {
            continue;
        }
        if t.contains('*')
            || t.bytes()
                .any(|b| b.is_ascii_control() || b.is_ascii_whitespace())
        {
            return Err(format!("invalid TLS SAN entry '{}'", raw));
        }
        let normalized = if let Ok(ip) = t.parse::<IpAddr>() {
            ip.to_string()
        } else {
            let lower = t.to_ascii_lowercase();
            if !is_valid_dns_name(&lower) {
                return Err(format!("invalid TLS SAN DNS name '{}'", raw));
            }
            lower
        };
        if !out.contains(&normalized) {
            out.push(normalized);
        }
    }
    Ok(out)
}

/// Compute colon-separated uppercase SHA-256 fingerprint of a DER-encoded leaf certificate.
pub fn cert_fingerprint_sha256(cert_der: &[u8]) -> String {
    let digest = sha256(cert_der);
    let mut out = String::with_capacity(digest.len() * 3 - 1);
    for (i, b) in digest.iter().enumerate() {
        if i > 0 {
            out.push(':');
        }
        use std::fmt::Write;
        let _ = write!(&mut out, "{:02X}", b);
    }
    out
}

/// Validate user-provided PEM cert/key files without following symlinks and return the leaf SHA-256 fingerprint.
pub fn validate_custom_tls_files(cert_path: &str, key_path: &str) -> Result<String> {
    let cert_p = PathBuf::from(cert_path.trim());
    let key_p = PathBuf::from(key_path.trim());
    let (_acceptor, fingerprint) = load_custom_tls_acceptor(&cert_p, &key_p)?;
    Ok(fingerprint)
}

fn load_custom_tls_acceptor(cert_path: &Path, key_path: &Path) -> Result<(TlsAcceptor, String)> {
    let cert_pem = read_file_no_follow(cert_path)
        .with_context(|| format!("failed to read TLS cert {}", cert_path.display()))?;
    let key_pem = read_file_no_follow(key_path)
        .with_context(|| format!("failed to read TLS key {}", key_path.display()))?;
    build_tls_acceptor_from_pem(&cert_pem, &key_pem)
}

/// Load user-provided PEM cert/key or offline-generate a P-256 self-signed cert under `<data_dir>/tls/`.
/// Fails closed on any configuration or parse error (never silently downgrades to plaintext HTTP).
pub fn load_or_generate_tls(
    cfg: &ServerConfigFile,
    data_dir: &Path,
    bind_ip: IpAddr,
) -> Result<TlsRuntime> {
    let cert_cfg = cfg.tls_cert_path.trim();
    let key_cfg = cfg.tls_key_path.trim();

    let runtime = if !cert_cfg.is_empty() || !key_cfg.is_empty() {
        if cert_cfg.is_empty() || key_cfg.is_empty() {
            return Err(anyhow!(
                "TLS requires both tls_cert_path and tls_key_path when either is set"
            ));
        }
        let cert_path = PathBuf::from(cert_cfg);
        let key_path = PathBuf::from(key_cfg);
        let (acceptor, fingerprint) = load_custom_tls_acceptor(&cert_path, &key_path)?;
        TlsRuntime {
            acceptor,
            fingerprint_sha256: fingerprint,
            cert_path,
            key_path,
            self_signed: false,
            expires_at: String::new(),
        }
    } else {
        if !cfg.tls_self_signed {
            return Err(anyhow!(
                "tls_enabled=true requires tls_cert_path/tls_key_path or tls_self_signed=true"
            ));
        }

        let tls_dir = data_dir.join("tls");
        let sans =
            effective_self_signed_sans(bind_ip, &cfg.tls_extra_sans).map_err(|e| anyhow!(e))?;
        load_or_regenerate_self_signed(&tls_dir, &sans, false)?
    };

    // Publish the currently loaded certificate fingerprint as world-readable (0644) inside
    // `<data_dir>/tls/` (0755; parent Android app files/ dir stays 0700 u0_aXXX) so unprivileged
    // app UIDs can pin both self-signed and custom PEM certs without accessing root-only paths.
    write_active_fingerprint(data_dir, &runtime.fingerprint_sha256)?;
    Ok(runtime)
}

/// Atomically write `<data_dir>/tls/active.sha256` (0644) for the active running TLS listener.
pub fn write_active_fingerprint(data_dir: &Path, fingerprint: &str) -> Result<()> {
    let tls_dir = data_dir.join("tls");
    ensure_not_symlink(&tls_dir)?;
    std::fs::create_dir_all(&tls_dir)
        .with_context(|| format!("failed to create TLS dir {}", tls_dir.display()))?;
    set_mode(&tls_dir, 0o755);
    let active_fp = tls_dir.join("active.sha256");
    write_private_file(&active_fp, format!("{}\n", fingerprint).as_bytes(), 0o644)
}

/// Force regeneration of the offline self-signed certificate under `<data_dir>/tls/`.
pub fn regenerate_self_signed_tls(
    data_dir: &Path,
    bind_ip: IpAddr,
    extra_sans: &[String],
) -> Result<(String, String)> {
    let tls_dir = data_dir.join("tls");
    let sans = effective_self_signed_sans(bind_ip, extra_sans).map_err(|e| anyhow!(e))?;
    let runtime = load_or_regenerate_self_signed(&tls_dir, &sans, true)?;
    Ok((runtime.fingerprint_sha256, runtime.expires_at))
}

fn effective_self_signed_sans(
    bind_ip: IpAddr,
    extra_sans: &[String],
) -> Result<Vec<String>, String> {
    let mut sans = vec![
        "localhost".to_string(),
        "127.0.0.1".to_string(),
        "::1".to_string(),
    ];
    if !bind_ip.is_unspecified() {
        let s = bind_ip.to_string();
        if !sans.contains(&s) {
            sans.push(s);
        }
    }
    for s in validate_tls_extra_sans(extra_sans)? {
        if !sans.contains(&s) {
            sans.push(s);
        }
    }
    Ok(sans)
}

fn ensure_not_symlink(path: &Path) -> Result<()> {
    match std::fs::symlink_metadata(path) {
        Ok(meta) => {
            if meta.file_type().is_symlink() {
                return Err(anyhow!(
                    "refusing to use symlink for TLS file: {}",
                    path.display()
                ));
            }
            Ok(())
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(err).with_context(|| format!("failed to stat {}", path.display())),
    }
}

fn set_mode(path: &Path, mode: u32) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode));
    }
    #[cfg(not(unix))]
    {
        let _ = (path, mode);
    }
}

fn read_file_no_follow(path: &Path) -> Result<Vec<u8>> {
    use std::io::Read;
    ensure_not_symlink(path)?;
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            ensure_not_symlink(parent)?;
        }
    }
    let mut opts = std::fs::OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.custom_flags(libc::O_NOFOLLOW);
    }
    let file = opts
        .open(path)
        .with_context(|| format!("failed to open TLS file {}", path.display()))?;
    let meta = file
        .metadata()
        .with_context(|| format!("failed to stat opened TLS file {}", path.display()))?;
    if !meta.file_type().is_file() {
        return Err(anyhow!(
            "refusing to read non-regular TLS file: {}",
            path.display()
        ));
    }
    let mut buf = Vec::new();
    file.take((MAX_TLS_PEM_BYTES + 1) as u64)
        .read_to_end(&mut buf)
        .with_context(|| format!("failed to read TLS file {}", path.display()))?;
    if buf.len() > MAX_TLS_PEM_BYTES {
        return Err(anyhow!(
            "TLS file exceeds maximum allowed size ({} bytes): {}",
            MAX_TLS_PEM_BYTES,
            path.display()
        ));
    }
    Ok(buf)
}

fn load_or_regenerate_self_signed(
    tls_dir: &Path,
    sans: &[String],
    force_regen: bool,
) -> Result<TlsRuntime> {
    let cert_path = tls_dir.join("cert.pem");
    let key_path = tls_dir.join("key.pem");
    let fp_path = tls_dir.join("cert.sha256");
    let meta_path = tls_dir.join("meta.json");

    ensure_not_symlink(tls_dir)?;
    ensure_not_symlink(&cert_path)?;
    ensure_not_symlink(&key_path)?;
    ensure_not_symlink(&fp_path)?;
    ensure_not_symlink(&meta_path)?;

    if !force_regen && cert_path.exists() && key_path.exists() && meta_path.exists() {
        if let (Ok(cert_pem), Ok(key_pem), Ok(meta_bytes)) = (
            read_file_no_follow(&cert_path),
            read_file_no_follow(&key_path),
            read_file_no_follow(&meta_path),
        ) {
            if let Ok(meta) = serde_json::from_slice::<SelfSignedMeta>(&meta_bytes) {
                let not_expiring_soon = chrono::DateTime::parse_from_rfc3339(&meta.expires_at)
                    .map(|dt| {
                        dt.with_timezone(&Utc)
                            > Utc::now() + ChronoDuration::days(SELF_SIGNED_RENEW_BEFORE_DAYS)
                    })
                    .unwrap_or(false);
                if not_expiring_soon && meta.sans == sans {
                    if let Ok((acceptor, fp)) = build_tls_acceptor_from_pem(&cert_pem, &key_pem) {
                        // Repair permissions when upgrading from older 0700/0600 layouts.
                        set_mode(tls_dir, 0o755);
                        set_mode(&key_path, 0o600);
                        set_mode(&cert_path, 0o644);
                        set_mode(&meta_path, 0o600);
                        let _ = write_private_file(&fp_path, format!("{}\n", fp).as_bytes(), 0o644);
                        return Ok(TlsRuntime {
                            acceptor,
                            fingerprint_sha256: fp,
                            cert_path,
                            key_path,
                            self_signed: true,
                            expires_at: meta.expires_at,
                        });
                    }
                }
            }
        }
    }

    std::fs::create_dir_all(tls_dir)
        .with_context(|| format!("failed to create TLS dir {}", tls_dir.display()))?;
    set_mode(tls_dir, 0o755);

    let (cert_pem, key_pem, fingerprint, expires_at) = generate_self_signed_p256_pem(sans)?;
    write_private_file(&key_path, key_pem.as_bytes(), 0o600)?;
    write_private_file(&cert_path, cert_pem.as_bytes(), 0o644)?;
    write_private_file(&fp_path, format!("{}\n", fingerprint).as_bytes(), 0o644)?;
    let meta = SelfSignedMeta {
        fingerprint_sha256: fingerprint.clone(),
        sans: sans.to_vec(),
        created_at: Utc::now().to_rfc3339(),
        expires_at: expires_at.clone(),
    };
    write_private_file(
        &meta_path,
        serde_json::to_string_pretty(&meta)?.as_bytes(),
        0o600,
    )?;

    let (acceptor, verified_fp) =
        build_tls_acceptor_from_pem(cert_pem.as_bytes(), key_pem.as_bytes())?;
    debug_assert_eq!(fingerprint, verified_fp);

    Ok(TlsRuntime {
        acceptor,
        fingerprint_sha256: verified_fp,
        cert_path,
        key_path,
        self_signed: true,
        expires_at,
    })
}

fn write_private_file(path: &Path, bytes: &[u8], mode: u32) -> Result<()> {
    ensure_not_symlink(path)?;
    let tmp = path.with_extension(format!("tmp.{}", uuid::Uuid::new_v4().simple()));
    #[cfg(unix)]
    {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(mode)
            .open(&tmp)
            .with_context(|| format!("failed to create temp file {}", tmp.display()))?;
        f.write_all(bytes)?;
        f.sync_all()?;
    }
    #[cfg(not(unix))]
    {
        let _ = mode;
        std::fs::write(&tmp, bytes)?;
    }
    std::fs::rename(&tmp, path)
        .with_context(|| format!("failed to rename {} -> {}", tmp.display(), path.display()))?;
    Ok(())
}

pub fn build_tls_acceptor_from_pem(
    cert_pem: &[u8],
    key_pem: &[u8],
) -> Result<(TlsAcceptor, String)> {
    let certs: Vec<CertificateDer<'static>> = CertificateDer::pem_slice_iter(cert_pem)
        .collect::<std::result::Result<Vec<_>, _>>()
        .context("failed to parse PEM certificate chain")?;
    if certs.is_empty() {
        return Err(anyhow!("TLS certificate PEM contains no certificates"));
    }
    let key: PrivateKeyDer<'static> =
        PrivateKeyDer::from_pem_slice(key_pem).context("failed to parse PEM private key")?;
    let fingerprint = cert_fingerprint_sha256(certs[0].as_ref());

    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let mut tls_cfg = ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .context("failed to configure TLS protocol versions")?
        .with_no_client_auth()
        .with_single_cert(certs, key)
        .context("TLS certificate and private key do not match or are invalid")?;
    tls_cfg.alpn_protocols = vec![b"http/1.1".to_vec()];
    Ok((TlsAcceptor::from(Arc::new(tls_cfg)), fingerprint))
}

/// Serve `axum::Router` over plain TCP while injecting `ConnectInfo<SocketAddr>`.
pub async fn serve_http(listener: TcpListener, app: Router) -> Result<()> {
    axum::serve(
        listener,
        app.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .await
    .map_err(Into::into)
}

/// Serve `axum::Router` over TLS (`tokio-rustls` + `hyper` HTTP/1.1 with WebSocket upgrades).
/// No plaintext fallback is permitted on the TLS socket.
pub async fn serve_https(listener: TcpListener, app: Router, tls: TlsRuntime) -> Result<()> {
    let handshake_sem = Arc::new(Semaphore::new(MAX_CONCURRENT_TLS_HANDSHAKES));
    let conn_sem = Arc::new(Semaphore::new(MAX_CONCURRENT_HTTPS_CONNECTIONS));
    loop {
        let (tcp, peer_addr) = match listener.accept().await {
            Ok(pair) => pair,
            Err(err) => {
                warn!(error = %err, "TLS TCP accept error");
                tokio::time::sleep(Duration::from_millis(50)).await;
                continue;
            }
        };
        let Ok(conn_permit) = conn_sem.clone().try_acquire_owned() else {
            debug!(peer = %peer_addr, "dropping connection: HTTPS connection limit reached");
            drop(tcp);
            continue;
        };
        let Ok(handshake_permit) = handshake_sem.clone().try_acquire_owned() else {
            debug!(peer = %peer_addr, "dropping connection: TLS handshake limit reached");
            drop(tcp);
            continue;
        };
        let acceptor = tls.acceptor.clone();
        let router = app.clone();
        tokio::spawn(async move {
            let _conn_guard = conn_permit;
            let tls_stream =
                match tokio::time::timeout(TLS_HANDSHAKE_TIMEOUT, acceptor.accept(tcp)).await {
                    Ok(Ok(stream)) => stream,
                    Ok(Err(err)) => {
                        debug!(peer = %peer_addr, error = %err, "TLS handshake failed");
                        return;
                    }
                    Err(_) => {
                        debug!(peer = %peer_addr, "TLS handshake timed out");
                        return;
                    }
                };
            drop(handshake_permit);

            let io = TokioIo::new(tls_stream);
            let peer_router = router.layer(axum::middleware::from_fn(
                move |mut req: axum::extract::Request, next: axum::middleware::Next| async move {
                    req.extensions_mut().insert(ConnectInfo(peer_addr));
                    next.run(req).await
                },
            ));
            let service = TowerToHyperService::new(peer_router);
            if let Err(err) = http1::Builder::new()
                .timer(hyper_util::rt::TokioTimer::new())
                .header_read_timeout(HTTPS_HEADER_READ_TIMEOUT)
                .serve_connection(io, service)
                .with_upgrades()
                .await
            {
                debug!(peer = %peer_addr, error = %err, "HTTPS connection closed with error");
            }
        });
    }
}

// === Pure-Rust Offline X.509 v3 P-256 Self-Signed Certificate Encoder ===

fn generate_self_signed_p256_pem(sans: &[String]) -> Result<(String, String, String, String)> {
    let rng = SystemRandom::new();
    let pkcs8 = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, &rng)
        .map_err(|_| anyhow!("failed to generate P-256 key pair"))?;
    let key_pair = EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, pkcs8.as_ref(), &rng)
        .map_err(|_| anyhow!("failed to parse generated P-256 PKCS#8 key"))?;

    let mut serial = [0u8; 16];
    rng.fill(&mut serial)
        .map_err(|_| anyhow!("OS CSPRNG failure"))?;
    serial[0] &= 0x7f;
    if serial.iter().all(|&b| b == 0) {
        serial[15] = 1;
    }

    let now = Utc::now();
    let not_before = now - ChronoDuration::minutes(5);
    let not_after = now + ChronoDuration::days(SELF_SIGNED_VALID_DAYS);

    let alg_ecdsa_sha256 = der_seq(&der_oid(&[1, 2, 840, 10045, 4, 3, 2]));
    let cn_rdn = der_set(&der_seq(
        &[
            der_oid(&[2, 5, 4, 3]),
            der_utf8_str("MinHarness Local Terminal"),
        ]
        .concat(),
    ));
    let subject = der_seq(&cn_rdn);

    let validity = der_seq(&[der_x509_time(not_before), der_x509_time(not_after)].concat());

    let spki = der_seq(
        &[
            der_seq(
                &[
                    der_oid(&[1, 2, 840, 10045, 2, 1]),    // id-ecPublicKey
                    der_oid(&[1, 2, 840, 10045, 3, 1, 7]), // prime256v1
                ]
                .concat(),
            ),
            der_bit_string(key_pair.public_key().as_ref()),
        ]
        .concat(),
    );

    let san_entries = encode_san_extension_entries(sans)?;
    let extensions = der_seq(
        &[
            // BasicConstraints (critical): CA:FALSE
            der_extension(&[2, 5, 29, 19], true, &der_seq(&[])),
            // KeyUsage (critical): digitalSignature (bit 0 = 0x80, 7 unused bits)
            der_extension(&[2, 5, 29, 15], true, &der_tlv(0x03, &[0x07, 0x80])),
            // ExtendedKeyUsage: serverAuth
            der_extension(
                &[2, 5, 29, 37],
                false,
                &der_seq(&der_oid(&[1, 3, 6, 1, 5, 5, 7, 3, 1])),
            ),
            // SubjectAlternativeName
            der_extension(&[2, 5, 29, 17], false, &der_seq(&san_entries)),
        ]
        .concat(),
    );

    let tbs_cert = der_seq(
        &[
            der_explicit(0, &der_integer(&[2])), // v3
            der_integer(&serial),
            alg_ecdsa_sha256.clone(),
            subject.clone(),
            validity,
            subject,
            spki,
            der_explicit(3, &extensions),
        ]
        .concat(),
    );

    let sig = key_pair
        .sign(&rng, &tbs_cert)
        .map_err(|_| anyhow!("failed to sign self-signed X.509 certificate"))?;

    let cert_der = der_seq(&[tbs_cert, alg_ecdsa_sha256, der_bit_string(sig.as_ref())].concat());

    let fingerprint = cert_fingerprint_sha256(&cert_der);
    let cert_pem = pem_encode("CERTIFICATE", &cert_der);
    let key_pem = pem_encode("PRIVATE KEY", pkcs8.as_ref());
    Ok((cert_pem, key_pem, fingerprint, not_after.to_rfc3339()))
}

fn encode_san_extension_entries(sans: &[String]) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    for s in sans {
        if let Ok(v4) = s.parse::<Ipv4Addr>() {
            out.extend_from_slice(&der_tlv(0x87, &v4.octets()));
        } else if let Ok(v6) = s.parse::<Ipv6Addr>() {
            out.extend_from_slice(&der_tlv(0x87, &v6.octets()));
        } else if is_valid_dns_name(s) {
            out.extend_from_slice(&der_tlv(0x82, s.as_bytes()));
        } else {
            return Err(anyhow!("invalid SAN entry '{}'", s));
        }
    }
    Ok(out)
}

fn pem_encode(label: &str, der: &[u8]) -> String {
    let b64 = base64::engine::general_purpose::STANDARD.encode(der);
    let mut out = format!("-----BEGIN {}-----\n", label);
    for chunk in b64.as_bytes().chunks(64) {
        out.push_str(std::str::from_utf8(chunk).unwrap_or(""));
        out.push('\n');
    }
    out.push_str(&format!("-----END {}-----\n", label));
    out
}

fn der_tlv(tag: u8, content: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(content.len() + 6);
    out.push(tag);
    let len = content.len();
    if len < 128 {
        out.push(len as u8);
    } else if len <= 0xff {
        out.push(0x81);
        out.push(len as u8);
    } else if len <= 0xffff {
        out.push(0x82);
        out.push((len >> 8) as u8);
        out.push(len as u8);
    } else {
        out.push(0x83);
        out.push((len >> 16) as u8);
        out.push((len >> 8) as u8);
        out.push(len as u8);
    }
    out.extend_from_slice(content);
    out
}

fn der_seq(content: &[u8]) -> Vec<u8> {
    der_tlv(0x30, content)
}

fn der_set(content: &[u8]) -> Vec<u8> {
    der_tlv(0x31, content)
}

fn der_explicit(num: u8, content: &[u8]) -> Vec<u8> {
    der_tlv(0xa0 | num, content)
}

fn der_integer(unsigned_be: &[u8]) -> Vec<u8> {
    let mut start = 0;
    while start + 1 < unsigned_be.len() && unsigned_be[start] == 0 {
        start += 1;
    }
    let slice = &unsigned_be[start..];
    if slice.first().map(|b| b & 0x80 != 0).unwrap_or(false) {
        let mut buf = Vec::with_capacity(slice.len() + 1);
        buf.push(0);
        buf.extend_from_slice(slice);
        der_tlv(0x02, &buf)
    } else {
        der_tlv(0x02, slice)
    }
}

fn der_bit_string(bytes: &[u8]) -> Vec<u8> {
    let mut buf = Vec::with_capacity(bytes.len() + 1);
    buf.push(0); // unused bits
    buf.extend_from_slice(bytes);
    der_tlv(0x03, &buf)
}

fn der_utf8_str(s: &str) -> Vec<u8> {
    der_tlv(0x0c, s.as_bytes())
}

/// Encode X.509 Time per RFC 5280 §4.1.2.5: UTCTime for years through 2049, GeneralizedTime for 2050+.
fn der_x509_time(dt: chrono::DateTime<Utc>) -> Vec<u8> {
    if dt.year() >= 1950 && dt.year() < 2050 {
        let formatted = format!(
            "{:02}{:02}{:02}{:02}{:02}{:02}Z",
            dt.year() % 100,
            dt.month(),
            dt.day(),
            dt.hour(),
            dt.minute(),
            dt.second()
        );
        der_tlv(0x17, formatted.as_bytes())
    } else {
        let formatted = format!(
            "{:04}{:02}{:02}{:02}{:02}{:02}Z",
            dt.year(),
            dt.month(),
            dt.day(),
            dt.hour(),
            dt.minute(),
            dt.second()
        );
        der_tlv(0x18, formatted.as_bytes())
    }
}

fn der_oid(arcs: &[u64]) -> Vec<u8> {
    let mut buf = Vec::new();
    if arcs.len() >= 2 {
        buf.push((arcs[0] * 40 + arcs[1]) as u8);
        for &arc in &arcs[2..] {
            let mut tmp = [0u8; 10];
            let mut n = arc;
            let mut idx = tmp.len();
            loop {
                idx -= 1;
                tmp[idx] = (n & 0x7f) as u8;
                n >>= 7;
                if n == 0 {
                    break;
                }
            }
            for i in idx..tmp.len() - 1 {
                buf.push(tmp[i] | 0x80);
            }
            buf.push(tmp[tmp.len() - 1]);
        }
    }
    der_tlv(0x06, &buf)
}

fn der_extension(oid: &[u64], critical: bool, value: &[u8]) -> Vec<u8> {
    let mut inner = der_oid(oid);
    if critical {
        inner.extend_from_slice(&der_tlv(0x01, &[0xff]));
    }
    inner.extend_from_slice(&der_tlv(0x04, value));
    der_seq(&inner)
}
