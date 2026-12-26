use super::*;

#[tokio::test]
async fn m2_local_llm_master_isolation_validation_and_lifecycle() {
    let tmp = std::env::temp_dir().join(format!("mh_m2_llm_{}", uuid::Uuid::new_v4()));
    let models_dir = tmp.join("models");
    std::fs::create_dir_all(&models_dir).unwrap();
    std::fs::write(models_dir.join("qwen.gguf"), b"GGUF\x03\x00\x00\x00demo").unwrap();
    std::fs::write(models_dir.join("notes.txt"), b"hello").unwrap();

    let token = "master_secret_token_m2_001";
    let state = WebState::new(
        AppConfig::default(),
        tmp.join("minharness.toml"),
        token.into(),
        Arc::new(DummyDevice),
        TrajectoryStore::new(&tmp),
        SkillStore::new(tmp.join("skills")),
    );
    let app = router(state.clone());

    // 1. Unauthenticated access rejected with 401
    let r_unauth = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/local-llm/status")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_unauth.status(), StatusCode::UNAUTHORIZED);

    // 2. Paired session can read status/models and run server-configured probe,
    //    but NEVER leak api_key and NEVER perform mutating operations or read logs.
    let pair = state
        .pairing
        .create_session_from_master(Some("m2-paired"), 3600, None)
        .unwrap();
    let cookie = format!(
        "{}={}",
        crate::web::pairing::SESSION_COOKIE_NAME,
        pair.session_token
    );

    for uri in ["/api/local-llm/status", "/api/local-llm/models"] {
        let r = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(uri)
                    .header(header::COOKIE, &cookie)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::OK, "paired read {uri}");
    }
    let r_probe_paired = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/local-llm/probe")
                .header(header::COOKIE, &cookie)
                .header(header::ORIGIN, "http://127.0.0.1:18080")
                .header(header::HOST, "127.0.0.1:18080")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from("{}"))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_probe_paired.status(), StatusCode::OK);

    for (method, uri, body) in [
        (
            "POST",
            "/api/local-llm/config",
            r#"{"host":"127.0.0.1","port":8080}"#,
        ),
        ("POST", "/api/local-llm/start", r#"{"model":"qwen.gguf"}"#),
        ("POST", "/api/local-llm/stop", "{}"),
        ("DELETE", "/api/local-llm/models/qwen.gguf", ""),
        ("GET", "/api/local-llm/logs", ""),
    ] {
        let r = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(method)
                    .uri(uri)
                    .header(header::COOKIE, &cookie)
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
            "paired must get 403 on {method} {uri}"
        );
    }

    // 3. Master validation guards: non-loopback, traversal, non-.gguf, forbidden extra_args
    for bad_cfg in [
        r#"{"host":"0.0.0.0"}"#,
        r#"{"port":80}"#,
        r#"{"selected_model":"../evil.gguf"}"#,
        r#"{"selected_model":"notes.txt"}"#,
        r#"{"extra_args":["--host","0.0.0.0"]}"#,
        r#"{"extra_args":["--model=/etc/passwd"]}"#,
        r#"{"extra_args":[";id"]}"#,
    ] {
        let r = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/local-llm/config")
                    .header(header::AUTHORIZATION, format!("Bearer {}", token))
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(bad_cfg))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(
            r.status(),
            StatusCode::BAD_REQUEST,
            "expected 400 for {bad_cfg}"
        );
    }

    // 4. Master DELETE rejects encoded traversal and non-.gguf
    for bad_del in [
        "/api/local-llm/models/%2e%2e%2fevil.gguf",
        "/api/local-llm/models/notes.txt",
    ] {
        let r = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("DELETE")
                    .uri(bad_del)
                    .header(header::AUTHORIZATION, format!("Bearer {}", token))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(
            r.status(),
            StatusCode::BAD_REQUEST,
            "expected 400 for DELETE {bad_del}"
        );
    }

    // 5. Master saves valid config with api_key -> key masked in status & synced to loopback fallback
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let free_port = listener.local_addr().unwrap().port();
    drop(listener);

    let r_save = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/local-llm/config")
                .header(header::AUTHORIZATION, format!("Bearer {}", token))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    serde_json::json!({
                        "models_dir": models_dir.display().to_string(),
                        "selected_model": "qwen.gguf",
                        "host": "127.0.0.1",
                        "port": free_port,
                        "api_key": "secret-llm-api-key",
                        "auto_sync_fallback": true,
                        "extra_args": ["--flash-attn", "--temp=0.6"]
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_save.status(), StatusCode::OK);
    let save_body = axum::body::to_bytes(r_save.into_body(), 1024 * 32)
        .await
        .unwrap();
    let save_text = std::str::from_utf8(&save_body).unwrap();
    assert!(!save_text.contains("secret-llm-api-key"), "api_key leaked!");
    assert!(save_text.contains("\"has_api_key\":true"));
    assert_eq!(
        state.cfg.read().await.local_fallback.endpoint_url,
        format!("http://127.0.0.1:{}/v1", free_port)
    );

    // 6. Status omits raw api_key and DELETE removes qwen.gguf cleanly
    let r_st = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/local-llm/status")
                .header(header::AUTHORIZATION, format!("Bearer {}", token))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let st_body = axum::body::to_bytes(r_st.into_body(), 1024 * 32)
        .await
        .unwrap();
    let st_text = std::str::from_utf8(&st_body).unwrap();
    assert!(!st_text.contains("secret-llm-api-key"));

    let r_del_ok = app
        .clone()
        .oneshot(
            Request::builder()
                .method("DELETE")
                .uri("/api/local-llm/models/qwen.gguf")
                .header(header::AUTHORIZATION, format!("Bearer {}", token))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_del_ok.status(), StatusCode::OK);
    assert!(!models_dir.join("qwen.gguf").exists());
    assert!(state.cfg.read().await.local_llm.selected_model.is_empty());

    let _ = std::fs::remove_dir_all(&tmp);
}

