//! 设置里的 AI 页：供应商（模型 API、agent 命令行）一行一家，点开看详情（key、模型、测试连接、怎么安装）；
//! 「用途」一处给 Chat、issue 开工、`#` 写命令、一题多做选供应商。状态来自 daemon 那台机器（`berth ai status`）。
//! 这里只有纯函数：状态 + 配置 → 表单；表单的改动 → 要写进配置的项。

use std::collections::BTreeMap;

use berth_client::ai::{Class, Provider, Wire};
use berth_client::config::{AiProviderConfig, Config, Setting, api_command};
use berth_i18n::tr;
use berth_shell::form::{Button, Form, IconOption, Item, SECRET_PREFIX, Submit};
use serde_json::Value;

pub const PICK: &str = "ai-pick:";
pub const TEST: &str = "ai-test:";
pub const KEY_RM: &str = "ai-keyrm:";
pub const REFRESH: &str = "ai-refresh";

/// 页面的状态（配置之外的）。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AiState {
    /// `berth ai status --json`（还没问到：None）。
    pub status: Option<Value>,
    /// 展开的那一家。
    pub selected: String,
    /// 拉到的模型列表。
    pub models: BTreeMap<String, Vec<String>>,
    /// 最近一次测试连接：哪家、结果。
    pub test: Option<(String, Value)>,
    /// 页面上一句话（出错为 true）。
    pub note: Option<(String, bool)>,
    /// 远程窗口：daemon 在哪台机器上。
    pub host: Option<String>,
}

/// 一家在 status 里的那一项。
fn entry<'a>(status: Option<&'a Value>, id: &str) -> Option<&'a Value> {
    status?["providers"]
        .as_array()?
        .iter()
        .find(|p| p["id"] == id)
}

fn ok(status: Option<&Value>, id: &str) -> bool {
    entry(status, id).is_some_and(|e| e["ok"] == true)
}

/// 列表里一行的状态：0 能用、1 要设置、2 没装。
fn state(status: Option<&Value>, p: &Provider) -> (u8, String) {
    let Some(e) = entry(status, p.id) else {
        return (2, String::new());
    };
    match p.class {
        Class::Agent => match e["ok"] == true {
            true => (0, e["version"].as_str().unwrap_or("").to_string()),
            false => (2, tr!("未安装").to_string()),
        },
        Class::Api => {
            if e["supported"] == false {
                return (2, tr!("即将支持").to_string());
            }
            match (e["ok"] == true, e["source"].as_str(), p.local) {
                (true, Some("login"), _) => (0, tr!("已登录").to_string()),
                (true, Some(_), _) => (0, tr!("已设置").to_string()),
                (true, None, true) => (0, tr!("本机在跑").to_string()),
                (false, _, true) => (1, tr!("没在跑").to_string()),
                _ => (1, tr!("缺 key").to_string()),
            }
        }
    }
}

/// 能用的排前面，同样的按目录顺序。
fn sorted<'a>(status: Option<&Value>, class: Class, custom: &[&'a Provider]) -> Vec<&'a Provider>
where
    'static: 'a,
{
    let mut list: Vec<&Provider> = berth_client::ai::providers()
        .iter()
        .filter(|p| p.class == class)
        .chain(custom.iter().copied().filter(|p| p.class == class))
        .collect();
    list.sort_by_key(|p| state(status, p).0);
    list
}

fn custom_providers(c: &Config) -> Vec<&'static Provider> {
    c.ai_custom
        .iter()
        .filter_map(|x| berth_client::ai::find_with(&x.id, std::slice::from_ref(x)))
        .collect()
}

/// 用途下拉里的值：`agent:<id>`、`api:<id>`、`auto`、`custom`。
fn chat_value(c: &Config) -> String {
    let a = &c.chat_agent;
    if a.len() >= 4
        && a[0] == "berth"
        && a[1] == "acp-api"
        && let Some(i) = a.iter().position(|x| x == "--provider")
    {
        return format!("api:{}", a.get(i + 1).cloned().unwrap_or_default());
    }
    match berth_client::ai::of_argv(a) {
        Some(p) => format!("agent:{}", p.id),
        None => "custom".into(),
    }
}

fn agent_value(cmd: &[String]) -> String {
    match berth_client::ai::of_argv(cmd) {
        Some(p) => format!("agent:{}", p.id),
        None if cmd.is_empty() => "auto".into(),
        None => "custom".into(),
    }
}

