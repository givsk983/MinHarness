use super::crypto::{
    hex_encode, hmac_sha256, sha256, sign_webhook_payload, verify_webhook_signature,
};
use super::feishu::{
    decode_pbbp2_frame, encode_pbbp2_frame, parse_feishu_card_callback, parse_feishu_event_message,
    strip_feishu_mentions, FeishuAdapter, Pbbp2Frame, Pbbp2Header,
};
use super::matrix::{extract_matrix_sync_messages, MatrixAdapter};
use super::router::{
    authorize_inbound, cap_policy_mode, parse_inbound_command, route_inbound_callback,
    route_inbound_message, InboundCallback, InboundCommand, InboundMessage,
};
use super::telegram::{parse_tg_callback_data, TelegramAdapter};
use super::ws_client::{split_text_chunks, ChannelTransport, HttpReq, HttpResp, WsStream};
use super::{short_id, ApprovalPrompt, ChannelAdapter, ChannelConfig, ChannelKind, OutboundPhoto};
use crate::config::AppConfig;
use crate::web::{router, WebState};
use async_trait::async_trait;
use axum::{
    body::Body,
    extract::{Path, Query},
    http::{header, HeaderMap, Request, StatusCode},
    routing::{get, post, put},
    Json, Router,
};
use futures_util::{future::BoxFuture, SinkExt, StreamExt};
use mh_android::{DeviceBackend, DeviceInfo, GuiAction, ScreenSize, UiSnapshot};
use mh_core::{
    events::HarnessEvent, ApprovalOutcome, PendingApproval, SessionStatus, SkillStore,
    TrajectoryStore,
};
use mh_policy::{PolicyMode, RiskLevel};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::Arc;
use tokio::io::DuplexStream;
use tokio::sync::{mpsc, Mutex};
use tokio_tungstenite::{tungstenite::Message as TgWsMsg, WebSocketStream};
use tokio_util::sync::CancellationToken;
use tower::ServiceExt;

type WsServerFn =
    Arc<dyn Fn(WebSocketStream<DuplexStream>) -> BoxFuture<'static, ()> + Send + Sync>;

struct MockChannelTransport {
    router: Router,
    ws_handler: Option<WsServerFn>,
}

impl MockChannelTransport {
    fn http_only(router: Router) -> Arc<Self> {
        Arc::new(Self {
            router,
            ws_handler: None,
        })
    }

    fn with_ws(router: Router, ws_handler: WsServerFn) -> Arc<Self> {
        Arc::new(Self {
            router,
            ws_handler: Some(ws_handler),
        })
    }
}

#[async_trait]
impl ChannelTransport for MockChannelTransport {
    async fn http(&self, req: HttpReq) -> anyhow::Result<HttpResp> {
        let parsed = url::Url::parse(&req.url)?;
        let uri = match parsed.query() {
            Some(q) => format!("{}?{}", parsed.path(), q),
            None => parsed.path().to_string(),
        };
        let host_hdr = match (parsed.host_str(), parsed.port()) {
            (Some(h), Some(p)) => format!("{}:{}", h, p),
            (Some(h), None) => h.to_string(),
            _ => "mock.test".to_string(),
        };

        let mut builder = Request::builder()
            .method(req.method.as_str())
            .uri(&uri)
            .header(header::HOST, host_hdr);
        for (k, v) in req.headers {
            builder = builder.header(k.as_str(), v.as_str());
        }
        let http_req = builder.body(Body::from(req.body))?;
        let resp = self.router.clone().oneshot(http_req).await?;
        let status = resp.status().as_u16();
        let bytes = axum::body::to_bytes(resp.into_body(), usize::MAX).await?;
        Ok(HttpResp {
            status,
            body: bytes.to_vec(),
        })
    }

    async fn connect_ws(&self, url: &str) -> anyhow::Result<WebSocketStream<WsStream>> {
        let Some(ref handler) = self.ws_handler else {
            return Err(anyhow::anyhow!("no mock WS handler configured"));
        };
        let (client_io, server_io) = tokio::io::duplex(64 * 1024);
        let h = handler.clone();
        tokio::spawn(async move {
            if let Ok(ws) = tokio_tungstenite::accept_async(server_io).await {
                h(ws).await;
            }
        });
        let (ws_stream, _) =
            tokio_tungstenite::client_async(url, WsStream::Duplex(client_io)).await?;
        Ok(ws_stream)
    }
}

struct DummyDevice;

#[async_trait]
impl DeviceBackend for DummyDevice {
    async fn device_info(&self) -> anyhow::Result<DeviceInfo> {
        Ok(DeviceInfo {
            model: "Test".into(),
            android_version: "16".into(),
            sdk_int: 36,
            abi: "arm64-v8a".into(),
            screen: ScreenSize::default(),
            is_root_available: true,
            transport: "mock".into(),
            dex_bridge_active: false,
            active_display_id: 0,
        })
    }
    async fn list_packages(&self) -> anyhow::Result<Vec<String>> {
        Ok(vec![])
    }
    async fn observe(&self, _capture_screenshot: bool) -> anyhow::Result<UiSnapshot> {
        Ok(UiSnapshot::empty_unavailable("test"))
    }
    async fn execute_action(
        &self,
        _action: &GuiAction,
        _snap: &UiSnapshot,
    ) -> anyhow::Result<String> {
        Ok("ok".into())
    }
    async fn run_shell(&self, _cmd: &str, _as_root: bool) -> anyhow::Result<String> {
        Ok(String::new())
    }
}

fn make_test_state() -> (Arc<WebState>, std::path::PathBuf) {
    let tmp = std::env::temp_dir().join(format!("mh_ch_test_{}", uuid::Uuid::new_v4()));
    let state = WebState::new(
        AppConfig::default(),
        tmp.join("minharness.toml"),
        "tok_secret_123".to_string(),
        Arc::new(DummyDevice),
        TrajectoryStore::new(&tmp),
        SkillStore::new(tmp.join("skills")),
    );
    (state, tmp)
}

