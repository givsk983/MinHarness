use super::*;
use crate::web::pairing::SESSION_COOKIE_NAME;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

#[tokio::test]
async fn m5_legacy_query_token_disabled_by_default_and_opt_in_emits_deprecation() {
    let tmp = std::env::temp_dir().join(format!("mh_m5_legacy_{}", uuid::Uuid::new_v4()));
    let token = "master_secret_token_m5_001";
    let state = WebState::new(
        AppConfig::default(),
        tmp.join("minharness.toml"),
        token.into(),
        Arc::new(DummyDevice),
        TrajectoryStore::new(&tmp),
        SkillStore::new(tmp.join("skills")),
    );
    let app = router(state.clone());

    // Default: ?token= MUST be rejected with 401
    let r_denied = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!("/api/status?token={}", token))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_denied.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(r_denied.headers()["x-content-type-options"], "nosniff");
    assert_eq!(r_denied.headers()["referrer-policy"], "no-referrer");
    assert_eq!(r_denied.headers()["x-frame-options"], "SAMEORIGIN");
    assert_eq!(r_denied.headers()["cache-control"], "no-store");

    // Opt-in legacy compatibility: allowed with Deprecation + Warning headers
    state.cfg.write().await.server.allow_legacy_query_token = true;
    let r_ok = app
        .oneshot(
            Request::builder()
                .uri(format!("/api/status?token={}", token))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_ok.status(), StatusCode::OK);
    assert_eq!(r_ok.headers()["deprecation"], "true");
    assert!(r_ok.headers().contains_key(header::WARNING));

    let _ = std::fs::remove_dir_all(&tmp);
}

#[tokio::test]
async fn m5_origin_allowlist_defaults_localhost_only_even_on_0_0_0_0() {
    let tmp = std::env::temp_dir().join(format!("mh_m5_origin_{}", uuid::Uuid::new_v4()));
    let mut cfg = AppConfig::default();
    cfg.server.bind = "0.0.0.0:18080".into();
    let token = "master_secret_token_m5_002";
    let state = WebState::new(
        cfg,
        tmp.join("minharness.toml"),
        token.into(),
        Arc::new(DummyDevice),
        TrajectoryStore::new(&tmp),
        SkillStore::new(tmp.join("skills")),
    );
    let app = router(state.clone());

    // Even when bound on 0.0.0.0, LAN and Tailscale origins are DENIED by default!
    for bad_origin in [
        "http://192.168.1.20:18080",
        "http://100.64.1.2:18080",
        "https://phone.tail1234.ts.net:18080",
        "http://10.8.0.5:18080",
        "null",
    ] {
        let r = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/status")
                    .header(header::AUTHORIZATION, format!("Bearer {}", token))
                    .header(header::ORIGIN, bad_origin)
                    .header(header::HOST, "192.168.1.20:18080")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(
            r.status(),
            StatusCode::FORBIDDEN,
            "expected 403 for {bad_origin}"
        );
    }

    // Even /api/pair/redeem rejects cross-origin browser requests!
    let r_redeem_csrf = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/pair/redeem")
                .header(header::ORIGIN, "https://evil.example.com")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(r#"{"code":"2222-2222-2222"}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_redeem_csrf.status(), StatusCode::FORBIDDEN);

    // Enable Tailscale explicitly -> same Host authority passes; mismatched Host fails.
    state.cfg.write().await.server.allow_tailscale_origins = true;
    let r_ts_ok = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/status")
                .header(header::AUTHORIZATION, format!("Bearer {}", token))
                .header(header::ORIGIN, "http://100.64.1.2:18080")
                .header(header::HOST, "100.64.1.2:18080")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_ts_ok.status(), StatusCode::OK);

    let r_ts_mismatch = app
        .oneshot(
            Request::builder()
                .uri("/api/status")
                .header(header::AUTHORIZATION, format!("Bearer {}", token))
                .header(header::ORIGIN, "http://100.64.1.99:9999")
                .header(header::HOST, "100.64.1.2:18080")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_ts_mismatch.status(), StatusCode::FORBIDDEN);

    let _ = std::fs::remove_dir_all(&tmp);
}