/// `#` 写命令时各家的调法（那句话接在最后）。
fn write_command_of(id: &str) -> Option<Vec<String>> {
    let v: &[&str] = match id {
        "claude-code" => &["claude", "-p"],
        "codex" => &["codex", "exec"],
        "gemini-cli" => &["gemini", "-p"],
        _ => return None,
    };
    Some(v.iter().map(|s| s.to_string()).collect())
}

fn option(
    p: &Provider,
    status: Option<&Value>,
    prefix: &str,
    usable: bool,
    why: String,
) -> IconOption {
    IconOption {
        value: format!("{prefix}{}", p.id),
        label: match p.class {
            Class::Api => tr!("{name}（API）", name = p.name).to_string(),
            Class::Agent => p.name.to_string(),
        },
        brand: p.id.to_string(),
        enabled: usable && ok(status, p.id),
        note: match (usable, ok(status, p.id)) {
            (false, _) => why,
            (true, false) => state(status, p).1,
            _ => String::new(),
        },
    }
}

fn custom_option(label: String) -> IconOption {
    IconOption {
        value: "custom".into(),
        label,
        brand: String::new(),
        enabled: false,
        note: tr!("在下面「高级」里改").to_string(),
    }
}

/// 整页表单（左边的页名列表由调用方插在前面）。
pub fn form(st: &AiState, c: &Config) -> Form {
    let status = st.status.as_ref();
    let custom = custom_providers(c);
    let mut items = Vec::new();
    let usable = berth_client::ai::providers()
        .iter()
        .filter(|p| ok(status, p.id))
        .count();
    items.push(Item::Heading {
        title: tr!("AI").to_string(),
        summary: match status {
            Some(_) => tr!("{n} 家能用", n = usable).to_string(),
            None => tr!("正在查…").to_string(),
        },
    });
    if let Some(h) = &st.host {
        items.push(Item::Muted(
            tr!("状态来自 {host} 上的 daemon", host = h).to_string(),
        ));
    }
    if let Some((note, error)) = &st.note {
        items.push(match error {
            true => Item::Danger(note.clone()),
            false => Item::Muted(note.clone()),
        });
    }
    items.push(Item::Buttons(vec![Button {
        label: tr!("刷新").into(),
        action: REFRESH.into(),
        danger: false,
        enabled: true,
    }]));

    items.push(Item::Section(tr!("模型 API").into()));
    for p in sorted(status, Class::Api, &custom) {
        provider_rows(&mut items, st, c, p);
    }
    items.push(Item::Section(tr!("agent 命令行").into()));
    for p in sorted(status, Class::Agent, &custom) {
        provider_rows(&mut items, st, c, p);
    }

    items.push(Item::Section(tr!("用途").into()));
    let agents: Vec<&Provider> = berth_client::ai::providers()
        .iter()
        .filter(|p| p.class == Class::Agent)
        .collect();
    let apis: Vec<&Provider> = berth_client::ai::providers()
        .iter()
        .chain(custom.iter().copied())
        .filter(|p| p.class == Class::Api)
        .collect();
    // Chat：内置 API agent，或能进 Chat（有 ACP）的 agent 命令行。
    let mut chat: Vec<IconOption> = apis
        .iter()
        .map(|p| {
            let supported = matches!(p.wire, Some(Wire::Anthropic | Wire::OpenAi));
            option(p, status, "api:", supported, tr!("即将支持").to_string())
        })
        .collect();
    chat.extend(agents.iter().map(|p| {
        option(
            p,
            status,
            "agent:",
            p.acp.is_some(),
            tr!("不支持 Chat（没有 ACP）").to_string(),
        )
    }));
    chat.push(custom_option(tr!("自己写的命令").to_string()));
    items.push(usage_row(
        tr!("Chat"),
        tr!("新开的 Chat pane 用谁"),
        "use-chat",
        chat,
        chat_value(c),
    ));
    let mut issue: Vec<IconOption> = agents
        .iter()
        .map(|p| option(p, status, "agent:", true, String::new()))
        .collect();
    issue.push(custom_option(tr!("自己写的命令").to_string()));
    items.push(usage_row(
        tr!("issue 开工"),
        tr!("从 issue 开工时在终端里起哪个 agent"),
        "use-issue",
        issue,
        agent_value(&c.issue_agent),
    ));
    let mut write = vec![IconOption {
        value: "auto".into(),
        label: tr!("自动（找装着的 claude / codex / gemini）").to_string(),
        brand: String::new(),
        enabled: true,
        note: String::new(),
    }];
    write.extend(agents.iter().map(|p| {
        let can = write_command_of(p.id).is_some();
        option(
            p,
            status,
            "agent:",
            can,
            tr!("不支持一句话写命令").to_string(),
        )
    }));
    write.push(custom_option(tr!("自己写的命令").to_string()));
    items.push(usage_row(
        tr!("# 写命令"),
        tr!("输入框里 # 开头写一句话时，让谁写成命令"),
        "use-write",
        write,
        agent_value(&c.ai_agent),
    ));
    let tries: Vec<IconOption> = agents
        .iter()
        .map(|p| option(p, status, "agent:", true, String::new()))
        .collect();
    let chosen: Vec<String> = c
        .try_agents
        .iter()
        .filter_map(|a| berth_client::ai::of_argv(a).map(|p| format!("agent:{}", p.id)))
        .collect();
    items.push(Item::Row {
        label: tr!("一题多做").into(),
        help: tr!("同一个任务同时交给哪几个 agent").into(),
        tag: String::new(),
        control: Box::new(Item::IconChips {
            key: "use-try".into(),
            options: tries,
            selected: chosen,
        }),
    });

    // 高级：原来那几个命令（照旧能手写任意命令）、休眠与起名。
    items.push(Item::Section(tr!("高级").into()));
    items.extend(crate::settings_pages::field_items("agents", c));

    Form {
        id: "settings-ai".into(),
        title: tr!("设置").into(),
        items,
        status: None,
        buttons: Vec::new(),
        submit: crate::settings_pages::SAVE.into(),
        submit_shift: String::new(),
        change: crate::settings_pages::CHANGE.into(),
        keys: Vec::new(),
        bottom: false,
    }
}