fn base_channel(id: &str, kind: ChannelKind) -> ChannelConfig {
    ChannelConfig {
        id: id.to_string(),
        kind,
        name: format!("test-{}", id),
        enabled: true,
        allowed_chat_ids: vec!["chat_1".to_string()],
        allowed_user_ids: vec!["user_1".to_string()],
        default_profile: String::new(),
        default_policy_mode: "safe_gui".to_string(),
        virtual_display: false,
        send_screenshots: true,
        proactive_reports: true,
        report_chat_ids: Vec::new(),
        telegram_bot_token: String::new(),
        telegram_api_base: String::new(),
        feishu_app_id: String::new(),
        feishu_app_secret: String::new(),
        feishu_api_base: String::new(),
        matrix_homeserver_url: String::new(),
        matrix_access_token: String::new(),
        matrix_user_id: String::new(),
        webhook_inbound_bearer_token: String::new(),
        webhook_hmac_secret: String::new(),
        webhook_outbound_url: String::new(),
        webhook_outbound_bearer_token: String::new(),
        webhook_allow_private_outbound: false,
    }
}

#[test]
fn sha256_and_hmac_vectors_and_signature_verification() {
    assert_eq!(
        hex_encode(&sha256(b"")),
        "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
    );
    assert_eq!(
        hex_encode(&sha256(b"abc")),
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
    // RFC 4231 Test Case 2
    assert_eq!(
        hex_encode(&hmac_sha256(b"Jefe", b"what do ya want for nothing?")),
        "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"
    );

    let secret = "whsec_test_key";
    let body = br#"{"chat_id":"c1","user_id":"u1","text":"hi"}"#;
    let now = 1_700_000_000i64;
    let sig = sign_webhook_payload(secret, body, Some(now));
    assert!(
        verify_webhook_signature(secret, body, Some("1700000000"), Some(&sig), now + 10).is_ok()
    );
    assert!(verify_webhook_signature(
        secret,
        b"tampered",
        Some("1700000000"),
        Some(&sig),
        now + 10
    )
    .is_err());
    assert!(
        verify_webhook_signature(secret, body, Some("1700000000"), Some(&sig), now + 500).is_err()
    );

    let raw_sig = sign_webhook_payload(secret, body, None);
    assert!(verify_webhook_signature(secret, body, None, Some(&raw_sig), now).is_ok());
    assert!(verify_webhook_signature(secret, body, None, None, now).is_err());
}

#[test]
fn allowlist_default_deny_and_command_parsing() {
    let mut cfg = base_channel("tg1", ChannelKind::Telegram);
    cfg.allowed_chat_ids.clear();
    cfg.allowed_user_ids.clear();
    assert!(authorize_inbound(&cfg, "chat_1", "user_1").is_err());

    cfg.allowed_chat_ids = vec!["*".to_string()];
    assert!(authorize_inbound(&cfg, "chat_1", "user_1").is_err());

    cfg.allowed_chat_ids = vec!["chat_1".to_string()];
    cfg.allowed_user_ids = vec!["user_1".to_string()];
    assert!(authorize_inbound(&cfg, "chat_1", "user_1").is_ok());
    assert!(authorize_inbound(&cfg, "chat_2", "user_1").is_err());
    assert!(authorize_inbound(&cfg, "chat_1", "user_2").is_err());

    assert_eq!(
        parse_inbound_command("/new"),
        InboundCommand::New { initial_task: None }
    );
    assert_eq!(
        parse_inbound_command("/new@minharness_bot 打开设置"),
        InboundCommand::New {
            initial_task: Some("打开设置".to_string())
        }
    );
    assert_eq!(
        parse_inbound_command("/stop"),
        InboundCommand::Stop { all: false }
    );
    assert_eq!(
        parse_inbound_command("/stop all"),
        InboundCommand::Stop { all: true }
    );
    assert_eq!(
        parse_inbound_command("/status@mybot"),
        InboundCommand::Status
    );
    assert_eq!(
        parse_inbound_command("/approve req-42 always looks fine"),
        InboundCommand::Approve {
            request_id: Some("req-42".to_string()),
            allow_session_scope: true,
            note: Some("looks fine".to_string()),
        }
    );
    assert_eq!(
        parse_inbound_command("/approve always"),
        InboundCommand::Approve {
            request_id: None,
            allow_session_scope: true,
            note: None,
        }
    );
    assert_eq!(
        parse_inbound_command("/reject req-7 unsafe"),
        InboundCommand::Reject {
            request_id: Some("req-7".to_string()),
            note: Some("unsafe".to_string()),
        }
    );
    assert_eq!(
        parse_inbound_command("请帮我查看电池温度"),
        InboundCommand::Prompt("请帮我查看电池温度".to_string())
    );

    assert_eq!(
        cap_policy_mode("full_auto", PolicyMode::SafeGui),
        PolicyMode::SafeGui
    );
    assert_eq!(
        cap_policy_mode("observe_only", PolicyMode::SafeGui),
        PolicyMode::ObserveOnly
    );
}

#[tokio::test]
async fn m1_virtual_start_scheduled_failure_is_recorded() {
    let (state, tmp) = make_test_state();
    for provider in &mut state.cfg.write().await.providers {
        provider.base_url = "mock://unused".into();
    }
    let mut events = state.events_tx.subscribe();
    let input = serde_json::from_value(json!({
        "name": "virtual test", "prompt": "后台检查", "display_target": "virtual",
        "trigger_type": "notification", "event_rule_json": r#"{"packages":["com.test"]}"#
    }))
    .unwrap();
    let job = state.scheduler.upsert_job(input).await.unwrap();
    let event = serde_json::from_value(json!({
        "kind": "notification", "package": "com.test", "text": "test"
    }))
    .unwrap();
    let report = crate::scheduler_runner::handle_sentinel_event(&state, event)
        .await
        .unwrap();
    assert_eq!(report.matched_job_ids, vec![job.id.clone()]);
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            if let HarnessEvent::JobUpdated { job_id, status, .. } =
                events.recv().await.unwrap().event
            {
                assert_eq!(job_id, job.id);
                assert_eq!(status, "failed");
                break;
            }
        }
    })
    .await
    .unwrap();
    let runs = state.scheduler.list_runs(Some(&job.id), 5).await.unwrap();
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].status, "failed");
    assert!(runs[0].finished_at.is_some());
    assert_eq!(runs[0].tokens_used, 0);
    let meta = state
        .store
        .read_meta(runs[0].session_id.as_deref().unwrap())
        .await
        .unwrap();
    assert_eq!(meta.status, SessionStatus::Failed);
    assert!(meta.summary.contains("虚拟屏"));
    assert_eq!(runs[0].error.as_ref(), Some(&meta.summary));
    assert_eq!(state.running_tasks_count().await, 0);
    let _ = std::fs::remove_dir_all(tmp);
}

