//! `berth ai`：供应商状态、模型列表、测试连接、key 存取（都在这台机器上做；daemon 转给远程窗口）。

use berth_client::ai::keys::Store;

/// key 存哪：系统钥匙串；测试时 `BERTH_AI_MEMORY_STORE=<目录>` 换成那个目录下的文件（进程间共享）。
pub(crate) fn store() -> Box<dyn Store> {
    match std::env::var_os("BERTH_AI_MEMORY_STORE").filter(|v| !v.is_empty()) {
        Some(dir) => Box::new(FileStore(std::path::PathBuf::from(dir))),
        None => Box::new(berth_client::ai::keys::SystemStore),
    }
}

/// 只给测试用：一个供应商一个文件。
struct FileStore(std::path::PathBuf);

impl Store for FileStore {
    fn get(&self, id: &str) -> Result<Option<String>, String> {
        match std::fs::read_to_string(self.0.join(id)) {
            Ok(k) => Ok(Some(k)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e.to_string()),
        }
    }
    fn set(&self, id: &str, key: &str) -> Result<(), String> {
        std::fs::create_dir_all(&self.0).map_err(|e| e.to_string())?;
        std::fs::write(self.0.join(id), key).map_err(|e| e.to_string())
    }
    fn delete(&self, id: &str) -> Result<(), String> {
        match std::fs::remove_file(self.0.join(id)) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.to_string()),
            _ => Ok(()),
        }
    }
}

use std::io::BufRead;
use std::time::Duration;

use berth_client::ai::keys::{Source, last4, resolve, set_key};
use berth_client::ai::{Class, Provider, Wire};
use serde_json::{Value, json};

use crate::acp_api::openai_http_error;
use crate::cli::{AiCmd, AiKeyCmd};
use crate::commands::Fail;

pub(crate) fn run(action: AiCmd) -> Result<(), Fail> {
    let (out, json) = match action {
        AiCmd::Status { json } => (status(), json),
        AiCmd::Models {
            provider,
            base_url,
            json,
        } => {
            let p = provider_of(&provider)?;
            let models = block(models(p, base_url.as_deref())).map_err(Fail::new)?;
            (json!({ "models": models }), json)
        }
        AiCmd::Test {
            provider,
            base_url,
            json,
        } => {
            let p = provider_of(&provider)?;
            let r = match block(models(p, base_url.as_deref())) {
                Ok(m) => json!({ "ok": true, "models": m.len() }),
                Err(e) => json!({ "ok": false, "error": e }),
            };
            (r, json)
        }
        AiCmd::Key { action } => {
            let (id, raw) = match action {
                AiKeyCmd::Set { provider } => {
                    let mut line = String::new();
                    std::io::stdin()
                        .lock()
                        .read_line(&mut line)
                        .map_err(|e| Fail::new(e.to_string()))?;
                    (provider, line)
                }
                AiKeyCmd::Rm { provider } => (provider, String::new()),
            };
            let p = provider_of(&id)?;
            // Claude 的凭证照 SDK 的查找：`ant auth login` 或环境变量；存进钥匙串它也不读。
            if matches!(p.wire, Some(Wire::Anthropic | Wire::AnthropicPlatform(_))) {
                return Err(Fail::new(
                    berth_i18n::tr!(
                        "Claude 不用存 key：在终端里运行 ant auth login，或者给 daemon 设 ANTHROPIC_API_KEY"
                    )
                    .to_string(),
                ));
            }
            set_key(&*store(), p.id, &raw).map_err(Fail::new)?;
            (json!({ "ok": true, "last4": last4(raw.trim()) }), true)
        }
    };
    match json {
        true => println!("{out}"),
        false => print_human(&out),
    }
    Ok(())
}

fn provider_of(id: &str) -> Result<&'static Provider, Fail> {
    berth_client::ai::find_with(id, &berth_client::ai::local_custom()).ok_or_else(|| {
        Fail::new(
            berth_i18n::tr!("没有这个供应商：{id}（见 berth ai status）", id = id).to_string(),
        )
    })
}

fn block<T>(f: impl std::future::Future<Output = T>) -> T {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("tokio runtime")
        .block_on(f)
}

fn env(n: &str) -> Option<String> {
    std::env::var(n).ok()
}

/// `ant auth login` 登录过（有活动的 profile；不读凭证本身）。
fn claude_login() -> bool {
    anthropic::credentials::profiles::ConfigDir::from_env()
        .and_then(|d| d.active_profile().and_then(|n| d.load(&n)))
        .is_ok()
}

/// 本机模型服务在不在：接口地址的端口连得上。
fn local_up(base: &str) -> bool {
    let host = base
        .split("://")
        .nth(1)
        .and_then(|r| r.split('/').next())
        .unwrap_or("");
    let host = host.replace("localhost", "127.0.0.1");
    host.parse::<std::net::SocketAddr>()
        .is_ok_and(|a| std::net::TcpStream::connect_timeout(&a, Duration::from_millis(300)).is_ok())
}

