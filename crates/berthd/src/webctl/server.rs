//! 远程控制的 https 服务（ADE F6）：只在配置写了 `[remote_control] listen` 时起；
//! 能做的只有看 pane 状态与最近的输出、回答 Feed 请求、给 agent 补一句话。每次改东西都进收件箱（桌面上有通知）。

use std::convert::Infallible;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use http_body_util::{BodyExt, Full, Limited};
use hyper::body::{Bytes, Incoming};
use hyper::service::service_fn;
use hyper::{Method, Request, Response, StatusCode};
use hyper_util::rt::TokioIo;
use serde_json::{Value, json};
use tokio::sync::mpsc::UnboundedSender;
use tokio::sync::oneshot;

use crate::daemon::{Cont, Daemon, ToDaemon};
use crate::webctl::auth::Devices;

/// 请求体最多多大。
const MAX_BODY: usize = 64 * 1024;
const PAGE: &str = include_str!("page.html");

struct Shared {
    devices: Arc<Mutex<Devices>>,
    tx: UnboundedSender<ToDaemon>,
}

/// 起服务：绑定 `addr`（绑不上直接报错），返回证书指纹。要在 tokio 运行时里调。
pub fn start(
    addr: SocketAddr,
    data_dir: PathBuf,
    devices: Arc<Mutex<Devices>>,
    tx: UnboundedSender<ToDaemon>,
) -> Result<String, String> {
    use rustls::pki_types::pem::PemObject;
    use rustls::pki_types::{CertificateDer, PrivateKeyDer};
    let (cert, key, fp) = crate::webctl::auth::cert(&data_dir, &[addr.ip().to_string()])
        .map_err(|e| e.to_string())?;
    let certs: Vec<CertificateDer<'static>> = CertificateDer::pem_slice_iter(cert.as_bytes())
        .collect::<Result<_, _>>()
        .map_err(|e| e.to_string())?;
    let key = PrivateKeyDer::from_pem_slice(key.as_bytes()).map_err(|e| e.to_string())?;
    // ring：不用另外的构建工具（aws-lc-rs 在 Windows 上要 cmake / nasm）；它没有后量子的密钥交换，局域网里够用。
    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let config = rustls::ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|e| e.to_string())?
        .with_no_client_auth()
        .with_single_cert(certs, key)
        .map_err(|e| e.to_string())?;
    let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(config));
    let std_listener = std::net::TcpListener::bind(addr).map_err(|e| format!("{addr}: {e}"))?;
    std_listener
        .set_nonblocking(true)
        .map_err(|e| e.to_string())?;
    let listener = tokio::net::TcpListener::from_std(std_listener).map_err(|e| e.to_string())?;
    let shared = Arc::new(Shared { devices, tx });
    tokio::spawn(async move {
        loop {
            let Ok((tcp, _)) = listener.accept().await else {
                continue;
            };
            let (acceptor, shared) = (acceptor.clone(), shared.clone());
            tokio::spawn(async move {
                // 握手、整个连接都有时限（不让半开的连接一直占着）。
                let Ok(Ok(tls)) =
                    tokio::time::timeout(Duration::from_secs(10), acceptor.accept(tcp)).await
                else {
                    return;
                };
                let service = service_fn(move |req| handle(req, shared.clone()));
                let conn = hyper::server::conn::http1::Builder::new()
                    .serve_connection(TokioIo::new(tls), service);
                let _ = tokio::time::timeout(Duration::from_secs(600), conn).await;
            });
        }
    });
    Ok(fp)
}

fn reply(status: StatusCode, body: Value) -> Response<Full<Bytes>> {
    Response::builder()
        .status(status)
        .header("content-type", "application/json")
        .header("cache-control", "no-store")
        .body(Full::new(Bytes::from(body.to_string())))
        .expect("response")
}

fn error(status: StatusCode, msg: &str) -> Response<Full<Bytes>> {
    reply(status, json!({ "error": msg }))
}

/// 请求里的设备令牌（cookie `berth`）。
fn token(req: &Request<Incoming>) -> Option<String> {
    let cookies = req.headers().get("cookie")?.to_str().ok()?;
    cookies
        .split(';')
        .filter_map(|c| c.trim().strip_prefix("berth="))
        .map(str::to_string)
        .next()
}

/// 读 JSON 请求体（最多 `MAX_BODY`）。
async fn json_body(req: Request<Incoming>) -> Option<Value> {
    let body = Limited::new(req.into_body(), MAX_BODY)
        .collect()
        .await
        .ok()?
        .to_bytes();
    serde_json::from_slice(&body).ok()
}

