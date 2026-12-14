use super::*;

// Run with MH_TEST_BROWSER pointing to a Chromium executable for the DOM/HTTP half.
#[tokio::test]
async fn m6_browser_task_controls() {
    let tmp = std::env::temp_dir().join(format!("mh_browser_{}", uuid::Uuid::new_v4()));
    let token = uuid::Uuid::new_v4().to_string();
    let state = WebState::new(
        AppConfig::default(),
        tmp.join("minharness.toml"),
        token.clone(),
        Arc::new(DummyDevice),
        TrajectoryStore::new(&tmp),
        SkillStore::new(tmp.join("skills")),
    );
    let app = router(state.clone());
    let script = app
        .clone()
        .oneshot(
            Request::get("/task-control.js")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(script.status(), StatusCode::OK);
    assert_eq!(
        script.headers()[header::CONTENT_TYPE],
        "text/javascript; charset=utf-8"
    );
    let Ok(browser) = std::env::var("MH_TEST_BROWSER") else {
        return;
    };

    let first = CancellationToken::new();
    let second = CancellationToken::new();
    let (tx, mut a) = tokio::sync::mpsc::unbounded_channel();
    state
        .insert_test_active_task("a", "first", first.clone(), tx)
        .await;
    let (tx, mut b) = tokio::sync::mpsc::unbounded_channel();
    state
        .insert_test_active_task("b", "second", second.clone(), tx)
        .await;
    let app = app.route(
        "/check",
        axum::routing::get(|| async { axum::response::Html(include_str!("client_m6.html")) }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/check#{}", listener.local_addr().unwrap(), token);
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let profile = tmp.join("browser");
    let result = tokio::task::spawn_blocking(move || {
        std::process::Command::new(browser)
            .args([
                "--headless",
                "--no-first-run",
                "--disable-background-networking",
                "--disable-gpu",
                "--virtual-time-budget=8000",
                "--dump-dom",
            ])
            .arg(format!("--user-data-dir={}", profile.display()))
            .arg(url)
            .output()
            .unwrap()
    })
    .await
    .unwrap();
    server.abort();
    let _ = std::fs::remove_dir_all(&tmp);
    let page = String::from_utf8_lossy(&result.stdout);
    assert!(
        result.status.success() && page.contains("<body>PASS</body>"),
        "{page}"
    );
    assert!(a.try_recv().is_err() && !first.is_cancelled());
    assert_eq!(b.try_recv().unwrap().text, "only b");
    assert!(b.try_recv().is_err() && second.is_cancelled());
}