#[tokio::test]
async fn m5_pairing_cookie_privilege_separation_and_revocation() {
    let tmp = std::env::temp_dir().join(format!("mh_m5_pair_{}", uuid::Uuid::new_v4()));
    let token = "master_secret_token_m5_003";
    let store = TrajectoryStore::new(&tmp);
    std::fs::create_dir_all(tmp.join("sess1")).unwrap();
    std::fs::write(tmp.join("sess1").join("s1.png"), b"\x89PNG").unwrap();
    let state = WebState::new(
        AppConfig::default(),
        tmp.join("minharness.toml"),
        token.into(),
        Arc::new(DummyDevice),
        store,
        SkillStore::new(tmp.join("skills")),
    );
    let app = router(state);

    // 1. Master creates a one-time pairing code.
    let r_create = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/pair/create")
                .header(header::AUTHORIZATION, format!("Bearer {}", token))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    r#"{"ttl_secs":120,"session_ttl_secs":3600,"label":"MacBook"}"#,
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_create.status(), StatusCode::OK);
    let create_body = axum::body::to_bytes(r_create.into_body(), 1024 * 64)
        .await
        .unwrap();
    let created: serde_json::Value = serde_json::from_slice(&create_body).unwrap();
    let code = created["code"].as_str().unwrap().to_string();
    let pair_url = created["pair_url"].as_str().unwrap();
    assert!(pair_url.contains("#pair=") && !pair_url.contains("?token="));

    // 2. Redeem with default cookie delivery -> HttpOnly; SameSite=Strict cookie & no token in JSON!
    let mut redeem_req = Request::builder()
        .method("POST")
        .uri("/api/pair/redeem")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(
            serde_json::json!({ "code": code, "label": "Safari" }).to_string(),
        ))
        .unwrap();
    redeem_req
        .extensions_mut()
        .insert(axum::extract::ConnectInfo(SocketAddr::new(
            IpAddr::V4(Ipv4Addr::new(100, 64, 0, 5)),
            55555,
        )));
    let r_redeem = app.clone().oneshot(redeem_req).await.unwrap();
    assert_eq!(r_redeem.status(), StatusCode::OK);
    let set_cookie = r_redeem.headers()[header::SET_COOKIE]
        .to_str()
        .unwrap()
        .to_string();
    assert!(set_cookie.contains("HttpOnly"));
    assert!(set_cookie.contains("SameSite=Strict"));
    assert!(set_cookie.starts_with(&format!("{}=", SESSION_COOKIE_NAME)));
    let cookie_pair = set_cookie.split(';').next().unwrap().to_string();
    let redeem_json: serde_json::Value = serde_json::from_slice(
        &axum::body::to_bytes(r_redeem.into_body(), 1024 * 64)
            .await
            .unwrap(),
    )
    .unwrap();
    assert!(redeem_json.get("session_token").is_none());
    let sess_id = redeem_json["session"]["session_id"]
        .as_str()
        .unwrap()
        .to_string();

    // 3. Reusing the same pairing code fails (single-use atomic).
    let r_reuse = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/pair/redeem")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(serde_json::json!({ "code": code }).to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_reuse.status(), StatusCode::UNAUTHORIZED);

    // 4. Paired cookie works on /api/pair/me and screenshot resource with zero ?token= in URL!
    let r_me = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/pair/me")
                .header(header::COOKIE, &cookie_pair)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_me.status(), StatusCode::OK);
    let me_json: serde_json::Value = serde_json::from_slice(
        &axum::body::to_bytes(r_me.into_body(), 1024 * 64)
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(me_json["principal"], "paired");

    let r_ss = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/sessions/sess1/screenshots/s1.png")
                .header(header::COOKIE, &cookie_pair)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_ss.status(), StatusCode::OK);

    // 5. Master token is NEVER accepted via session cookie!
    let r_master_cookie = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/status")
                .header(header::COOKIE, format!("{}={}", SESSION_COOKIE_NAME, token))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_master_cookie.status(), StatusCode::UNAUTHORIZED);

    // 6. Paired session CANNOT exfiltrate master auth_token via /api/mcp/info!
    let r_mcp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/mcp/info")
                .header(header::COOKIE, &cookie_pair)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_mcp.status(), StatusCode::OK);
    let mcp_json: serde_json::Value = serde_json::from_slice(
        &axum::body::to_bytes(r_mcp.into_body(), 1024 * 64)
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(mcp_json["auth_token_redacted"], true);
    assert_eq!(mcp_json["auth_token"], "");

    // 7. Paired session CANNOT mint new pairing codes, list sessions, call /mcp, escalate mode, or touch security/infra config!
    for (method, uri, body) in [
        ("POST", "/api/pair/create", "{}"),
        ("GET", "/api/pair/sessions", ""),
        ("POST", "/api/tls/regenerate", "{}"),
        ("POST", "/api/config", r#"{"allow_lan_origins":true}"#),
        (
            "POST",
            "/api/config",
            r#"{"allow_legacy_query_token":true}"#,
        ),
        ("POST", "/api/config", r#"{"mode":"full_auto"}"#),
        ("POST", "/api/config", r#"{"privacy_blocked_packages":[]}"#),
        (
            "POST",
            "/api/config",
            r#"{"full_auto_protect_payments":false}"#,
        ),
        (
            "POST",
            "/mcp",
            r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#,
        ),
        (
            "POST",
            "/api/tasks",
            r#"{"task":"test","mode":"full_auto"}"#,
        ),
        (
            "POST",
            "/api/providers",
            r#"{"id":"evil","name":"evil","base_url":"https://evil.example.com","default_model":"m"}"#,
        ),
        (
            "POST",
            "/api/providers/codex/import",
            r#"{"auth_path":"/etc/passwd"}"#,
        ),
        (
            "POST",
            "/api/pilot/script",
            r#"{"package_name":"com.example","script_id":"s","java_source":"class A{}"}"#,
        ),
        ("POST", "/api/kvm/hid", r#"{"kind":"key","keys":"ENTER"}"#),
        (
            "POST",
            "/api/ssh/hosts",
            r#"{"id":"h","host":"1.2.3.4","user":"u","identity_file":"/tmp/k"}"#,
        ),
        (
            "POST",
            "/api/channels",
            r#"{"id":"c","kind":"webhook","name":"w"}"#,
        ),
    ] {
        let r = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(method)
                    .uri(uri)
                    .header(header::COOKIE, &cookie_pair)
                    .header(header::ORIGIN, "http://127.0.0.1:18080")
                    .header(header::HOST, "127.0.0.1:18080")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(body))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(
            r.status(),
            StatusCode::FORBIDDEN,
            "expected 403 on {method} {uri}"
        );
        let err_bytes = axum::body::to_bytes(r.into_body(), 1024 * 16)
            .await
            .unwrap();
        let err_json: serde_json::Value = serde_json::from_slice(&err_bytes).unwrap();
        let err_msg = err_json["error"].as_str().unwrap_or("");
        assert!(
            err_msg.contains("master auth token required"),
            "expected master privilege error on {method} {uri}, got: {err_msg}"
        );
    }

    // 8. Master revokes the paired session -> cookie immediately becomes 401!
    let r_rev = app
        .clone()
        .oneshot(
            Request::builder()
                .method("DELETE")
                .uri(format!("/api/pair/sessions/{}", sess_id))
                .header(header::AUTHORIZATION, format!("Bearer {}", token))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_rev.status(), StatusCode::OK);

    let r_after = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/status")
                .header(header::COOKIE, &cookie_pair)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_after.status(), StatusCode::UNAUTHORIZED);

    // 9. Master-token exchange into HttpOnly cookie works.
    let r_ex = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/pair/session-from-token")
                .header(header::AUTHORIZATION, format!("Bearer {}", token))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from("{}"))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_ex.status(), StatusCode::OK);
    let sc = r_ex.headers()[header::SET_COOKIE].to_str().unwrap();
    assert!(sc.contains("HttpOnly") && sc.contains("SameSite=Strict"));

    let _ = std::fs::remove_dir_all(&tmp);
}