fn usage_row(
    label: &str,
    help: &str,
    key: &str,
    options: Vec<IconOption>,
    selected: String,
) -> Item {
    Item::Row {
        label: label.into(),
        help: help.into(),
        tag: String::new(),
        control: Box::new(Item::IconSelect {
            key: key.into(),
            options,
            selected,
        }),
    }
}

/// 一家的行，展开时接着详情。
fn provider_rows(items: &mut Vec<Item>, st: &AiState, c: &Config, p: &Provider) {
    let status = st.status.as_ref();
    let (s, note) = state(status, p);
    let open = st.selected == p.id;
    items.push(Item::ProviderRow {
        id: p.id.into(),
        name: p.name.into(),
        note,
        state: s,
        open,
        action: format!("{PICK}{}", p.id),
    });
    if !open {
        return;
    }
    let e = entry(status, p.id);
    let cfg = c.ai.get(p.id).cloned().unwrap_or_default();
    match p.class {
        Class::Agent => {
            let path = e.and_then(|e| e["path"].as_str());
            items.push(Item::Muted(match path {
                Some(path) => tr!("装在 {path}", path = path).to_string(),
                None => tr!("这台机器上没找到").to_string(),
            }));
            items.push(Item::Muted(match p.acp {
                Some(_) => tr!("能在 Chat pane 里用（ACP），也能在终端 pane 里用").to_string(),
                None => tr!("只能在终端 pane 里用（没有 ACP）").to_string(),
            }));
            if path.is_none() && !p.login_hint.is_empty() {
                items.push(Item::Text(tr!("安装：").into()));
                items.push(Item::Mono(p.login_hint.into()));
            }
        }
        Class::Api => {
            match p.wire {
                Some(Wire::Anthropic) => {
                    items.push(Item::Text(
                        tr!("在终端里登录（浏览器登录 Claude Console，不用建 key）：").into(),
                    ));
                    items.push(Item::Mono("ant auth login".into()));
                    items.push(Item::Muted(
                        tr!("或者给 daemon 设 ANTHROPIC_API_KEY。").into(),
                    ));
                }
                Some(Wire::AnthropicPlatform(_)) => {
                    items.push(Item::Muted(
                        tr!("内置 agent 还不支持这个平台；先用它自己的凭证登录：").into(),
                    ));
                    items.push(Item::Mono(p.login_hint.into()));
                    return;
                }
                _ if p.local => {
                    items.push(Item::Muted(
                        tr!("本机的模型服务，不要 key。没在跑就先启动：").into(),
                    ));
                    items.push(Item::Mono(p.login_hint.into()));
                }
                _ => {
                    let now = match (
                        e.and_then(|e| e["source"].as_str()),
                        e.and_then(|e| e["last4"].as_str()),
                    ) {
                        (Some(src), Some(l4)) if src.starts_with("env:") => tr!(
                            "现在用环境变量 {env}（末 4 位 {l4}）",
                            env = &src[4..],
                            l4 = l4
                        )
                        .to_string(),
                        (Some(_), Some(l4)) if !l4.is_empty() => {
                            tr!("已存在钥匙串里（末 4 位 {l4}）", l4 = l4).to_string()
                        }
                        (Some(_), _) => tr!("已存在钥匙串里").to_string(),
                        _ => tr!("还没有 key").to_string(),
                    };
                    items.push(Item::Row {
                        label: tr!("Key").into(),
                        help: now,
                        tag: String::new(),
                        control: Box::new(Item::Input {
                            key: format!("{SECRET_PREFIX}{}", p.id),
                            label: tr!("粘贴新的 key，回车保存").into(),
                            initial: String::new(),
                        }),
                    });
                }
            }
            let models = st.models.get(p.id).cloned().unwrap_or_default();
            let current = cfg
                .model
                .clone()
                .or_else(|| (p.wire == Some(Wire::Anthropic)).then(|| "claude-opus-5-6".into()))
                .unwrap_or_default();
            let mut options: Vec<(String, String)> =
                models.iter().map(|m| (m.clone(), m.clone())).collect();
            if !current.is_empty() && !models.contains(&current) {
                options.insert(0, (current.clone(), current.clone()));
            }
            if options.is_empty() {
                options.push((String::new(), tr!("先点「测试连接」拉取列表").to_string()));
            }
            items.push(Item::Row {
                label: tr!("默认模型").into(),
                help: match p.wire {
                    Some(Wire::Anthropic) => tr!(
                        "claude-opus-5-6 需要组织开 30 天数据保留；零数据保留的组织改用 claude-opus-5-5"
                    )
                    .into(),
                    _ => tr!("列表来自它的列模型接口；没有想要的就在下面手填").into(),
                },
                tag: String::new(),
                control: Box::new(Item::Select {
                    key: format!("ai-model-{}", p.id),
                    options,
                    selected: current.clone(),
                }),
            });
            items.push(Item::Row {
                label: tr!("手填模型名").into(),
                help: String::new(),
                tag: String::new(),
                control: Box::new(Item::Input {
                    key: format!("ai-modeltext-{}", p.id),
                    label: tr!("比如 deepseek-chat").into(),
                    initial: String::new(),
                }),
            });
            if p.wire == Some(Wire::Anthropic) {
                let effort = cfg.effort.clone().unwrap_or_else(|| "medium".into());
                let opts = ["low", "medium", "high", "xhigh", "max"]
                    .iter()
                    .map(|e| (e.to_string(), e.to_string()))
                    .collect();
                items.push(Item::Row {
                    label: tr!("想多深").into(),
                    help: tr!("越深越慢、越贵；medium 是默认").into(),
                    tag: String::new(),
                    control: Box::new(Item::Select {
                        key: format!("ai-effort-{}", p.id),
                        options: opts,
                        selected: effort,
                    }),
                });
            }
            if p.wire == Some(Wire::OpenAi) {
                items.push(Item::Row {
                    label: tr!("接口地址").into(),
                    help: tr!("代理、私有部署时改；空着用默认 {url}", url = p.base_url),
                    tag: String::new(),
                    control: Box::new(Item::Input {
                        key: format!("ai-url-{}", p.id),
                        label: p.base_url.into(),
                        initial: cfg.base_url.clone().unwrap_or_default(),
                    }),
                });
            }
            let mut buttons = vec![Button {
                label: tr!("测试连接").into(),
                action: format!("{TEST}{}", p.id),
                danger: false,
                enabled: true,
            }];
            if e.and_then(|e| e["source"].as_str()) == Some("keychain") {
                buttons.push(Button {
                    label: tr!("删除 key").into(),
                    action: format!("{KEY_RM}{}", p.id),
                    danger: true,
                    enabled: true,
                });
            }
            items.push(Item::Buttons(buttons));
            if let Some((id, r)) = &st.test
                && id == p.id
            {
                items.push(match r["ok"] == true {
                    true => Item::Muted(
                        tr!(
                            "✓ 连接正常 · {n} 个模型",
                            n = r["models"].as_u64().unwrap_or(0)
                        )
                        .to_string(),
                    ),
                    false => Item::Danger(r["error"].as_str().unwrap_or("").to_string()),
                });
            }
        }
    }
}