#[tokio::test]
async fn m1_virtual_start_webhook_receives_failure() {
    let (state, tmp) = make_test_state();
    for provider in &mut state.cfg.write().await.providers {
        provider.base_url = "mock://unused".into();
    }
    let (tx, mut replies) = mpsc::unbounded_channel();
    let hook = Router::new().route(
        "/hook",
        post(move |Json(body): Json<Value>| async move {
            tx.send(body).unwrap();
            StatusCode::OK
        }),
    );
    state
        .channels
        .set_transport(MockChannelTransport::http_only(hook))
        .await;
    let cancel = CancellationToken::new();
    state
        .channels
        .start_all(state.clone(), cancel.clone())
        .await;
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        while state.events_tx.receiver_count() == 0 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    let mut cfg = base_channel("test_hook", ChannelKind::Webhook);
    cfg.virtual_display = true;
    cfg.webhook_inbound_bearer_token = "mock_inbound".into();
    cfg.webhook_outbound_url = "http://mock.test/hook".into();
    cfg.webhook_allow_private_outbound = true;
    state
        .channels
        .upsert_channel(state.clone(), cfg)
        .await
        .unwrap();
    let result = route_inbound_message(
        &state,
        InboundMessage {
            channel_id: "test_hook".into(),
            chat_id: "chat_1".into(),
            user_id: "user_1".into(),
            text: "后台检查".into(),
            message_id: None,
        },
    )
    .await;
    assert!(result.ok, "{:?}", result.reply_text);
    let sid = result.session_id.unwrap();
    let reply = tokio::time::timeout(std::time::Duration::from_secs(5), replies.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(reply["chat_id"], "chat_1");
    let text = reply["text"].as_str().unwrap();
    assert!(
        text.contains("任务结束 [Failed]") && text.contains("虚拟屏"),
        "{text}"
    );
    assert!(!state
        .channels
        .session_routes
        .read()
        .await
        .contains_key(&sid));
    cancel.cancel();
    let _ = std::fs::remove_dir_all(tmp);
}

#[tokio::test]
async fn storage_m3_remote_binding_resume_and_corruption() {
    let (state, tmp) = make_test_state();
    for provider in &mut state.cfg.write().await.providers {
        provider.base_url = "mock://unused".into();
    }
    let mut cfg = base_channel("storage", ChannelKind::Webhook);
    cfg.virtual_display = true;
    cfg.webhook_inbound_bearer_token = "mock_inbound".into();
    state
        .channels
        .upsert_channel(state.clone(), cfg)
        .await
        .unwrap();
    let send = || {
        route_inbound_message(
            &state,
            InboundMessage {
                channel_id: "storage".into(),
                chat_id: "chat_1".into(),
                user_id: "user_1".into(),
                text: "hello".into(),
                message_id: None,
            },
        )
    };
    let mut sid = None;
    for turn in 1..=2 {
        let result = send().await;
        assert!(result.ok, "{:?}", result.reply_text);
        let id = result.session_id.unwrap();
        assert_eq!(&id, sid.get_or_insert(id.clone()));
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            while state.is_session_running(&id).await {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        assert_eq!(state.store.read_meta(&id).await.unwrap().turns, turn);
    }
    let path = state.store.session_dir(&sid.unwrap()).join("meta.json");
    std::fs::write(&path, b"{").unwrap();
    let result = send().await;
    assert!(!result.ok);
    assert_eq!(std::fs::read(path).unwrap(), b"{");
    let _ = std::fs::remove_dir_all(tmp);
}

#[tokio::test]
async fn router_steers_running_task_and_resolves_approvals() {
    let (state, tmp) = make_test_state();
    let (notify, mut notices) = mpsc::unbounded_channel();
    let mock = Router::new()
        .route(
            "/bot12345:abc/getUpdates",
            post(|| async {
                tokio::time::sleep(std::time::Duration::from_secs(30)).await;
                Json(json!({"ok": true, "result": []}))
            }),
        )
        .route(
            "/bot12345:abc/sendMessage",
            post(move |Json(body): Json<Value>| {
                let notify = notify.clone();
                async move {
                    let _ = notify.send(body);
                    Json(json!({"ok": true, "result": {}}))
                }
            }),
        );
    state
        .channels
        .set_transport(MockChannelTransport::http_only(mock))
        .await;
    let mut cfg = base_channel("tg_main", ChannelKind::Telegram);
    cfg.telegram_bot_token = "12345:abc".to_string();
    cfg.telegram_api_base = "http://mock.test".to_string();
    state
        .channels
        .upsert_channel(state.clone(), cfg)
        .await
        .unwrap();

    let sid = "sess_active_1".to_string();
    let (steer_tx, mut steer_rx) = mpsc::unbounded_channel();
    let cancel = CancellationToken::new();
    state
        .insert_test_active_task(&sid, "open settings", cancel.clone(), steer_tx)
        .await;
    state
        .channels
        .set_binding("tg_main", "chat_1", &sid)
        .await
        .unwrap();

    let denied = route_inbound_message(
        &state,
        InboundMessage {
            channel_id: "tg_main".to_string(),
            chat_id: "chat_1".to_string(),
            user_id: "intruder".to_string(),
            text: "steal".to_string(),
            message_id: None,
        },
    )
    .await;
    assert!(!denied.authorized);

    let steered = route_inbound_message(
        &state,
        InboundMessage {
            channel_id: "tg_main".to_string(),
            chat_id: "chat_1".to_string(),
            user_id: "user_1".to_string(),
            text: "顺便打开蓝牙".to_string(),
            message_id: None,
        },
    )
    .await;
    assert!(steered.ok && steered.authorized && steered.steered);
    assert_eq!(steered.steer_status, Some("queued"));
    let receipt = steered.steer_id.as_deref().unwrap();
    assert!(steered.reply_text.as_deref().unwrap().contains("已排队"));
    assert_eq!(
        steer_rx
            .recv()
            .await
            .as_ref()
            .map(|input| input.text.as_str()),
        Some("顺便打开蓝牙")
    );
    let notice = tokio::time::timeout(std::time::Duration::from_secs(2), notices.recv())
        .await
        .unwrap()
        .unwrap();
    let notice_text = notice["text"].as_str().unwrap();
    assert!(notice_text.contains(short_id(receipt)));
    assert!(notice_text.contains("未送达"));

    let st_res = route_inbound_message(
        &state,
        InboundMessage {
            channel_id: "tg_main".to_string(),
            chat_id: "chat_1".to_string(),
            user_id: "user_1".to_string(),
            text: "/status".to_string(),
            message_id: None,
        },
    )
    .await;
    assert!(st_res.ok);
    assert!(st_res.reply_text.unwrap_or_default().contains("运行中"));

    let appr = state.approvals.clone();
    let c_clone = cancel.clone();
    let waiter = tokio::spawn(async move {
        appr.request(
            PendingApproval {
                request_id: "req_abc".to_string(),
                session_id: "sess_active_1".to_string(),
                step: 3,
                kind: "policy".to_string(),
                action: GuiAction::Tap {
                    element_id: Some(1),
                    x: None,
                    y: None,
                },
                reason: "confirm action".to_string(),
                risk: Some(RiskLevel::Medium),
                options: Vec::new(),
                scope_key: Some("shell_readonly:nas".to_string()),
            },
            &c_clone,
        )
        .await
    });
    tokio::task::yield_now().await;

    let app_res = route_inbound_message(
        &state,
        InboundMessage {
            channel_id: "tg_main".to_string(),
            chat_id: "chat_1".to_string(),
            user_id: "user_1".to_string(),
            text: "/approve always".to_string(),
            message_id: None,
        },
    )
    .await;
    assert!(app_res.ok);
    let outcome: ApprovalOutcome = waiter.await.unwrap().unwrap();
    assert!(outcome.approved);
    assert!(outcome.allow_session_scope);

    let stop_res = route_inbound_message(
        &state,
        InboundMessage {
            channel_id: "tg_main".to_string(),
            chat_id: "chat_1".to_string(),
            user_id: "user_1".to_string(),
            text: "/stop".to_string(),
            message_id: None,
        },
    )
    .await;
    assert!(stop_res.ok);
    assert!(cancel.is_cancelled());

    let new_res = route_inbound_message(
        &state,
        InboundMessage {
            channel_id: "tg_main".to_string(),
            chat_id: "chat_1".to_string(),
            user_id: "user_1".to_string(),
            text: "/new".to_string(),
            message_id: None,
        },
    )
    .await;
    assert!(new_res.ok);
    assert!(state
        .channels
        .get_binding("tg_main", "chat_1")
        .await
        .is_none());

    state.channels.stop_channel("tg_main").await.unwrap();
    let _ = tokio::fs::remove_dir_all(&tmp).await;
}

#[tokio::test]
async fn telegram_adapter_chunking_mock_api_and_callback() {
    let long_cjk = "测试文本\n".repeat(1200);
    let chunks = split_text_chunks(&long_cjk, 4000);
    assert!(chunks.len() >= 2);
    assert!(chunks.iter().all(|c| c.chars().count() <= 4000));
    assert_eq!(chunks.concat(), long_cjk);

    assert_eq!(
        parse_tg_callback_data("mh:a:req_1"),
        Some((true, false, "req_1".to_string()))
    );
    assert_eq!(
        parse_tg_callback_data("mh:s:req_2"),
        Some((true, true, "req_2".to_string()))
    );
    assert_eq!(
        parse_tg_callback_data("mh:r:req_3"),
        Some((false, false, "req_3".to_string()))
    );

    let captured: Arc<Mutex<Vec<(String, String)>>> = Arc::new(Mutex::new(Vec::new()));
    let cap_ref = captured.clone();
    let poll_calls = Arc::new(Mutex::new(0usize));
    let poll_ref = poll_calls.clone();

    let mock_app = Router::new()
        .route(
            "/bot123:tok/getMe",
            get(|| async {
                Json(json!({ "ok": true, "result": { "id": 1, "is_bot": true, "first_name": "MH", "username": "mh_test_bot" } }))
            }),
        )
        .route(
            "/bot123:tok/getUpdates",
            post({
                let pc = poll_ref.clone();
                move || {
                    let pc = pc.clone();
                    async move {
                        let mut g = pc.lock().await;
                        *g += 1;
                        if *g == 1 {
                            Json(json!({
                                "ok": true,
                                "result": [
                                    {
                                        "update_id": 500,
                                        "message": {
                                            "message_id": 1,
                                            "from": { "id": 99, "is_bot": true },
                                            "chat": { "id": 100 },
                                            "text": "ignore bot"
                                        }
                                    },
                                    {
                                        "update_id": 501,
                                        "message": {
                                            "message_id": 2,
                                            "from": { "id": 777, "is_bot": false },
                                            "chat": { "id": 100 },
                                            "text": "/status"
                                        }
                                    }
                                ]
                            }))
                        } else {
                            tokio::time::sleep(std::time::Duration::from_millis(30)).await;
                            Json(json!({ "ok": true, "result": [] }))
                        }
                    }
                }
            }),
        )
        .route(
            "/bot123:tok/sendMessage",
            post({
                let cap = cap_ref.clone();
                move |Json(v): Json<Value>| {
                    let cap = cap.clone();
                    async move {
                        cap.lock()
                            .await
                            .push(("sendMessage".to_string(), v.to_string()));
                        Json(json!({ "ok": true, "result": { "message_id": 10 } }))
                    }
                }
            }),
        )
        .route(
            "/bot123:tok/sendPhoto",
            post({
                let cap = cap_ref.clone();
                move |body: axum::body::Bytes| {
                    let cap = cap.clone();
                    async move {
                        let s = String::from_utf8_lossy(&body).into_owned();
                        cap.lock().await.push(("sendPhoto".to_string(), s));
                        Json(json!({ "ok": true, "result": { "message_id": 11 } }))
                    }
                }
            }),
        )
        .route(
            "/bot123:tok/answerCallbackQuery",
            post(|| async { Json(json!({ "ok": true, "result": true })) }),
        );

    let transport = MockChannelTransport::http_only(mock_app);
    let mut cfg = base_channel("tg_mock", ChannelKind::Telegram);
    cfg.allowed_chat_ids = vec!["100".to_string()];
    cfg.allowed_user_ids = vec!["777".to_string()];
    cfg.telegram_bot_token = "123:tok".to_string();
    cfg.telegram_api_base = "http://mock.test".to_string();

    let adapter = TelegramAdapter::new(cfg.clone(), transport.clone());
    let rep = adapter.test_connection().await;
    assert!(rep.ok, "telegram test_connection failed: {:?}", rep);
    assert!(rep.summary.contains("mh_test_bot"));

    adapter
        .send_approval(
            "100",
            &ApprovalPrompt {
                request_id: "r99".to_string(),
                step: 2,
                kind: "policy".to_string(),
                reason: "run shell".to_string(),
                risk: Some("High".to_string()),
                options: vec![],
                scope_key: Some("k".to_string()),
            },
        )
        .await
        .unwrap();

    adapter
        .send_photo(
            "100",
            OutboundPhoto {
                bytes: vec![0x89, 0x50, 0x4E, 0x47],
                filename: "snap.png".to_string(),
                mime: "image/png".to_string(),
                caption: Some("step 2".to_string()),
            },
        )
        .await
        .unwrap();

    {
        let log = captured.lock().await;
        assert_eq!(log.len(), 2);
        assert_eq!(log[0].0, "sendMessage");
        assert!(log[0].1.contains("mh:a:r99"));
        assert!(log[0].1.contains("mh:s:r99"));
        assert_eq!(log[1].0, "sendPhoto");
        assert!(log[1].1.contains("name=\"photo\"; filename=\"snap.png\""));
    }

    // Verify getUpdates loop ignores bot update 500, routes update 501 (/status), and saves cursor 502
    let (state, tmp) = make_test_state();
    state.channels.set_transport(transport).await;
    state
        .channels
        .upsert_channel(state.clone(), cfg)
        .await
        .unwrap();
    for _ in 0..40 {
        if captured.lock().await.len() >= 3 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    state.channels.stop_channel("tg_mock").await.unwrap();
    assert_eq!(
        state
            .channels
            .poll_cursor("tg_mock", ChannelKind::Telegram)
            .await
            .unwrap()
            .as_deref(),
        Some("502")
    );
    assert!(captured
        .lock()
        .await
        .iter()
        .any(|(m, b)| m == "sendMessage" && b.contains("MinHarness 状态")));
    let _ = tokio::fs::remove_dir_all(&tmp).await;
}

#[tokio::test]
async fn feishu_pbbp2_ws_ack_and_card_approval_roundtrip() {
    let f = Pbbp2Frame {
        seq_id: 42,
        log_id: 99,
        service: 77,
        method: 1,
        headers: vec![
            Pbbp2Header {
                key: "type".to_string(),
                value: "event".to_string(),
            },
            Pbbp2Header {
                key: "message_id".to_string(),
                value: "m1".to_string(),
            },
        ],
        payload_encoding: "json".to_string(),
        payload_type: "event".to_string(),
        payload: br#"{"ok":true}"#.to_vec(),
        log_id_new: "log-new-42".to_string(),
    };
    let decoded = decode_pbbp2_frame(&encode_pbbp2_frame(&f)).unwrap();
    assert_eq!(decoded, f);
    assert_eq!(strip_feishu_mentions("@_user_1 查询状态"), "查询状态");

    let (state, tmp) = make_test_state();
    let acks: Arc<Mutex<Vec<Pbbp2Frame>>> = Arc::new(Mutex::new(Vec::new()));
    let sent_cards: Arc<Mutex<Vec<Value>>> = Arc::new(Mutex::new(Vec::new()));
    let (ws_done_tx, mut ws_done_rx) = mpsc::unbounded_channel::<()>();

    let acks_clone = acks.clone();
    let cards_clone = sent_cards.clone();

    let mock_http = Router::new()
        .route(
            "/open-apis/auth/v3/tenant_access_token/internal",
            post(|| async {
                Json(json!({ "code": 0, "tenant_access_token": "t-mock-token", "expire": 7200 }))
            }),
        )
        .route(
            "/open-apis/im/v1/messages",
            post({
                let cards = cards_clone.clone();
                move |Json(v): Json<Value>| {
                    let cards = cards.clone();
                    async move {
                        cards.lock().await.push(v);
                        Json(json!({ "code": 0, "data": { "message_id": "om_1" } }))
                    }
                }
            }),
        )
        .route(
            "/callback/ws/endpoint",
            post(|| async {
                Json(json!({
                    "code": 0,
                    "data": {
                        "URL": "ws://mock.test/ws?service_id=77",
                        "ClientConfig": { "PingInterval": 120 }
                    }
                }))
            }),
        );

    let ws_handler: WsServerFn = Arc::new(move |socket| {
        let acks = acks_clone.clone();
        let done_tx = ws_done_tx.clone();
        Box::pin(async move {
            let (mut w, mut r) = socket.split();
            let ev_payload = serde_json::to_vec(&json!({
                "schema": "2.0",
                "header": { "event_id": "ev_1", "event_type": "im.message.receive_v1" },
                "event": {
                    "sender": { "sender_type": "user", "sender_id": { "open_id": "ou_1" } },
                    "message": {
                        "message_id": "msg_1",
                        "chat_id": "oc_1",
                        "message_type": "text",
                        "content": "{\"text\":\"@_user_1 /status\"}"
                    }
                }
            }))
            .unwrap();
            let ev_frame = Pbbp2Frame {
                seq_id: 101,
                log_id: 202,
                service: 77,
                method: 1,
                headers: vec![
                    Pbbp2Header {
                        key: "type".into(),
                        value: "event".into(),
                    },
                    Pbbp2Header {
                        key: "message_id".into(),
                        value: "msg_1".into(),
                    },
                ],
                payload: ev_payload,
                ..Default::default()
            };
            let _ = w.send(TgWsMsg::Binary(encode_pbbp2_frame(&ev_frame))).await;

            let card_payload = serde_json::to_vec(&json!({
                "header": { "event_id": "ev_2" },
                "token": "cb_tok_1",
                "event": {
                    "operator": { "open_id": "ou_1" },
                    "context": { "open_chat_id": "oc_1" },
                    "action": { "value": { "mh_action": "approve", "request_id": "fs_req_1" } }
                }
            }))
            .unwrap();
            let card_frame = Pbbp2Frame {
                seq_id: 102,
                log_id: 203,
                service: 77,
                method: 1,
                headers: vec![
                    Pbbp2Header {
                        key: "type".into(),
                        value: "card".into(),
                    },
                    Pbbp2Header {
                        key: "message_id".into(),
                        value: "card_1".into(),
                    },
                ],
                payload: card_payload,
                ..Default::default()
            };
            let _ = w
                .send(TgWsMsg::Binary(encode_pbbp2_frame(&card_frame)))
                .await;

            while let Some(Ok(msg)) = r.next().await {
                if let TgWsMsg::Binary(b) = msg {
                    if let Ok(fr) = decode_pbbp2_frame(&b) {
                        if fr.method == 1 {
                            acks.lock().await.push(fr);
                            if acks.lock().await.len() >= 2 {
                                let _ = done_tx.send(());
                                break;
                            }
                        }
                    }
                }
            }
            tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        })
    });

    assert!(parse_feishu_event_message(
        "fs_1",
        &json!({
            "header": {"event_id": "e", "event_type": "im.message.receive_v1"},
            "event": {
                "sender": {"sender_type": "user", "sender_id": {"open_id": "ou_1"}},
                "message": {"message_id": "m", "chat_id": "oc_1", "message_type": "text", "content": "{\"text\":\"hi\"}"}
            }
        })
    )
    .is_some());
    assert!(parse_feishu_card_callback(
        "fs_1",
        &json!({
            "event": {
                "operator": {"open_id": "ou_1"},
                "context": {"open_chat_id": "oc_1"},
                "action": {"value": {"mh_action": "reject", "request_id": "r1"}}
            }
        })
    )
    .is_some());

    let transport = MockChannelTransport::with_ws(mock_http, ws_handler);
    state.channels.set_transport(transport.clone()).await;

    let mut cfg = base_channel("fs_1", ChannelKind::Feishu);
    cfg.allowed_chat_ids = vec!["oc_1".to_string()];
    cfg.allowed_user_ids = vec!["ou_1".to_string()];
    cfg.feishu_app_id = "cli_mock".to_string();
    cfg.feishu_app_secret = "sec_mock".to_string();
    cfg.feishu_api_base = "http://mock.test".to_string();

    let appr = state.approvals.clone();
    let c_appr = CancellationToken::new();
    let waiter = tokio::spawn(async move {
        appr.request(
            PendingApproval {
                request_id: "fs_req_1".to_string(),
                session_id: "s1".to_string(),
                step: 1,
                kind: "policy".to_string(),
                action: GuiAction::Tap {
                    element_id: Some(1),
                    x: None,
                    y: None,
                },
                reason: "ok".to_string(),
                risk: None,
                options: vec![],
                scope_key: None,
            },
            &c_appr,
        )
        .await
    });

    state
        .channels
        .upsert_channel(state.clone(), cfg.clone())
        .await
        .unwrap();
    let rep = FeishuAdapter::new(cfg, transport).test_connection().await;
    assert!(rep.ok, "feishu test_connection failed: {:?}", rep);

    tokio::time::timeout(std::time::Duration::from_secs(5), ws_done_rx.recv())
        .await
        .expect("timed out waiting for Feishu WS ACKs");
    let outcome = tokio::time::timeout(std::time::Duration::from_secs(5), waiter)
        .await
        .expect("timed out waiting for Feishu card approval resolution")
        .unwrap()
        .unwrap();
    assert!(outcome.approved);

    let ack_list = acks.lock().await;
    assert_eq!(ack_list.len(), 2);
    assert!(ack_list[0].header("biz_rt").is_some());
    assert_eq!(ack_list[0].payload, br#"{"code":200}"#);

    for _ in 0..40 {
        if sent_cards.lock().await.len() >= 2 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    assert!(sent_cards.lock().await.len() >= 2);

    state.channels.stop_channel("fs_1").await.unwrap();
    let _ = tokio::fs::remove_dir_all(&tmp).await;
}

#[tokio::test]
async fn matrix_adapter_sync_bootstrap_and_outbound() {
    let sync_sample = json!({
        "next_batch": "s2",
        "rooms": {
            "join": {
                "!room1:example.org": {
                    "timeline": {
                        "events": [
                            { "type": "m.room.message", "sender": "@bot:example.org", "event_id": "$e0", "content": { "msgtype": "m.text", "body": "ignore self" } },
                            { "type": "m.room.message", "sender": "@alice:example.org", "event_id": "$e1", "content": { "msgtype": "m.text", "body": "/status" } }
                        ]
                    }
                }
            }
        }
    });
    let extracted = extract_matrix_sync_messages("mx1", "@bot:example.org", &sync_sample);
    assert_eq!(extracted.len(), 1);
    assert_eq!(extracted[0].chat_id, "!room1:example.org");
    assert_eq!(extracted[0].user_id, "@alice:example.org");
    assert_eq!(extracted[0].text, "/status");

    let calls: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let sync_calls: Arc<Mutex<Vec<Option<String>>>> = Arc::new(Mutex::new(Vec::new()));

    let mock_mx = Router::new()
        .route(
            "/_matrix/client/v3/account/whoami",
            get(|| async { Json(json!({ "user_id": "@bot:example.org" })) }),
        )
        .route(
            "/_matrix/client/v3/sync",
            get({
                let sc = sync_calls.clone();
                move |Query(q): Query<HashMap<String, String>>| {
                    let sc = sc.clone();
                    async move {
                        let since = q.get("since").cloned();
                        sc.lock().await.push(since.clone());
                        if since.is_none() {
                            Json(json!({
                                "next_batch": "b1",
                                "rooms": { "join": { "!r:org": { "timeline": { "events": [
                                    { "type": "m.room.message", "sender": "@u:org", "event_id": "$old", "content": { "msgtype": "m.text", "body": "old history" } }
                                ]}}}}
                            }))
                        } else {
                            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
                            Json(json!({
                                "next_batch": "b2",
                                "rooms": { "join": { "!r:org": { "timeline": { "events": [
                                    { "type": "m.room.message", "sender": "@u:org", "event_id": "$new", "content": { "msgtype": "m.text", "body": "/status" } }
                                ]}}}}
                            }))
                        }
                    }
                }
            }),
        )
        .route(
            "/_matrix/client/v3/rooms/:room/send/m.room.message/:txn",
            put({
                let c = calls.clone();
                move |Path((room, _txn)): Path<(String, String)>, Json(v): Json<Value>| {
                    let c = c.clone();
                    async move {
                        c.lock().await.push(format!("send:{}:{}", room, v));
                        Json(json!({ "event_id": "$sent1" }))
                    }
                }
            }),
        )
        .route(
            "/_matrix/client/v3/rooms/:room/receipt/m.read/:ev",
            post({
                let c = calls.clone();
                move |Path((room, ev)): Path<(String, String)>| {
                    let c = c.clone();
                    async move {
                        c.lock().await.push(format!("receipt:{}:{}", room, ev));
                        Json(json!({}))
                    }
                }
            }),
        )
        .route(
            "/_matrix/media/v3/upload",
            post(|| async { Json(json!({ "content_uri": "mxc://example.org/img1" })) }),
        );

    let transport = MockChannelTransport::http_only(mock_mx);
    let (state, tmp) = make_test_state();
    state.channels.set_transport(transport.clone()).await;

    let mut cfg = base_channel("mx_1", ChannelKind::Matrix);
    cfg.allowed_chat_ids = vec!["!r:org".to_string()];
    cfg.allowed_user_ids = vec!["@u:org".to_string()];
    cfg.matrix_homeserver_url = "http://mock.test".to_string();
    cfg.matrix_access_token = "syt_mock".to_string();

    let adapter = MatrixAdapter::new(cfg.clone(), transport);
    let mx_rep = adapter.test_connection().await;
    assert!(mx_rep.ok, "matrix test_connection failed: {:?}", mx_rep);

    adapter
        .send_photo(
            "!r:org",
            OutboundPhoto {
                bytes: vec![1, 2, 3],
                filename: "a.png".to_string(),
                mime: "image/png".to_string(),
                caption: Some("hi <tag>".to_string()),
            },
        )
        .await
        .unwrap();
    assert!(calls
        .lock()
        .await
        .iter()
        .any(|s| s.contains("mxc://example.org/img1")));
    assert!(calls
        .lock()
        .await
        .iter()
        .any(|s| s.contains("hi &lt;tag&gt;")));

    calls.lock().await.clear();
    state
        .channels
        .upsert_channel(state.clone(), cfg)
        .await
        .unwrap();
    for _ in 0..40 {
        if sync_calls
            .lock()
            .await
            .iter()
            .filter(|s| s.as_deref() == Some("b2"))
            .count()
            >= 2
        {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(30)).await;
    }
    state.channels.stop_channel("mx_1").await.unwrap();

    let sc = sync_calls.lock().await;
    assert!(sc.iter().any(|s| s.is_none()));
    assert!(sc.iter().any(|s| s.as_deref() == Some("b1")));
    assert!(sc.iter().filter(|s| s.as_deref() == Some("b2")).count() >= 2);
    let calls = calls.lock().await;
    assert_eq!(
        calls
            .iter()
            .filter(|s| s.contains("receipt:!r:org:$new"))
            .count(),
        1
    );
    assert!(calls.iter().all(|s| !s.contains("$old")));

    let _ = tokio::fs::remove_dir_all(&tmp).await;
}

#[tokio::test]
async fn webhook_http_routes_event_bridge_and_proactive_reports() {
    let outbound_events: Arc<Mutex<Vec<(String, String, String)>>> =
        Arc::new(Mutex::new(Vec::new()));
    let ob_ref = outbound_events.clone();
    let mock_hook_target = Router::new().route(
        "/hook",
        post(move |headers: HeaderMap, body: axum::body::Bytes| {
            let ob = ob_ref.clone();
            async move {
                let sig = headers
                    .get("x-minharness-signature")
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or("")
                    .to_string();
                let ts = headers
                    .get("x-minharness-timestamp")
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or("")
                    .to_string();
                ob.lock()
                    .await
                    .push((ts, sig, String::from_utf8_lossy(&body).into_owned()));
                StatusCode::OK
            }
        }),
    );

    let (state, tmp) = make_test_state();
    state
        .channels
        .set_transport(MockChannelTransport::http_only(mock_hook_target))
        .await;
    let app = router(state.clone());

    // 1. Unauthenticated /api/channels -> 401
    let r_unauth = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/channels")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_unauth.status(), StatusCode::UNAUTHORIZED);

    // 2. Save channel with wildcard '*' rejected -> 400
    let r_wild = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/channels")
                .header(header::AUTHORIZATION, "Bearer tok_secret_123")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "id": "wb_main",
                        "kind": "webhook",
                        "allowed_chat_ids": ["*"],
                        "webhook_hmac_secret": "sec123456"
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_wild.status(), StatusCode::BAD_REQUEST);

    // 3. Save valid webhook channel
    let r_save = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/channels")
                .header(header::AUTHORIZATION, "Bearer tok_secret_123")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "id": "wb_main",
                        "kind": "webhook",
                        "name": "Webhook Bridge",
                        "allowed_chat_ids": ["c_main"],
                        "allowed_user_ids": ["u_owner"],
                        "webhook_inbound_bearer_token": "in_bearer_999",
                        "webhook_hmac_secret": "hmac_sec_999",
                        "webhook_outbound_url": "http://mock.test/hook",
                        "webhook_allow_private_outbound": true
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_save.status(), StatusCode::OK);
    let save_body: Value = serde_json::from_slice(
        &axum::body::to_bytes(r_save.into_body(), usize::MAX)
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(save_body["channel"]["has_webhook_hmac_secret"], true);
    assert_eq!(
        save_body["channel"]["webhook_hmac_secret_preview"],
        "hma***999"
    );

    // 4. Re-saving without secrets preserves stored secrets
    let r_resave = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/channels")
                .header(header::AUTHORIZATION, "Bearer tok_secret_123")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "id": "wb_main",
                        "kind": "webhook",
                        "name": "Webhook Bridge v2",
                        "allowed_chat_ids": ["c_main"],
                        "allowed_user_ids": ["u_owner"],
                        "webhook_outbound_url": "http://mock.test/hook",
                        "webhook_allow_private_outbound": true
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_resave.status(), StatusCode::OK);
    let raw_saved = state.channels.get_channel_raw("wb_main").await.unwrap();
    assert_eq!(raw_saved.webhook_hmac_secret, "hmac_sec_999");
    assert_eq!(raw_saved.webhook_inbound_bearer_token, "in_bearer_999");

    // 5. Webhook inbound auth enforcement & steering
    let sid = "wb_sess_1".to_string();
    let (steer_tx, mut steer_rx) = mpsc::unbounded_channel();
    state
        .insert_test_active_task(&sid, "check logs", CancellationToken::new(), steer_tx)
        .await;
    state
        .channels
        .set_binding("wb_main", "c_main", &sid)
        .await
        .unwrap();

    let payload = br#"{"chat_id":"c_main","user_id":"u_owner","text":"only check errors"}"#;
    let now = chrono::Utc::now().timestamp();
    let sig = sign_webhook_payload("hmac_sec_999", payload, Some(now));

    let r_bad = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/channels/webhook/wb_main/inbound")
                .body(Body::from(payload.as_slice()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_bad.status(), StatusCode::UNAUTHORIZED);

    let r_ok = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/channels/webhook/inbound")
                .header(header::AUTHORIZATION, "Bearer in_bearer_999")
                .header("x-minharness-timestamp", now.to_string())
                .header("x-minharness-signature", sig)
                .body(Body::from(payload.as_slice()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_ok.status(), StatusCode::OK);
    let body = axum::body::to_bytes(r_ok.into_body(), 4096).await.unwrap();
    let response: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(response["steered"], true);
    assert_eq!(response["steer_status"], "queued");
    assert!(response["steer_id"].is_string());
    assert_eq!(
        steer_rx
            .recv()
            .await
            .as_ref()
            .map(|input| input.text.as_str()),
        Some("only check errors")
    );

    // Valid auth + HMAC but unauthorized user_id -> 403 Forbidden
    let bad_user_payload = br#"{"chat_id":"c_main","user_id":"intruder","text":"hi"}"#;
    let bad_user_sig = sign_webhook_payload("hmac_sec_999", bad_user_payload, Some(now));
    let r_unauth_user = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/channels/webhook/wb_main/inbound")
                .header(header::AUTHORIZATION, "Bearer in_bearer_999")
                .header("x-minharness-timestamp", now.to_string())
                .header("x-minharness-signature", bad_user_sig)
                .body(Body::from(bad_user_payload.as_slice()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_unauth_user.status(), StatusCode::FORBIDDEN);

    // Outbound-only webhook channel (no inbound HMAC/Bearer) rejects inbound with 403
    let mut out_only = base_channel("wb_out_only", ChannelKind::Webhook);
    out_only.webhook_outbound_url = "http://mock.test/hook".to_string();
    out_only.webhook_allow_private_outbound = true;
    state
        .channels
        .upsert_channel(state.clone(), out_only)
        .await
        .unwrap();
    let r_out_only = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/channels/webhook/wb_out_only/inbound")
                .body(Body::from(payload.as_slice()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_out_only.status(), StatusCode::FORBIDDEN);
    state.channels.delete_channel("wb_out_only").await.unwrap();

    // 6. Event bridge pushback (StepObserved + ApprovalRequested + SessionFinished with screenshot)
    tokio::fs::create_dir_all(state.store.session_dir(&sid))
        .await
        .unwrap();
    let snap_file = state
        .store
        .save_screenshot(&sid, 1, &[0x89, 0x50, 0x4E, 0x47])
        .await
        .unwrap();
    state
        .channels
        .register_session_route(&sid, "wb_main", "c_main")
        .await;
    state
        .channels
        .handle_harness_event(
            &state,
            TrajectoryStore::make_event(
                &sid,
                HarnessEvent::StepObserved {
                    step: 1,
                    foreground_package: "com.test".to_string(),
                    foreground_activity: "Main".to_string(),
                    node_count: 5,
                    state_hash: "h1".to_string(),
                    capture_ms: 10,
                    ui_text: "hello".to_string(),
                    screenshot_file: Some(snap_file.clone()),
                },
            ),
        )
        .await;
    state
        .channels
        .handle_harness_event(
            &state,
            TrajectoryStore::make_event(
                &sid,
                HarnessEvent::ApprovalRequested {
                    request_id: "wb_appr_1".to_string(),
                    step: 1,
                    kind: "policy".to_string(),
                    action: GuiAction::Tap {
                        element_id: Some(1),
                        x: None,
                        y: None,
                    },
                    reason: "confirm".to_string(),
                    risk: Some(RiskLevel::High),
                    options: vec![],
                    scope_key: None,
                },
            ),
        )
        .await;
    state
        .channels
        .handle_harness_event(
            &state,
            TrajectoryStore::make_event(
                &sid,
                HarnessEvent::SessionFinished {
                    status: SessionStatus::Completed,
                    summary: "done".to_string(),
                    total_steps: 1,
                    total_prompt_tokens: 100,
                    total_cache_hit_tokens: 50,
                    total_completion_tokens: 20,
                    action_cards: vec![],
                },
            ),
        )
        .await;

    // 7. Proactive scheduler report dispatch
    state
        .channels
        .dispatch_proactive_report(
            &state,
            "job_1",
            "电池巡检",
            "cron",
            "completed",
            "电量正常 85%",
            Some(&sid),
        )
        .await;

    for _ in 0..40 {
        if outbound_events.lock().await.len() >= 5 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }

    let hooks = outbound_events.lock().await;
    assert!(hooks
        .iter()
        .any(|(_, _, b)| b.contains("\"event\":\"approval_requested\"")));
    assert!(hooks
        .iter()
        .any(|(_, _, b)| b.contains("\"event\":\"message\"") && b.contains("任务结束")));
    assert!(hooks.iter().any(
        |(_, _, b)| b.contains("\"event\":\"proactive_report\"") && b.contains("电量正常 85%")
    ));
    assert!(hooks
        .iter()
        .any(|(_, _, b)| b.contains("\"event\":\"photo\"")));
    for (ts, sig_hdr, raw_b) in hooks.iter() {
        let now_s = chrono::Utc::now().timestamp();
        assert!(verify_webhook_signature(
            "hmac_sec_999",
            raw_b.as_bytes(),
            Some(ts),
            Some(sig_hdr),
            now_s
        )
        .is_ok());
    }

    let bad_cb = route_inbound_callback(
        &state,
        InboundCallback {
            channel_id: "wb_main".to_string(),
            chat_id: "c_main".to_string(),
            user_id: "bad_user".to_string(),
            callback_id: None,
            request_id: "none".to_string(),
            approved: true,
            allow_session_scope: false,
            note: None,
        },
    )
    .await;
    assert!(!bad_cb.authorized);

    let _ = tokio::fs::remove_dir_all(&tmp).await;
}