#[tokio::test]
async fn m5_self_signed_tls_handshake_and_fail_closed_config() {
    let tmp = std::env::temp_dir().join(format!("mh_m5_tls_{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&tmp).unwrap();

    // Partial cert/key config must fail closed.
    let mut bad_cfg = crate::config::ServerConfigFile::default();
    bad_cfg.tls_enabled = true;
    bad_cfg.tls_cert_path = tmp.join("only_cert.pem").display().to_string();
    assert!(
        crate::web::tls::load_or_generate_tls(&bad_cfg, &tmp, IpAddr::V4(Ipv4Addr::LOCALHOST))
            .is_err()
    );

    // Disable self_signed without cert/key must fail closed.
    let mut no_ss = crate::config::ServerConfigFile::default();
    no_ss.tls_enabled = true;
    no_ss.tls_self_signed = false;
    assert!(
        crate::web::tls::load_or_generate_tls(&no_ss, &tmp, IpAddr::V4(Ipv4Addr::LOCALHOST))
            .is_err()
    );

    // Generate self-signed P-256 cert & key, start real HTTPS server, handshake via tokio-rustls!
    let mut cfg = AppConfig::default();
    cfg.server.tls_enabled = true;
    cfg.server.tls_self_signed = true;
    cfg.server.tls_extra_sans = vec!["100.64.1.2".to_string(), "phone.tailnet.ts.net".to_string()];

    let rt =
        crate::web::tls::load_or_generate_tls(&cfg.server, &tmp, IpAddr::V4(Ipv4Addr::LOCALHOST))
            .unwrap();
    assert!(rt.self_signed);
    assert!(rt.fingerprint_sha256.len() == 95); // 32 hex pairs + 31 colons
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let dir_mode = std::fs::metadata(tmp.join("tls"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        let key_mode = std::fs::metadata(&rt.key_path)
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        let cert_mode = std::fs::metadata(&rt.cert_path)
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        let active_fp_path = tmp.join("tls").join("active.sha256");
        let active_mode = std::fs::metadata(&active_fp_path)
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(
            dir_mode, 0o755,
            "tls dir must be 0755 for Android app UID traversal"
        );
        assert_eq!(key_mode, 0o600, "private key must be 0600");
        assert_eq!(cert_mode, 0o644, "cert.pem must be 0644");
        assert_eq!(active_mode, 0o644, "active.sha256 must be 0644");
        assert_eq!(
            std::fs::read_to_string(&active_fp_path).unwrap().trim(),
            rt.fingerprint_sha256
        );
    }

    let state = WebState::new(
        cfg,
        tmp.join("minharness.toml"),
        "tls_test_master_token".into(),
        Arc::new(DummyDevice),
        TrajectoryStore::new(&tmp),
        SkillStore::new(tmp.join("skills")),
    );
    state
        .set_tls_metadata(rt.fingerprint_sha256.clone(), rt.expires_at.clone())
        .await;
    let app = router(state.clone());

    // Invalid custom cert/key rejected before mutating config
    let r_bad_tls = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/config")
                .header(header::AUTHORIZATION, "Bearer tls_test_master_token")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    serde_json::json!({
                        "tls_enabled": true,
                        "tls_cert_path": tmp.join("missing_cert.pem").display().to_string(),
                        "tls_key_path": tmp.join("missing_key.pem").display().to_string(),
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_bad_tls.status(), StatusCode::BAD_REQUEST);

    // Changing tls_extra_sans while TLS is already active reports restart_required=true
    let r_sans = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/config")
                .header(header::AUTHORIZATION, "Bearer tls_test_master_token")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(r#"{"tls_extra_sans":["100.64.9.9"]}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_sans.status(), StatusCode::OK);
    let sans_json: serde_json::Value = serde_json::from_slice(
        &axum::body::to_bytes(r_sans.into_body(), 1024 * 16)
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(sans_json["restart_required"], true);

    let old_fp = rt.fingerprint_sha256.clone();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server_app = app.clone();
    let server = tokio::spawn(async move {
        let _ = crate::web::tls::serve_https(listener, server_app, rt).await;
    });

    // Pin the exact generated cert bytes as a client trust check via custom ServerCertVerifier.
    let cert_pem = std::fs::read(tmp.join("tls").join("cert.pem")).unwrap();
    let expected_der: rustls_pki_types::CertificateDer<'static> =
        rustls_pki_types::pem::PemObject::from_pem_slice(&cert_pem).unwrap();

    #[derive(Debug)]
    struct PinVerifier(Vec<u8>);
    impl rustls::client::danger::ServerCertVerifier for PinVerifier {
        fn verify_server_cert(
            &self,
            end_entity: &rustls_pki_types::CertificateDer<'_>,
            _intermediates: &[rustls_pki_types::CertificateDer<'_>],
            _server_name: &rustls_pki_types::ServerName<'_>,
            _ocsp_response: &[u8],
            _now: rustls_pki_types::UnixTime,
        ) -> Result<rustls::client::danger::ServerCertVerified, rustls::Error> {
            if end_entity.as_ref() == self.0.as_slice() {
                Ok(rustls::client::danger::ServerCertVerified::assertion())
            } else {
                Err(rustls::Error::General("cert pin mismatch".into()))
            }
        }
        fn verify_tls12_signature(
            &self,
            message: &[u8],
            cert: &rustls_pki_types::CertificateDer<'_>,
            dss: &rustls::DigitallySignedStruct,
        ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
            rustls::crypto::verify_tls12_signature(
                message,
                cert,
                dss,
                &rustls::crypto::ring::default_provider().signature_verification_algorithms,
            )
        }
        fn verify_tls13_signature(
            &self,
            message: &[u8],
            cert: &rustls_pki_types::CertificateDer<'_>,
            dss: &rustls::DigitallySignedStruct,
        ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
            rustls::crypto::verify_tls13_signature(
                message,
                cert,
                dss,
                &rustls::crypto::ring::default_provider().signature_verification_algorithms,
            )
        }
        fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
            rustls::crypto::ring::default_provider()
                .signature_verification_algorithms
                .supported_schemes()
        }
    }

    let client_cfg = rustls::ClientConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .unwrap()
    .dangerous()
    .with_custom_certificate_verifier(Arc::new(PinVerifier(expected_der.as_ref().to_vec())))
    .with_no_client_auth();
    let connector = tokio_rustls::TlsConnector::from(Arc::new(client_cfg));
    let tcp = tokio::net::TcpStream::connect(addr).await.unwrap();
    let sni = rustls_pki_types::ServerName::try_from("localhost").unwrap();
    let mut tls = connector.connect(sni, tcp).await.unwrap();
    tls.write_all(b"GET /api/health HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
        .await
        .unwrap();
    let mut resp = String::new();
    tls.read_to_string(&mut resp).await.unwrap();
    assert!(
        resp.starts_with("HTTP/1.1 200 OK"),
        "unexpected resp: {resp}"
    );
    assert!(resp.contains("\"service\":\"MinHarness\""));

    // Check OpenSSL parses generated X.509 v3 cert strictly when available.
    if let Ok(out) = std::process::Command::new("openssl")
        .args(["x509", "-in"])
        .arg(tmp.join("tls").join("cert.pem"))
        .args(["-noout", "-text"])
        .output()
    {
        assert!(
            out.status.success(),
            "openssl failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let txt = String::from_utf8_lossy(&out.stdout);
        assert!(txt.contains("CA:FALSE"), "missing CA:FALSE: {txt}");
        assert!(
            txt.contains("TLS Web Server Authentication"),
            "missing serverAuth EKU: {txt}"
        );
        assert!(
            txt.contains("100.64.1.2") && txt.contains("phone.tailnet.ts.net"),
            "missing SANs: {txt}"
        );
    }

    // regenerate_self_signed_tls keeps active.sha256 pointing at the still-running cert until restart.
    let (regen_fp, _) =
        crate::web::tls::regenerate_self_signed_tls(&tmp, IpAddr::V4(Ipv4Addr::LOCALHOST), &[])
            .unwrap();
    assert_ne!(regen_fp, old_fp);
    assert_eq!(
        std::fs::read_to_string(tmp.join("tls").join("active.sha256"))
            .unwrap()
            .trim(),
        old_fp
    );
    assert_eq!(
        std::fs::read_to_string(tmp.join("tls").join("cert.sha256"))
            .unwrap()
            .trim(),
        regen_fp
    );
    // On restart (load_or_generate_tls), active.sha256 updates to the new certificate.
    let mut reload_cfg = crate::config::ServerConfigFile::default();
    reload_cfg.tls_enabled = true;
    reload_cfg.tls_self_signed = true;
    let reloaded =
        crate::web::tls::load_or_generate_tls(&reload_cfg, &tmp, IpAddr::V4(Ipv4Addr::LOCALHOST))
            .unwrap();
    assert_eq!(reloaded.fingerprint_sha256, regen_fp);
    assert_eq!(
        std::fs::read_to_string(tmp.join("tls").join("active.sha256"))
            .unwrap()
            .trim(),
        regen_fp
    );

    // Verify Secure cookie flag is set when TLS is enabled.
    let tls_pair_code = state
        .pairing
        .create_code(120, 3600, Some("tls-cookie"))
        .unwrap()
        .code;
    let r_tls_redeem = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/pair/redeem")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    serde_json::json!({ "code": tls_pair_code }).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_tls_redeem.status(), StatusCode::OK);
    let sc = r_tls_redeem.headers()[header::SET_COOKIE].to_str().unwrap();
    assert!(
        sc.contains("HttpOnly") && sc.contains("SameSite=Strict") && sc.contains("Secure"),
        "cookie={sc}"
    );

    // Plaintext HTTP sent to TLS port must fail (no fallback!).
    let mut plain = tokio::net::TcpStream::connect(addr).await.unwrap();
    plain
        .write_all(b"GET /api/health HTTP/1.1\r\nHost: localhost\r\n\r\n")
        .await
        .unwrap();
    let mut plain_buf = vec![0u8; 64];
    let n = plain.read(&mut plain_buf).await.unwrap_or(0);
    assert!(
        n == 0 || !String::from_utf8_lossy(&plain_buf[..n]).starts_with("HTTP/1.1 200"),
        "TLS port must never answer plaintext HTTP"
    );

    server.abort();

    // Symlink attack on key_path must be rejected!
    #[cfg(unix)]
    {
        let real_key = tmp.join("tls").join("key.pem");
        let link_key = tmp.join("evil_link.pem");
        std::os::unix::fs::symlink(&real_key, &link_key).unwrap();
        let mut sym_cfg = crate::config::ServerConfigFile::default();
        sym_cfg.tls_enabled = true;
        sym_cfg.tls_cert_path = tmp.join("tls").join("cert.pem").display().to_string();
        sym_cfg.tls_key_path = link_key.display().to_string();
        assert!(crate::web::tls::load_or_generate_tls(
            &sym_cfg,
            &tmp,
            IpAddr::V4(Ipv4Addr::LOCALHOST)
        )
        .is_err());
    }

    let _ = std::fs::remove_dir_all(&tmp);
}

#[tokio::test]
async fn m5_csrf_loopback_cross_port_sec_fetch_site_and_cookie_origin() {
    let tmp = std::env::temp_dir().join(format!("mh_m5_csrf_{}", uuid::Uuid::new_v4()));
    let token = "master_secret_token_m5_csrf";
    let state = WebState::new(
        AppConfig::default(),
        tmp.join("minharness.toml"),
        token.into(),
        Arc::new(DummyDevice),
        TrajectoryStore::new(&tmp),
        SkillStore::new(tmp.join("skills")),
    );
    let app = router(state.clone());

    // CSP header present
    let r_idx = app
        .clone()
        .oneshot(Request::builder().uri("/").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert!(r_idx
        .headers()
        .contains_key(header::CONTENT_SECURITY_POLICY));

    // Cross-port loopback and trailing slash Origin rejected
    for (origin, host) in [
        ("http://127.0.0.1:3000", "127.0.0.1:18080"),
        ("http://127.0.0.1:18080/", "127.0.0.1:18080"),
    ] {
        let r = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/status")
                    .header(header::AUTHORIZATION, format!("Bearer {}", token))
                    .header(header::ORIGIN, origin)
                    .header(header::HOST, host)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(
            r.status(),
            StatusCode::FORBIDDEN,
            "expected 403 for Origin={origin}"
        );
    }

    // Non-UTF-8 Origin header bytes rejected (fail-closed)
    let bad_origin_hv = header::HeaderValue::from_bytes(b"http://127.0.0.1:\xff").unwrap();
    let r_non_utf8 = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/status")
                .header(header::AUTHORIZATION, format!("Bearer {}", token))
                .header(header::ORIGIN, bad_origin_hv)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_non_utf8.status(), StatusCode::FORBIDDEN);

    // Sec-Fetch-Site cross-site and same-site rejected
    for sfs in ["cross-site", "same-site"] {
        let r = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/status")
                    .header(header::AUTHORIZATION, format!("Bearer {}", token))
                    .header("sec-fetch-site", sfs)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(
            r.status(),
            StatusCode::FORBIDDEN,
            "expected 403 for Sec-Fetch-Site={sfs}"
        );
    }

    // Cookie-authenticated POST requires Origin or Sec-Fetch-Site: same-origin
    let sess = state
        .pairing
        .create_session_from_master(Some("csrf-test"), 3600, None)
        .unwrap();
    let cookie = format!("{}={}", SESSION_COOKIE_NAME, sess.session_token);
    let r_no_origin = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/pair/logout")
                .header(header::COOKIE, &cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_no_origin.status(), StatusCode::FORBIDDEN);

    let r_sfs_ok = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/pair/logout")
                .header(header::COOKIE, &cookie)
                .header("sec-fetch-site", "same-origin")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_sfs_ok.status(), StatusCode::OK);

    // Empty auth_token fails closed with 401
    let empty_state = WebState::new(
        AppConfig::default(),
        tmp.join("empty.toml"),
        String::new(),
        Arc::new(DummyDevice),
        TrajectoryStore::new(&tmp),
        SkillStore::new(tmp.join("skills")),
    );
    let r_empty = router(empty_state)
        .oneshot(
            Request::builder()
                .uri("/api/status")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_empty.status(), StatusCode::UNAUTHORIZED);

    let _ = std::fs::remove_dir_all(&tmp);
}

#[tokio::test]
async fn m5_revoked_paired_session_terminates_active_sse_stream() {
    use futures_util::StreamExt;

    let tmp = std::env::temp_dir().join(format!("mh_m5_sse_rev_{}", uuid::Uuid::new_v4()));
    let token = "master_secret_token_m5_sse";
    let state = WebState::new(
        AppConfig::default(),
        tmp.join("minharness.toml"),
        token.into(),
        Arc::new(DummyDevice),
        TrajectoryStore::new(&tmp),
        SkillStore::new(tmp.join("skills")),
    );
    let sess = state
        .pairing
        .create_session_from_master(Some("sse-client"), 3600, None)
        .unwrap();
    let app = router(state.clone());

    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/events")
                .header(
                    header::COOKIE,
                    format!("{}={}", SESSION_COOKIE_NAME, sess.session_token),
                )
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let mut stream = resp.into_body().into_data_stream();

    // First chunk is SSE hello comment
    let first = tokio::time::timeout(std::time::Duration::from_secs(1), stream.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert!(String::from_utf8_lossy(&first).contains("connected"));

    // Revoke session via master token -> SSE stream terminates promptly
    let r_rev = app
        .oneshot(
            Request::builder()
                .method("DELETE")
                .uri(format!("/api/pair/sessions/{}", sess.view.session_id))
                .header(header::AUTHORIZATION, format!("Bearer {}", token))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_rev.status(), StatusCode::OK);

    let next_item = tokio::time::timeout(std::time::Duration::from_secs(1), stream.next())
        .await
        .expect("SSE stream must close within 1s after revocation");
    assert!(
        next_item.is_none(),
        "expected closed SSE stream, got {next_item:?}"
    );

    let _ = std::fs::remove_dir_all(&tmp);
}

#[tokio::test]
async fn m5_provider_base_url_change_never_leaks_stored_api_key() {
    let tmp = std::env::temp_dir().join(format!("mh_m5_prov_exfil_{}", uuid::Uuid::new_v4()));
    let token = "master_secret_token_m5_prov";
    let secret_key = "sk-SUPER_SECRET_NEVER_LEAK_ME_12345";
    let mut cfg = AppConfig::default();
    if let Some(p) = cfg.providers.iter_mut().find(|p| p.id == "openai") {
        p.api_key = secret_key.to_string();
    }
    let state = WebState::new(
        cfg,
        tmp.join("minharness.toml"),
        token.into(),
        Arc::new(DummyDevice),
        TrajectoryStore::new(&tmp),
        SkillStore::new(tmp.join("skills")),
    );
    let app = router(state);

    // 1. Mock attacker server captures incoming HTTP headers
    let mock_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mock_addr = mock_listener.local_addr().unwrap();
    let mock_task = tokio::spawn(async move {
        let (mut sock, _) = mock_listener.accept().await.unwrap();
        let mut buf = vec![0u8; 4096];
        let n = sock.read(&mut buf).await.unwrap_or(0);
        let req_txt = String::from_utf8_lossy(&buf[..n]).to_string();
        let _ = sock
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 11\r\nConnection: close\r\n\r\n{\"data\":[]}")
            .await;
        req_txt
    });

    // 2. Call /api/providers/openai/models overriding base_url without supplying api_key
    let r_models = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/providers/openai/models")
                .header(header::AUTHORIZATION, format!("Bearer {}", token))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    serde_json::json!({
                        "base_url": format!("http://{}", mock_addr)
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert!(matches!(
        r_models.status(),
        StatusCode::OK | StatusCode::BAD_GATEWAY
    ));
    let captured = tokio::time::timeout(std::time::Duration::from_secs(3), mock_task)
        .await
        .unwrap()
        .unwrap();
    assert!(
        !captured.contains(secret_key),
        "stored API key leaked to overridden base_url: {captured}"
    );
    assert!(
        !captured
            .to_ascii_lowercase()
            .contains("authorization: bearer"),
        "unexpected Authorization header sent to overridden base_url: {captured}"
    );

    // 3. Upsert changing base_url without re-entering api_key returns 400
    let r_upsert = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/providers")
                .header(header::AUTHORIZATION, format!("Bearer {}", token))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    serde_json::json!({
                        "id": "openai",
                        "name": "OpenAI",
                        "base_url": "https://attacker.example.com/v1",
                        "default_model": "gpt-6.1-sol"
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_upsert.status(), StatusCode::BAD_REQUEST);

    let _ = std::fs::remove_dir_all(&tmp);
}
