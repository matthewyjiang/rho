use std::sync::{Arc, Mutex};

use bytes::Bytes;
use http_body_util::{BodyExt, Full};
use hyper::{body::Incoming, service::service_fn, Request, Response};
use hyper_util::rt::TokioIo;
use pretty_assertions::assert_eq;
use rho_tui_pty::{IsolatedHome, Key, PtyHarness, PtySize, RhoLaunchPlan, WaitTimeout};
use serde_json::{json, Value};
use tokio::net::TcpListener;

pub(super) const KEY: &str = "private-management-key";
pub(super) const PREFIX: &str = "/private-team/v8/management";
pub(super) const STEP: WaitTimeout = WaitTimeout::secs(20, "monitoring");

#[derive(Default)]
pub(super) struct Proxy {
    pub(super) files: Vec<Value>,
    pub(super) calls: Vec<String>,
}

pub(super) fn credential(index: &str) -> Value {
    json!({"auth_index": index, "disabled":false, "supports_quota":true,
        "quota_plugin_id":"private-plugin", "email":"private-name@example.invalid"})
}

async fn respond(
    req: Request<Incoming>,
    proxy: Arc<Mutex<Proxy>>,
) -> anyhow::Result<Response<Full<Bytes>>> {
    let (parts, body) = req.into_parts();
    let data = body.collect().await?.to_bytes();
    let mut proxy = proxy.lock().unwrap();
    let path = parts.uri.to_string();
    let (code, response) = if parts
        .headers
        .get("authorization")
        .and_then(|h| h.to_str().ok())
        != Some(format!("Bearer {KEY}").as_str())
    {
        proxy.calls.push("wrong credential".into());
        (401, json!({}))
    } else if parts.method == "GET" && path == format!("{PREFIX}/credentials") {
        proxy.calls.push("list".into());
        (200, json!({"files": proxy.files}))
    } else if parts.method == "POST" && path == format!("{PREFIX}/plugins/private-plugin/quota") {
        let request: Value = serde_json::from_slice(&data)?;
        let index = request["auth_index"].as_str().unwrap();
        assert_eq!(request, json!({ "auth_index": index }));
        proxy.calls.push(index.into());
        match index {
            "private-redirect" => {
                return Ok(Response::builder()
                    .status(307)
                    .header("location", "/unexpected")
                    .body(Full::default())?)
            }
            "private-error" => (502, json!({ "error": KEY })),
            "private-limit" => (429, json!({ "error": KEY })),
            "private-big" => (200, json!({"description": "x".repeat(70000)})),
            _ => (
                200,
                json!({"groups":[{"displayName":"private-plan","buckets":[
                {"window":"private-label","remainingFraction":if index == "private-zero" {0.0} else {0.64}},
                {"description":KEY}]}]}),
            ),
        }
    } else {
        proxy.calls.push("unexpected route".into());
        (404, json!({}))
    };
    Ok(Response::builder()
        .status(code)
        .header("retry-after", "3600")
        .body(Full::from(response.to_string()))?)
}

pub(super) async fn serve(proxy: Arc<Mutex<Proxy>>) -> anyhow::Result<String> {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let root = format!("http://{}{PREFIX}", listener.local_addr()?);
    tokio::spawn(async move {
        while let Ok((socket, _)) = listener.accept().await {
            let proxy = proxy.clone();
            tokio::spawn(async move {
                let service = service_fn(move |req| respond(req, proxy.clone()));
                let _ = hyper::server::conn::http1::Builder::new()
                    .serve_connection(TokioIo::new(socket), service)
                    .await;
            });
        }
    });
    Ok(root)
}

pub(super) fn plan(home: &IsolatedHome) -> RhoLaunchPlan {
    RhoLaunchPlan::matrix(
        env!("CARGO_BIN_EXE_rho"),
        home,
        PtySize {
            rows: 35,
            cols: 120,
        },
    )
    .with_env("PATH", "/usr/bin:/bin")
}

pub(super) fn setup(home: &IsolatedHome, root: &str, confirm: Key) -> anyhow::Result<()> {
    let plan = plan(home)
        .with_arg("daemon")
        .with_arg("cliproxyapi")
        .with_arg("setup");
    let mut cli = PtyHarness::spawn_named(&plan, "monitor-setup")?;
    cli.wait_for_text("enter management URL", STEP)?;
    cli.type_text(root)?;
    cli.inject_key(&Key::Enter)?;
    cli.wait_for_text("enter dedicated management key", STEP)?;
    cli.type_text(KEY)?;
    cli.inject_key(&Key::Enter)?;
    cli.wait_for_text("enter enable", STEP)?;
    if matches!(confirm, Key::Enter) {
        cli.type_text("enable")?;
    }
    cli.inject_key(&confirm)?;
    assert_eq!(
        cli.wait_for_exit(STEP)? == 0,
        matches!(confirm, Key::Enter),
        "{}",
        cli.screen().contents()
    );
    let output = String::from_utf8_lossy(cli.raw_output());
    assert!(output.contains(root));
    assert!(!output.contains(KEY));
    Ok(())
}