#[cfg(unix)]
#[tokio::test]
async fn m2_local_llm_http_start_probe_stop_lifecycle() {
    use std::os::unix::fs::PermissionsExt;

    let tmp = std::env::temp_dir().join(format!("mh_m2_llm_http_{}", uuid::Uuid::new_v4()));
    let models_dir = tmp.join("models");
    std::fs::create_dir_all(&models_dir).unwrap();
    std::fs::write(models_dir.join("tiny.gguf"), b"GGUF\x03\x00\x00\x00ok").unwrap();

    let mock_bin = tmp.join("mock-llama-server");
    let script = r#"#!/usr/bin/env python3
import json, os, signal, sys
from http.server import BaseHTTPRequestHandler, HTTPServer
args = sys.argv[1:]
host = args[args.index("--host") + 1]
port = int(args[args.index("--port") + 1])
model = os.path.basename(args[args.index("-m") + 1])
class H(BaseHTTPRequestHandler):
    def log_message(self, *a): pass
    def do_GET(self):
        body = json.dumps({"data": [{"id": model}]}).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)
signal.signal(signal.SIGTERM, lambda *_: sys.exit(0))
print("started mock", flush=True)
HTTPServer((host, port), H).serve_forever()
"#;
    std::fs::write(&mock_bin, script).unwrap();
    std::fs::set_permissions(&mock_bin, std::fs::Permissions::from_mode(0o755)).unwrap();

    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let free_port = listener.local_addr().unwrap().port();
    drop(listener);

    let mut cfg = AppConfig::default();
    cfg.local_llm.binary_path = mock_bin.display().to_string();
    cfg.local_llm.models_dir = models_dir.display().to_string();
    cfg.local_llm.selected_model = "tiny.gguf".into();
    cfg.local_llm.host = "127.0.0.1".into();
    cfg.local_llm.port = free_port;

    let token = "master_secret_token_m2_http";
    let state = WebState::new(
        cfg,
        tmp.join("minharness.toml"),
        token.into(),
        Arc::new(DummyDevice),
        TrajectoryStore::new(&tmp),
        SkillStore::new(tmp.join("skills")),
    );
    let app = router(state.clone());

    let r_start = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/local-llm/start")
                .header(header::AUTHORIZATION, format!("Bearer {}", token))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from("{}"))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_start.status(), StatusCode::OK);

    // Wait for mock HTTP endpoint to answer /models via /api/local-llm/probe
    let mut ok = false;
    for _ in 0..20 {
        let r_p = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/local-llm/probe")
                    .header(header::AUTHORIZATION, format!("Bearer {}", token))
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(r#"{"force":true}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        let bytes = axum::body::to_bytes(r_p.into_body(), 1024 * 16)
            .await
            .unwrap();
        let val: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        if val["health"]["healthy"] == true {
            assert_eq!(val["health"]["models"], serde_json::json!(["tiny.gguf"]));
            ok = true;
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    assert!(ok, "probe did not become healthy");

    // Master logs endpoint succeeds
    let r_logs = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/local-llm/logs?bytes=2048")
                .header(header::AUTHORIZATION, format!("Bearer {}", token))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_logs.status(), StatusCode::OK);

    // Stop cleanly
    let r_stop = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/local-llm/stop")
                .header(header::AUTHORIZATION, format!("Bearer {}", token))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_stop.status(), StatusCode::OK);
    let stop_bytes = axum::body::to_bytes(r_stop.into_body(), 1024 * 16)
        .await
        .unwrap();
    let stop_val: serde_json::Value = serde_json::from_slice(&stop_bytes).unwrap();
    assert_eq!(stop_val["stopped"], true);

    let _ = std::fs::remove_dir_all(&tmp);
}