/// 到 daemon 线程上做一件事，等它的结果。
async fn on_daemon<T: Send + 'static>(
    shared: &Shared,
    f: impl FnOnce(&mut Daemon) -> T + Send + 'static,
) -> Option<T> {
    let (tx, rx) = oneshot::channel();
    let cont: Cont = Box::new(move |d: &mut Daemon| {
        let _ = tx.send(f(d));
    });
    shared.tx.send(ToDaemon::Continue(cont)).ok()?;
    tokio::time::timeout(Duration::from_secs(10), rx)
        .await
        .ok()?
        .ok()
}

async fn handle(
    req: Request<Incoming>,
    shared: Arc<Shared>,
) -> Result<Response<Full<Bytes>>, Infallible> {
    let path = req.uri().path().to_string();
    let method = req.method().clone();
    if method == Method::GET && path == "/" {
        return Ok(Response::builder()
            .header("content-type", "text/html; charset=utf-8")
            .header("cache-control", "no-store")
            .header("x-frame-options", "DENY")
            .header("content-security-policy", "default-src 'self'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; frame-ancestors 'none'")
            .body(Full::new(Bytes::from(PAGE)))
            .expect("page"));
    }
    // 改东西的请求要带这个头：跨站的表单、图片发不出它。
    if method == Method::POST
        && req.headers().get("x-berth").and_then(|v| v.to_str().ok()) != Some("1")
    {
        return Ok(error(StatusCode::FORBIDDEN, "missing X-Berth header"));
    }
    if method == Method::POST && path == "/pair" {
        let Some(v) = json_body(req).await else {
            return Ok(error(StatusCode::BAD_REQUEST, "bad body"));
        };
        let code = v["code"].as_str().unwrap_or("");
        let name = v["name"].as_str().unwrap_or("");
        let token = shared.devices.lock().expect("devices").redeem(code, name);
        return Ok(match token {
            Some(t) => {
                let mut r = reply(StatusCode::OK, json!({ "ok": true }));
                let cookie = format!(
                    "berth={t}; HttpOnly; Secure; SameSite=Strict; Path=/; Max-Age=31536000"
                );
                r.headers_mut()
                    .insert("set-cookie", cookie.parse().expect("cookie"));
                let who = name.to_string();
                let _ =
                    on_daemon(&shared, move |d| d.web_notice("", &format!("paired {who}"))).await;
                r
            }
            None => error(StatusCode::FORBIDDEN, "wrong or expired code"),
        });
    }
    // 下面的都要配过对。
    let device = token(&req).and_then(|t| {
        shared
            .devices
            .lock()
            .expect("devices")
            .check(&t)
            .map(|d| d.name.clone())
    });
    let Some(device) = device else {
        return Ok(error(StatusCode::UNAUTHORIZED, "not paired"));
    };
    let parts: Vec<&str> = path.trim_matches('/').split('/').collect();
    let resp = match (method, parts.as_slice()) {
        (Method::GET, ["api", "state"]) => on_daemon(&shared, |d| d.web_state())
            .await
            .map(|v| reply(StatusCode::OK, v)),
        (Method::GET, ["api", "pane", id, "tail"]) => {
            let id = id.to_string();
            on_daemon(&shared, move |d| d.web_tail(&id))
                .await
                .map(|r| match r {
                    Ok(text) => reply(StatusCode::OK, json!({ "text": text })),
                    Err(e) => error(StatusCode::NOT_FOUND, &e),
                })
        }
        (Method::POST, ["api", "feed", id]) => {
            let Ok(id) = id.parse::<u64>() else {
                return Ok(error(StatusCode::BAD_REQUEST, "bad id"));
            };
            let Some(v) = json_body(req).await else {
                return Ok(error(StatusCode::BAD_REQUEST, "bad body"));
            };
            let decision = v["decision"].as_str().unwrap_or("").to_string();
            on_daemon(&shared, move |d| d.web_answer(id, &decision, &device))
                .await
                .map(|r| match r {
                    Ok(()) => reply(StatusCode::OK, json!({ "ok": true })),
                    Err(e) => error(StatusCode::CONFLICT, &e),
                })
        }
        (Method::POST, ["api", "pane", id, "say"]) => {
            let id = id.to_string();
            let Some(v) = json_body(req).await else {
                return Ok(error(StatusCode::BAD_REQUEST, "bad body"));
            };
            let text = v["text"].as_str().unwrap_or("").to_string();
            on_daemon(&shared, move |d| d.web_say(&id, &text, &device))
                .await
                .map(|r| match r {
                    Ok(()) => reply(StatusCode::OK, json!({ "ok": true })),
                    Err(e) => error(StatusCode::CONFLICT, &e),
                })
        }
        _ => Some(error(StatusCode::NOT_FOUND, "no such page")),
    };
    Ok(resp.unwrap_or_else(|| error(StatusCode::SERVICE_UNAVAILABLE, "daemon busy")))
}