/// 要写进配置的一项：表名（可以是 `ai.openai`）、键、值。
pub type Edit = (String, String, Setting);

/// 表单改了：要写进配置的项，和要存的 key（供应商、key）。
/// `inputs`：输入框也算（回车、离开时）；不算时只看下拉、胶囊（一改就存）——打字的每一下都会报改动。
pub fn edits(c: &Config, s: &Submit, inputs: bool) -> (Vec<Edit>, Option<(String, String)>) {
    let mut out: Vec<(String, String, Setting)> = Vec::new();
    let mut key = None;
    let mut ai: BTreeMap<String, AiProviderConfig> = c.ai.clone();
    let mut ai_changed: Vec<String> = Vec::new();
    for (k, v) in &s.values {
        if let Some(id) = k.strip_prefix(SECRET_PREFIX) {
            if inputs && !v.trim().is_empty() {
                key = Some((id.to_string(), v.trim().to_string()));
            }
            continue;
        }
        let set = |field: &str| k.strip_prefix(field).map(str::to_string);
        let (id, slot): (String, fn(&mut AiProviderConfig) -> &mut Option<String>) =
            if let Some(id) = set("ai-model-") {
                (id, |c| &mut c.model)
            } else if let Some(id) = set("ai-modeltext-") {
                (id, |c| &mut c.model)
            } else if let Some(id) = set("ai-effort-") {
                (id, |c| &mut c.effort)
            } else if let Some(id) = set("ai-url-") {
                (id, |c| &mut c.base_url)
            } else {
                continue;
            };
        let typed = k.starts_with("ai-modeltext-") || k.starts_with("ai-url-");
        if typed && !inputs {
            continue;
        }
        let v = v.trim();
        // 手填的空着不算改；下拉的空值（「先测试连接」）也不算。
        if v.is_empty() && !k.starts_with("ai-url-") {
            continue;
        }
        // 下拉上显示的默认值（Claude 的模型、medium）不算改：不把默认钉进配置。
        let shown_default = match k {
            _ if k.starts_with("ai-effort-") => Some("medium"),
            _ if k.starts_with("ai-model-") => berth_client::ai::find(&id)
                .filter(|p| p.wire == Some(Wire::Anthropic))
                .map(|_| "claude-opus-5-6"),
            _ => None,
        };
        let entry = ai.entry(id.clone()).or_default();
        let now = slot(entry);
        if now.is_none() && shown_default == Some(v) {
            continue;
        }
        let new = (!v.is_empty()).then(|| v.to_string());
        if *now != new {
            *now = new.clone();
            ai_changed.push(id.clone());
            let name = match k {
                _ if k.starts_with("ai-effort-") => "effort",
                _ if k.starts_with("ai-url-") => "base_url",
                _ => "model",
            };
            out.push((
                format!("ai.{id}"),
                name.into(),
                new.map_or(Setting::Remove, Setting::Str),
            ));
        }
    }
    // 用途。
    let chat_now = chat_value(c);
    let pick = |k: &str| s.values.get(k).cloned();
    let mut chat = pick("use-chat").filter(|v| *v != chat_now && v != "custom");
    // 改了 Chat 正在用的那家的模型、effort：重写它的命令。
    if chat.is_none()
        && let Some(id) = chat_now.strip_prefix("api:")
        && ai_changed.iter().any(|x| x == id)
    {
        chat = Some(chat_now.clone());
    }
    if let Some(v) = chat {
        let cmd = match v.split_once(':') {
            Some(("api", id)) => Some(api_command(id, &ai.get(id).cloned().unwrap_or_default())),
            Some(("agent", id)) => berth_client::ai::find(id)
                .and_then(|p| p.acp)
                .map(|a| a.iter().map(|s| s.to_string()).collect()),
            _ => None,
        };
        if let Some(cmd) = cmd {
            out.push(("chat".into(), "agent".into(), Setting::List(cmd)));
        }
    }
    if let Some(v) = pick("use-issue").filter(|v| *v != agent_value(&c.issue_agent))
        && let Some(p) = v.strip_prefix("agent:").and_then(berth_client::ai::find)
    {
        out.push((
            "issue".into(),
            "agent".into(),
            Setting::List(vec![p.exe[0].to_string()]),
        ));
    }
    if let Some(v) = pick("use-write").filter(|v| *v != agent_value(&c.ai_agent)) {
        match v.as_str() {
            "auto" => out.push(("terminal".into(), "ai_agent".into(), Setting::Remove)),
            other => {
                if let Some(cmd) = other.strip_prefix("agent:").and_then(write_command_of) {
                    out.push(("terminal".into(), "ai_agent".into(), Setting::List(cmd)));
                }
            }
        }
    }
    if let Some(v) = pick("use-try") {
        let chosen: Vec<&str> = v.split('|').filter(|x| !x.is_empty()).collect();
        let was: Vec<String> = c
            .try_agents
            .iter()
            .filter_map(|a| berth_client::ai::of_argv(a).map(|p| format!("agent:{}", p.id)))
            .collect();
        if chosen != was.iter().map(String::as_str).collect::<Vec<_>>() {
            // 还选着的、认不出的：原样留着（带的参数也留着）；新选的只写程序名。
            let mut lists: Vec<Vec<String>> = c
                .try_agents
                .iter()
                .filter(|a| match berth_client::ai::of_argv(a) {
                    Some(p) => chosen.contains(&format!("agent:{}", p.id).as_str()),
                    None => true,
                })
                .cloned()
                .collect();
            for x in &chosen {
                if !was.iter().any(|w| w == x)
                    && let Some(p) = x.strip_prefix("agent:").and_then(berth_client::ai::find)
                {
                    lists.push(vec![p.exe[0].to_string()]);
                }
            }
            out.push(("try".into(), "agents".into(), Setting::Lists(lists)));
        }
    }
    (out, key)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn status() -> Value {
        json!({ "providers": [
            { "id": "claude", "class": "api", "ok": true, "supported": true, "source": "login" },
            { "id": "openai", "class": "api", "ok": true, "supported": true, "source": "keychain", "last4": "1234" },
            { "id": "deepseek", "class": "api", "ok": false, "supported": true, "source": null },
            { "id": "claude-code", "class": "agent", "ok": true, "path": "/x/claude", "version": "2.1", "chat": true },
            { "id": "codex", "class": "agent", "ok": false, "path": null, "chat": true },
            { "id": "aider", "class": "agent", "ok": true, "path": "/x/aider", "version": "0.9", "chat": false },
        ]})
    }

    fn st(selected: &str) -> AiState {
        AiState {
            status: Some(status()),
            selected: selected.into(),
            ..Default::default()
        }
    }

    fn texts(f: &Form) -> String {
        format!("{:?}", f.items)
    }

    fn rows(f: &Form) -> Vec<String> {
        f.items
            .iter()
            .filter_map(|i| match i {
                Item::ProviderRow { id, .. } => Some(id.clone()),
                _ => None,
            })
            .collect()
    }

    fn select<'a>(f: &'a Form, key: &str) -> &'a Vec<IconOption> {
        f.items
            .iter()
            .find_map(|i| match i {
                Item::Row { control, .. } => match control.as_ref() {
                    Item::IconSelect {
                        key: k, options, ..
                    } if k == key => Some(options),
                    _ => None,
                },
                _ => None,
            })
            .unwrap()
    }

    #[test]
    fn usable_providers_sort_first() {
        let f = form(&st(""), &Config::default());
        let r = rows(&f);
        let pos = |id: &str| r.iter().position(|x| x == id).unwrap();
        assert!(pos("claude") < pos("deepseek"));
        assert!(pos("openai") < pos("deepseek"));
        assert!(pos("claude-code") < pos("codex"));
        // 目录里 aider 在 codex 后面，但它装着、codex 没有。
        assert!(pos("aider") < pos("codex"));
    }

    #[test]
    fn usage_dropdowns_only_enable_usable_ones() {
        let f = form(&st(""), &Config::default());
        let chat = select(&f, "use-chat");
        let find = |v: &str| chat.iter().find(|o| o.value == v).unwrap();
        assert!(find("api:claude").enabled);
        assert!(!find("api:deepseek").enabled);
        assert!(!find("agent:codex").enabled);
        assert!(!find("agent:aider").enabled, "aider has no ACP");
        assert!(!find("api:claude-bedrock").enabled);
    }

    #[test]
    fn claude_detail_shows_login_and_retention_note_and_effort() {
        let t = texts(&form(&st("claude"), &Config::default()));
        assert!(t.contains("ant auth login"));
        assert!(t.contains("claude-opus-5-5"));
        assert!(t.contains("ai-effort-claude"));
    }

    #[test]
    fn effort_only_for_anthropic_and_secret_row_shows_only_last4() {
        let f = form(&st("openai"), &Config::default());
        let t = texts(&f);
        assert!(!t.contains("ai-effort-openai"));
        assert!(t.contains("secret-openai"));
        assert!(t.contains("1234"));
    }

    #[test]
    fn remote_window_names_the_host() {
        let mut s = st("");
        s.host = Some("build-box".into());
        assert!(texts(&form(&s, &Config::default())).contains("build-box"));
    }

    #[test]
    fn picking_a_chat_api_writes_the_agent_command() {
        let c = Config::default();
        let mut submit = Submit::default();
        submit.values.insert("use-chat".into(), "api:openai".into());
        submit
            .values
            .insert("ai-model-openai".into(), "gpt-x".into());
        let (e, key) = edits(&c, &submit, true);
        assert!(key.is_none());
        assert!(e.contains(&(
            "ai.openai".into(),
            "model".into(),
            Setting::Str("gpt-x".into())
        )));
        assert!(
            e.contains(&(
                "chat".into(),
                "agent".into(),
                Setting::List(
                    [
                        "berth",
                        "acp-api",
                        "--provider",
                        "openai",
                        "--model",
                        "gpt-x"
                    ]
                    .map(String::from)
                    .to_vec()
                )
            ))
        );
    }

    #[test]
    fn a_pasted_key_is_returned_trimmed_and_not_written_to_config() {
        let mut submit = Submit::default();
        submit
            .values
            .insert("secret-openai".into(), " sk-new \n".into());
        let (e, key) = edits(&Config::default(), &submit, true);
        assert_eq!(key, Some(("openai".into(), "sk-new".into())));
        assert!(!format!("{e:?}").contains("sk-new"));
    }

    #[test]
    fn a_change_while_typing_writes_nothing_typed() {
        let mut submit = Submit::default();
        submit.values.insert("secret-openai".into(), "sk-ab".into());
        submit
            .values
            .insert("ai-modeltext-openai".into(), "dee".into());
        submit
            .values
            .insert("ai-url-openai".into(), "http://y".into());
        let (e, key) = edits(&Config::default(), &submit, false);
        assert!(key.is_none());
        assert!(e.is_empty(), "{e:?}");
    }

    #[test]
    fn shown_defaults_are_not_pinned_into_the_config() {
        let mut submit = Submit::default();
        submit
            .values
            .insert("ai-model-claude".into(), "claude-opus-5-6".into());
        submit
            .values
            .insert("ai-effort-claude".into(), "medium".into());
        let (e, _) = edits(&Config::default(), &submit, false);
        assert!(e.is_empty(), "{e:?}");
    }

    #[test]
    fn toggling_a_try_chip_keeps_the_other_entries_as_written() {
        let c = Config {
            try_agents: vec![
                vec!["claude".into(), "--model".into(), "opus".into()],
                vec!["my-agent".into(), "--x".into()],
            ],
            ..Default::default()
        };
        let mut submit = Submit::default();
        submit
            .values
            .insert("use-try".into(), "agent:claude-code|agent:codex".into());
        let (e, _) = edits(&c, &submit, false);
        let lists = e
            .iter()
            .find_map(|(t, k, v)| (t == "try" && k == "agents").then_some(v.clone()))
            .unwrap();
        assert_eq!(
            lists,
            Setting::Lists(vec![
                vec!["claude".into(), "--model".into(), "opus".into()],
                vec!["my-agent".into(), "--x".into()],
                vec!["codex".into()],
            ])
        );
    }
}