fn status() -> Value {
    let agents = berth_client::ai::detect_agents(Duration::from_secs(3));
    let store = store();
    let custom: Vec<&'static Provider> = berth_client::ai::local_custom()
        .iter()
        .filter_map(|c| berth_client::ai::find_with(&c.id, std::slice::from_ref(c)))
        .collect();
    let list: Vec<Value> = berth_client::ai::providers()
        .iter()
        .chain(custom)
        .map(|p| match p.class {
            Class::Agent => {
                let a = agents.iter().find(|a| a.id == p.id);
                let path = a.and_then(|a| a.path.clone());
                json!({ "id": p.id, "class": "agent", "ok": path.is_some(), "path": path,
                        "version": a.and_then(|a| a.version.clone()), "chat": p.acp.is_some() })
            }
            Class::Api => {
                let supported = matches!(p.wire, Some(Wire::Anthropic | Wire::OpenAi));
                let (source, key) = match p.wire {
                    Some(Wire::Anthropic) if claude_login() => (Source::Login, None),
                    _ => resolve(p, &*store, &env),
                };
                let up = p.local && local_up(p.base_url);
                let source_s = match source {
                    Source::Login => Some("login".to_string()),
                    Source::Env(n) => Some(format!("env:{n}")),
                    Source::Keychain => Some("keychain".to_string()),
                    Source::None => None,
                };
                let ok = supported && (source_s.is_some() || up);
                json!({ "id": p.id, "class": "api", "ok": ok, "supported": supported,
                        "source": source_s, "last4": key.as_deref().map(last4),
                        "local": p.local, "local_up": up })
            }
        })
        .collect();
    json!({ "providers": list })
}

/// 列模型（免费接口）。最多等 8 秒：窗口那边 10 秒就不等了，要赶在它之前说清楚。
async fn models(p: &Provider, base_url: Option<&str>) -> Result<Vec<String>, String> {
    let url = base_url.unwrap_or(p.base_url).to_string();
    match tokio::time::timeout(Duration::from_secs(8), list_models(p, base_url)).await {
        Ok(r) => r,
        Err(_) => Err(
            berth_i18n::tr!("{name}（{url}）8 秒没有回应", name = p.name, url = url).to_string(),
        ),
    }
}

async fn list_models(p: &Provider, base_url: Option<&str>) -> Result<Vec<String>, String> {
    crate::acp_api::tls();
    match p.wire {
        Some(Wire::Anthropic) => {
            let client = anthropic::Client::from_env().map_err(|e| e.to_string())?;
            let v: Value = client
                .get("/v1/models?limit=100")
                .await
                .map_err(|e| crate::acp_api::anthropic_error(&e.to_string()))?;
            Ok(ids(&v))
        }
        Some(Wire::OpenAi) => {
            let base = base_url.unwrap_or(p.base_url);
            let (_, key) = resolve(p, &*store(), &env);
            let mut req = reqwest::Client::new().get(crate::acp_api::join(base, "models"));
            if let Some(k) = key {
                req = req.bearer_auth(k);
            }
            let resp = req.send().await.map_err(|e| {
                berth_i18n::tr!(
                    "连不上 {name}（{url}）：{e}",
                    name = p.name,
                    url = base,
                    e = e
                )
                .to_string()
            })?;
            let status = resp.status().as_u16();
            let text = resp.text().await.unwrap_or_default();
            if !(200..300).contains(&status) {
                return Err(openai_http_error(p.name, status, &text));
            }
            let v: Value = serde_json::from_str(&text).map_err(|e| e.to_string())?;
            Ok(ids(&v))
        }
        _ => Err(berth_i18n::tr!("内置 agent 还不支持 {name}", name = p.name).to_string()),
    }
}

fn ids(v: &Value) -> Vec<String> {
    v["data"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|m| m["id"].as_str().map(str::to_string))
        .collect()
}

fn print_human(v: &Value) {
    if let Some(list) = v["providers"].as_array() {
        for p in list {
            let mark = if p["ok"] == true { "●" } else { "○" };
            let mut note = Vec::new();
            for k in ["version", "source", "last4"] {
                if let Some(s) = p[k].as_str() {
                    note.push(s.to_string());
                }
            }
            println!(
                "{mark} {:<16} {}",
                p["id"].as_str().unwrap_or(""),
                note.join(" · ")
            );
        }
    } else if let Some(m) = v["models"].as_array() {
        for x in m {
            println!("{}", x.as_str().unwrap_or(""));
        }
    } else {
        println!("{v}");
    }
}
