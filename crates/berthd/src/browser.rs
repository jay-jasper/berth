//! 外部浏览器（P4 L，规格 2026-12-22）：daemon 按需拉起一个 Chromium 系浏览器（专用 profile，
//! `--remote-debugging-pipe`：不开端口，别的程序连不上），用 CDP 控制。每个 pane 一个标签页。
//!
//! 每个操作在自己的线程上顺序调 CDP（`Cdp::call` 等应答），不占 daemon 线程；结果用 `ToDaemon::Continue` 送回。
//! POSIX 上浏览器从 fd 3 读命令、往 fd 4 写应答与事件，每条 JSON 以 NUL 结尾；
//! Windows 上用 `--remote-debugging-io-pipes=<读句柄>,<写句柄>` 传两条匿名管道（待 Windows 实机验收）。
#![cfg_attr(not(any(unix, windows)), allow(dead_code))]

use berth_i18n::tr;
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::process::Child;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

/// 一次 CDP 调用最多等多久。
const CALL_TIMEOUT: Duration = Duration::from_secs(30);
/// 每个标签页留多少行控制台输出。
const CONSOLE_LINES: usize = 200;
/// 快照最多多少行。
const SNAPSHOT_LINES: usize = 2000;
/// Design Mode 等用户点多久。
const PICK_TIMEOUT: Duration = Duration::from_secs(300);
/// 拾取的 HTML 片段最多多长（字符）。
const PICKED_HTML: usize = 4096;

/// 操作失败：普通错误，或者要用户批准（批准了再做一遍）。
#[derive(Debug)]
pub(crate) enum OpError {
    Failed(String),
    NeedsApproval(String),
}

impl From<String> for OpError {
    fn from(s: String) -> OpError {
        OpError::Failed(s)
    }
}

impl From<&str> for OpError {
    fn from(s: &str) -> OpError {
        OpError::Failed(s.to_string())
    }
}

type OpResult<T> = Result<T, OpError>;

/// 锁上；别的线程拿着锁时 panic 了也接着用（里面只是几张表）。
fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

struct Cdp {
    child: Mutex<Child>,
    writer: Mutex<std::fs::File>,
    next: AtomicU64,
    waiting: Mutex<HashMap<u64, mpsc::Sender<Result<Value, String>>>>,
    console: Mutex<HashMap<String, VecDeque<String>>>,
    picks: Mutex<HashMap<String, mpsc::Sender<i64>>>,
    alive: AtomicBool,
}

impl Cdp {
    fn call(&self, session: Option<&str>, method: &str, params: Value) -> Result<Value, String> {
        if !self.alive.load(Ordering::SeqCst) {
            return Err(tr!("浏览器已经关了").into());
        }
        let id = self.next.fetch_add(1, Ordering::SeqCst);
        let mut msg = json!({ "id": id, "method": method, "params": params });
        if let Some(s) = session {
            msg["sessionId"] = json!(s);
        }
        let (tx, rx) = mpsc::channel();
        lock(&self.waiting).insert(id, tx);
        let mut bytes = serde_json::to_vec(&msg).map_err(|e| e.to_string())?;
        bytes.push(0);
        {
            use std::io::Write;
            let mut w = lock(&self.writer);
            if let Err(e) = w.write_all(&bytes).and_then(|()| w.flush()) {
                lock(&self.waiting).remove(&id);
                return Err(tr!("浏览器连不上了：{e}", e = e));
            }
        }
        match rx.recv_timeout(CALL_TIMEOUT) {
            Ok(r) => r.map_err(|e| format!("{method}: {e}")),
            Err(_) => {
                lock(&self.waiting).remove(&id);
                Err(tr!("{method}: 浏览器没有回应", method = method))
            }
        }
    }

    /// 读线程：应答交给等着的调用，事件按种类记下。
    fn read_loop(self: Arc<Cdp>, mut reader: std::fs::File) {
        use std::io::Read;
        let mut buf = Vec::new();
        let mut chunk = [0u8; 64 * 1024];
        loop {
            let n = match reader.read(&mut chunk) {
                Ok(0) | Err(_) => break,
                Ok(n) => n,
            };
            buf.extend_from_slice(&chunk[..n]);
            while let Some(end) = buf.iter().position(|b| *b == 0) {
                let msg: Vec<u8> = buf.drain(..=end).collect();
                if let Ok(v) = serde_json::from_slice::<Value>(&msg[..msg.len() - 1]) {
                    self.dispatch(v);
                }
            }
        }
        self.gone();
    }

    /// 浏览器没了：等着的调用、拾取都马上知道，下一次操作重新拉起。
    fn gone(&self) {
        self.alive.store(false, Ordering::SeqCst);
        for (_, tx) in lock(&self.waiting).drain() {
            let _ = tx.send(Err(tr!("浏览器关了").into()));
        }
        // 等着拾取的：发送端丢了，那边立刻知道。
        lock(&self.picks).clear();
    }

    /// 浏览器进程退出了就当它没了：应答管道的写端可能还被别的子进程继承着（Windows 上建管道到拉起之间），
    /// 读线程等不到读完。
    fn watch_exit(self: &Arc<Self>) {
        let cdp = Arc::downgrade(self);
        let _ = std::thread::Builder::new()
            .name("berthd-browser-watch".into())
            .spawn(move || {
                loop {
                    std::thread::sleep(Duration::from_millis(500));
                    let Some(c) = cdp.upgrade() else { return };
                    if !c.alive.load(Ordering::SeqCst) {
                        return;
                    }
                    let exited = matches!(lock(&c.child).try_wait(), Ok(Some(_)));
                    if exited {
                        c.gone();
                        return;
                    }
                }
            });
    }

    fn dispatch(&self, v: Value) {
        if let Some(id) = v.get("id").and_then(Value::as_u64) {
            if let Some(tx) = lock(&self.waiting).remove(&id) {
                let r = match v.get("error") {
                    Some(e) => Err(e
                        .get("message")
                        .and_then(Value::as_str)
                        .unwrap_or("error")
                        .to_string()),
                    None => Ok(v.get("result").cloned().unwrap_or(Value::Null)),
                };
                let _ = tx.send(r);
            }
            return;
        }
        let session = v
            .get("sessionId")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let params = v.get("params").cloned().unwrap_or(Value::Null);
        match v.get("method").and_then(Value::as_str).unwrap_or("") {
            "Runtime.consoleAPICalled" => {
                let kind = params["type"].as_str().unwrap_or("log").to_string();
                let args: Vec<String> = params["args"]
                    .as_array()
                    .map(|a| a.iter().map(remote_text).collect())
                    .unwrap_or_default();
                self.log(&session, format!("[{kind}] {}", args.join(" ")));
            }
            "Runtime.exceptionThrown" => {
                let d = &params["exceptionDetails"];
                let text = d["exception"]["description"]
                    .as_str()
                    .or(d["text"].as_str())
                    .unwrap_or("exception");
                self.log(&session, format!("[exception] {text}"));
            }
            // 标签页没了（用户关了它）：等着拾取的别再等。
            "Target.detachedFromTarget" => {
                if let Some(gone) = params["sessionId"].as_str() {
                    lock(&self.picks).remove(gone);
                    lock(&self.console).remove(gone);
                }
            }
            "Overlay.inspectNodeRequested" => {
                if let Some(node) = params["backendNodeId"].as_i64()
                    && let Some(tx) = lock(&self.picks).remove(&session)
                {
                    let _ = tx.send(node);
                }
            }
            _ => {}
        }
    }

    /// 结束浏览器：先 SIGTERM（让它收拾 profile），2 秒不退再强杀。
    fn kill(&self) {
        let mut child = lock(&self.child);
        #[cfg(unix)]
        {
            // SAFETY: 只是发信号给我们自己拉起的进程。
            unsafe { libc::kill(child.id() as i32, libc::SIGTERM) };
            let deadline = Instant::now() + Duration::from_secs(2);
            while Instant::now() < deadline {
                if matches!(child.try_wait(), Ok(Some(_))) {
                    return;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
        }
        let _ = child.kill();
        let _ = child.wait();
    }

    fn log(&self, session: &str, line: String) {
        let mut all = lock(&self.console);
        let lines = all.entry(session.to_string()).or_default();
        lines.push_back(line.chars().take(2000).collect());
        while lines.len() > CONSOLE_LINES {
            lines.pop_front();
        }
    }
}

/// 控制台参数的文字：值，或者对象的描述。
fn remote_text(v: &Value) -> String {
    match v.get("value") {
        Some(Value::String(s)) => s.clone(),
        Some(x) => x.to_string(),
        None => v["description"]
            .as_str()
            .unwrap_or(v["type"].as_str().unwrap_or(""))
            .to_string(),
    }
}

#[derive(Clone)]
struct Tab {
    target: String,
    session: String,
}

/// 浏览器与各 pane 的标签页。daemon 里只有一个，按需拉起。
pub(crate) struct Browser {
    data_dir: PathBuf,
    /// 配置的浏览器路径（`[browser] path`）；空 = 自己找。
    path: Mutex<String>,
    cdp: Mutex<Option<Arc<Cdp>>>,
    tabs: Mutex<HashMap<String, Tab>>,
    /// 开标签页时拿着：同一个 pane 同时来两个操作，不开出两个标签页。
    opening: Mutex<()>,
    /// daemon 要停了：不再拉起浏览器。
    closed: AtomicBool,
}

impl Browser {
    pub(crate) fn new(data_dir: &Path) -> Browser {
        Browser {
            data_dir: data_dir.to_path_buf(),
            path: Mutex::new(String::new()),
            cdp: Mutex::new(None),
            tabs: Mutex::new(HashMap::new()),
            opening: Mutex::new(()),
            closed: AtomicBool::new(false),
        }
    }

    pub(crate) fn set_path(&self, path: &str) {
        *lock(&self.path) = path.to_string();
    }

    /// 浏览器在跑就用它，不在就拉起来。
    fn cdp(&self) -> OpResult<Arc<Cdp>> {
        if self.closed.load(Ordering::SeqCst) {
            return Err(tr!("daemon 正在停下").into());
        }
        let mut slot = lock(&self.cdp);
        if let Some(c) = slot.as_ref().filter(|c| c.alive.load(Ordering::SeqCst)) {
            return Ok(c.clone());
        }
        // 上一个死了：回收它（不留僵尸进程）。
        if let Some(old) = slot.take() {
            let mut child = lock(&old.child);
            let _ = child.kill();
            let _ = child.wait();
        }
        lock(&self.tabs).clear();
        let exe = find_browser(&lock(&self.path))?;
        let c = launch(&exe, &self.data_dir)?;
        // 拉起来的时候 daemon 开始停了：这个也关掉。
        if self.closed.load(Ordering::SeqCst) {
            c.kill();
            return Err(tr!("daemon 正在停下").into());
        }
        *slot = Some(c.clone());
        Ok(c)
    }

    /// 这个 pane 有没有开着的标签页（浏览器也还活着）。
    pub(crate) fn has_tab(&self, pane: &str) -> bool {
        let alive = lock(&self.cdp)
            .as_ref()
            .is_some_and(|c| c.alive.load(Ordering::SeqCst));
        alive && lock(&self.tabs).contains_key(pane)
    }

    /// 这个 pane 的标签页（没有就开一个）。
    fn tab(&self, pane: &str) -> OpResult<(Arc<Cdp>, Tab)> {
        let cdp = self.cdp()?;
        let _opening = lock(&self.opening);
        if let Some(t) = lock(&self.tabs).get(pane) {
            return Ok((cdp, t.clone()));
        }
        let target = cdp.call(None, "Target.createTarget", json!({ "url": "about:blank" }))?;
        let target = target["targetId"]
            .as_str()
            .ok_or(tr!("没有开出标签页"))?
            .to_string();
        let attached = cdp.call(
            None,
            "Target.attachToTarget",
            json!({ "targetId": target, "flatten": true }),
        )?;
        let session = attached["sessionId"]
            .as_str()
            .ok_or(tr!("连不上标签页"))?
            .to_string();
        for m in ["Page.enable", "Runtime.enable", "DOM.enable"] {
            cdp.call(Some(&session), m, json!({}))?;
        }
        let tab = Tab { target, session };
        self.tabs
            .lock()
            .unwrap()
            .insert(pane.to_string(), tab.clone());
        Ok((cdp, tab))
    }

    /// pane 关了：关掉它的标签页。
    pub(crate) fn close_tab(&self, pane: &str) {
        let Some(tab) = lock(&self.tabs).remove(pane) else {
            return;
        };
        self.close_target(tab);
    }

    fn close_target(&self, tab: Tab) {
        let cdp = lock(&self.cdp).clone();
        if let Some(cdp) = cdp {
            lock(&cdp.console).remove(&tab.session);
            std::thread::spawn(move || {
                let _ = cdp.call(
                    None,
                    "Target.closeTarget",
                    json!({ "targetId": tab.target }),
                );
            });
        }
    }

    /// daemon 要停了：关掉浏览器。
    /// 不等 CDP 的应答（浏览器可能卡着）：先礼后兵，最多 2 秒。正在拉起的那个看到 `closed` 自己关。
    pub(crate) fn shutdown(&self) {
        self.closed.store(true, Ordering::SeqCst);
        let Ok(mut slot) = self.cdp.try_lock() else {
            return;
        };
        if let Some(c) = slot.take() {
            c.kill();
        }
    }

    /// 做一个操作（在调用方的线程上，会阻塞）。标签页被用户关了：重开一次再做。
    pub(crate) fn run(
        &self,
        pane: &str,
        req: &term_proto::msg::BrowserRequest,
        approved: bool,
    ) -> OpResult<term_proto::msg::BrowserReply> {
        // 只认 CDP 说「标签页没了」的那两句：页面自己的脚本报 not found 不算（批准过的 eval 不能再跑一遍）。
        let gone = |e: &str| {
            e.contains("Session with given id not found") || e.contains("No target with given id")
        };
        match self.run_once(pane, req, approved) {
            Err(OpError::Failed(e)) if gone(&e) => {
                if let Some(old) = lock(&self.tabs).remove(pane) {
                    self.close_target(old);
                }
                self.run_once(pane, req, approved)
            }
            other => other,
        }
    }

    fn run_once(
        &self,
        pane: &str,
        req: &term_proto::msg::BrowserRequest,
        approved: bool,
    ) -> OpResult<term_proto::msg::BrowserReply> {
        use term_proto::msg::browser_request::Op;
        let (cdp, tab) = self.tab(pane)?;
        let s = Some(tab.session.as_str());
        let mut reply = term_proto::msg::BrowserReply::default();
        match req.op.as_ref().ok_or(tr!("空的请求"))? {
            Op::Open(url) => {
                let url = url.trim();
                let ok = ["http://", "https://", "file://", "about:"]
                    .iter()
                    .any(|p| url.starts_with(p));
                if !ok {
                    return Err(tr!("只能打开 http、https、file 与 about: 地址").into());
                }
                let r = cdp.call(s, "Page.navigate", json!({ "url": url }))?;
                if let Some(e) = r["errorText"].as_str().filter(|e| !e.is_empty()) {
                    return Err(tr!("打不开 {url}：{e}", url = url, e = e).into());
                }
                wait_loaded(&cdp, s);
            }
            Op::Snapshot(_) => reply.snapshot = snapshot(&cdp, s)?,
            Op::Click(r) => click(&cdp, s, node_of(r)?)?,
            Op::Fill(f) => fill(&cdp, s, node_of(&f.r#ref)?, &f.text, approved)?,
            Op::Press(key) => press(&cdp, s, key, approved)?,
            Op::Eval(js) => {
                if !approved {
                    return Err(OpError::NeedsApproval(eval_summary(js)));
                }
                let r = cdp.call(
                    s,
                    "Runtime.evaluate",
                    json!({ "expression": js, "returnByValue": true, "awaitPromise": true }),
                )?;
                if let Some(e) = r.get("exceptionDetails") {
                    let text = e["exception"]["description"]
                        .as_str()
                        .or(e["text"].as_str())
                        .unwrap_or("exception");
                    return Err(tr!("脚本出错：{text}", text = text).into());
                }
                reply.text = match &r["result"]["value"] {
                    Value::String(v) => v.clone(),
                    Value::Null => r["result"]["description"]
                        .as_str()
                        .unwrap_or("")
                        .to_string(),
                    v => v.to_string(),
                };
            }
            Op::Console(_) => {
                let lines: Vec<String> = cdp
                    .console
                    .lock()
                    .unwrap()
                    .get_mut(&tab.session)
                    .map(|l| l.drain(..).collect())
                    .unwrap_or_default();
                reply.text = lines.join("\n");
            }
            Op::Screenshot(path) => {
                // 不在前面的标签页不画：截图会一直等。先放到前面。
                let _ = cdp.call(
                    None,
                    "Target.activateTarget",
                    json!({ "targetId": tab.target }),
                );
                let r = cdp.call(s, "Page.captureScreenshot", json!({ "format": "png" }))?;
                let png = decode_base64(r["data"].as_str().unwrap_or(""))
                    .ok_or(tr!("截图的数据读不出来"))?;
                reply.text = self.save_png(pane, path, &png)?;
            }
            Op::Pick(_) => {
                let (text, png) = pick(&cdp, &tab)?;
                reply.picked = text;
                if !png.is_empty() {
                    reply.picked_image = self.save_png(pane, "", &png)?;
                }
            }
        }
        if let Ok(r) = cdp.call(
            s,
            "Runtime.evaluate",
            json!({ "expression": "[location.href, document.title]", "returnByValue": true }),
        ) {
            reply.url = r["result"]["value"][0].as_str().unwrap_or("").to_string();
            reply.title = r["result"]["value"][1].as_str().unwrap_or("").to_string();
        }
        if req.snapshot_after && reply.snapshot.is_empty() {
            reply.snapshot = snapshot(&cdp, s)?;
        }
        Ok(reply)
    }

    /// 存 PNG：给了路径（绝对）就存那里，否则存进 `data_dir/screenshots/`（0600）。返回路径。
    fn save_png(&self, pane: &str, path: &str, png: &[u8]) -> OpResult<String> {
        let path = match path {
            "" => {
                let dir = self.data_dir.join("screenshots");
                std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
                let ms = crate::daemon::now_unix_ms();
                dir.join(format!("{pane}-{ms}.png"))
            }
            p if Path::new(p).is_absolute() => PathBuf::from(p),
            _ => return Err(tr!("截图的路径要是绝对路径").into()),
        };
        let mut open = std::fs::OpenOptions::new();
        open.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            // 不顺着符号链接写到别处去。
            open.mode(0o600).custom_flags(libc::O_NOFOLLOW);
        }
        use std::io::Write;
        open.open(&path)
            .and_then(|mut f| f.write_all(png))
            .map_err(|e| format!("{}: {e}", path.display()))?;
        Ok(path.display().to_string())
    }
}

/// `e123` → 123（快照里的 ref 就是元素的 backendNodeId）。
fn node_of(r: &str) -> OpResult<i64> {
    r.trim()
        .strip_prefix('e')
        .and_then(|n| n.parse().ok())
        .ok_or_else(|| OpError::Failed(tr!("看不懂的 ref：{r}（快照里形如 e12）", r = r)))
}

/// 等页面加载完（最多 15 秒；超时也不算错：有的页面一直在加载）。
fn wait_loaded(cdp: &Cdp, s: Option<&str>) {
    let deadline = Instant::now() + Duration::from_secs(15);
    while Instant::now() < deadline {
        let r = cdp.call(
            s,
            "Runtime.evaluate",
            json!({ "expression": "document.readyState", "returnByValue": true }),
        );
        if r.is_ok_and(|r| r["result"]["value"] == "complete") {
            return;
        }
        std::thread::sleep(Duration::from_millis(150));
    }
}

/// 能操作的角色：给 ref。
const ACTIONABLE: &[&str] = &[
    "button",
    "link",
    "textbox",
    "searchbox",
    "checkbox",
    "radio",
    "combobox",
    "listbox",
    "option",
    "menuitem",
    "menuitemcheckbox",
    "menuitemradio",
    "tab",
    "switch",
    "slider",
    "spinbutton",
    "textarea",
];

/// 无障碍树写成缩进的几行：`- 角色 "名字" [ref=eN]`。没有名字的容器不单列一行，它的孩子提上来。
fn snapshot(cdp: &Cdp, s: Option<&str>) -> OpResult<String> {
    let tree = cdp.call(s, "Accessibility.getFullAXTree", json!({}))?;
    let nodes = tree["nodes"].as_array().cloned().unwrap_or_default();
    Ok(render_ax(&nodes))
}

pub(crate) fn render_ax(nodes: &[Value]) -> String {
    let by_id: HashMap<&str, &Value> = nodes
        .iter()
        .filter_map(|n| Some((n["nodeId"].as_str()?, n)))
        .collect();
    let mut out = Vec::new();
    // 用栈代替递归（深的页面也不会溢出）。
    let mut stack: Vec<(&Value, usize)> = nodes.first().map(|n| (n, 0)).into_iter().collect();
    while let Some((node, depth)) = stack.pop() {
        if out.len() >= SNAPSHOT_LINES {
            out.push(tr!("…（太长，截断了）").to_string());
            break;
        }
        let role = node["role"]["value"].as_str().unwrap_or("");
        let name = node["name"]["value"].as_str().unwrap_or("").trim();
        let ignored = node["ignored"].as_bool().unwrap_or(false);
        let shown = !ignored
            && match role {
                "generic" | "none" | "GenericContainer" | "InlineTextBox" | "LineBreak" => false,
                "StaticText" => !name.is_empty(),
                "RootWebArea" | "WebArea" => true,
                _ => !name.is_empty() || ACTIONABLE.contains(&role),
            };
        let child_depth = if shown { depth + 1 } else { depth };
        if shown {
            let pad = "  ".repeat(depth);
            let mut line = match role {
                "StaticText" => format!("{pad}- text: {}", one_line(name)),
                _ if name.is_empty() => format!("{pad}- {role}"),
                _ => format!("{pad}- {role} \"{}\"", one_line(name)),
            };
            if let Some(v) = node["value"]["value"].as_str().filter(|v| !v.is_empty()) {
                line.push_str(&format!(": {}", one_line(v)));
            }
            for p in node["properties"].as_array().into_iter().flatten() {
                let (pn, pv) = (p["name"].as_str().unwrap_or(""), &p["value"]["value"]);
                match (pn, pv) {
                    ("checked", Value::String(v)) if v == "true" => line.push_str(" [checked]"),
                    ("checked", Value::Bool(true)) => line.push_str(" [checked]"),
                    ("disabled", Value::Bool(true)) => line.push_str(" [disabled]"),
                    _ => {}
                }
            }
            if ACTIONABLE.contains(&role)
                && let Some(id) = node["backendDOMNodeId"].as_i64()
            {
                line.push_str(&format!(" [ref=e{id}]"));
            }
            out.push(line);
        }
        let kids: Vec<&Value> = node["childIds"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|c| by_id.get(c.as_str()?).copied())
            .collect();
        for k in kids.into_iter().rev() {
            stack.push((k, child_depth));
        }
    }
    out.join("\n")
}

fn one_line(s: &str) -> String {
    let s: String = s
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(200)
        .collect();
    s.replace('"', "\\\"")
}

/// 元素的中心（视口坐标）：先滚到看得见。
fn center(cdp: &Cdp, s: Option<&str>, node: i64) -> OpResult<(f64, f64)> {
    let _ = cdp.call(
        s,
        "DOM.scrollIntoViewIfNeeded",
        json!({ "backendNodeId": node }),
    );
    let m = cdp.call(s, "DOM.getBoxModel", json!({ "backendNodeId": node }))?;
    let q: Vec<f64> = m["model"]["content"]
        .as_array()
        .ok_or(tr!("这个元素没有位置（看不见）"))?
        .iter()
        .filter_map(Value::as_f64)
        .collect();
    if q.len() < 8 {
        return Err(tr!("这个元素没有位置（看不见）").into());
    }
    let x = (q[0] + q[2] + q[4] + q[6]) / 4.0;
    let y = (q[1] + q[3] + q[5] + q[7]) / 4.0;
    Ok((x, y))
}

fn click(cdp: &Cdp, s: Option<&str>, node: i64) -> OpResult<()> {
    let (x, y) = center(cdp, s, node)?;
    for (kind, buttons) in [("mouseMoved", 0), ("mousePressed", 1), ("mouseReleased", 0)] {
        let mut ev = json!({ "type": kind, "x": x, "y": y, "buttons": buttons });
        if kind != "mouseMoved" {
            ev["button"] = json!("left");
            ev["clickCount"] = json!(1);
        }
        cdp.call(s, "Input.dispatchMouseEvent", ev)?;
    }
    Ok(())
}

/// 填写：清空、聚焦、像打字一样输入。密码框要批准。
fn fill(cdp: &Cdp, s: Option<&str>, node: i64, text: &str, approved: bool) -> OpResult<()> {
    let obj = cdp.call(s, "DOM.resolveNode", json!({ "backendNodeId": node }))?;
    let id = obj["object"]["objectId"]
        .as_str()
        .ok_or(tr!("找不到这个元素"))?
        .to_string();
    let call = |f: &str| {
        cdp.call(
            s,
            "Runtime.callFunctionOn",
            json!({ "objectId": id, "functionDeclaration": f, "returnByValue": true }),
        )
    };
    call(
        "function(){this.focus(); if ('value' in this) { this.value=''; this.dispatchEvent(new Event('input',{bubbles:true})); } else if (this.isContentEditable) { this.textContent=''; }}",
    )?;
    // 字落在哪里看的是焦点，不是 ref 指的元素（它可能接不了焦点，焦点还留在密码框里）：打字之前看焦点。
    if !approved && secret_focused(cdp, s)? {
        return Err(OpError::NeedsApproval(tr!("往网页的密码框里填字").into()));
    }
    cdp.call(s, "Input.insertText", json!({ "text": text }))?;
    Ok(())
}

/// 焦点在密码框里（往下进 shadow root 与同源的 iframe；进不去的跨源 iframe 也算：看不见里面是什么）。
fn secret_focused(cdp: &Cdp, s: Option<&str>) -> OpResult<bool> {
    const JS: &str = "(function(){let e=document.activeElement;for(let i=0;i<32&&e;i++){if(e.shadowRoot&&e.shadowRoot.activeElement){e=e.shadowRoot.activeElement;continue;}if(e.tagName==='IFRAME'||e.tagName==='FRAME'){let d=null;try{d=e.contentDocument;}catch(_){}if(!d)return true;e=d.activeElement;continue;}break;}return !!e&&(e.type||'').toLowerCase()==='password';})()";
    let r = cdp.call(
        s,
        "Runtime.evaluate",
        json!({ "expression": JS, "returnByValue": true }),
    )?;
    Ok(r["result"]["value"].as_bool().unwrap_or(true))
}

/// 批准卡片上的说明：整段脚本；太长时写明总长度，给开头与结尾（中间省掉的也会运行）。
fn eval_summary(js: &str) -> String {
    let n = js.chars().count();
    if n <= 1500 {
        return tr!("在网页里运行 JavaScript：\n{js}", js = js);
    }
    let head: String = js.chars().take(1000).collect();
    let tail: String = js.chars().skip(n - 400).collect();
    tr!(
        "在网页里运行 JavaScript（共 {n} 字，中间省掉的也会运行）：\n{head}\n…\n{tail}",
        n = n,
        head = head,
        tail = tail
    )
}

fn press(cdp: &Cdp, s: Option<&str>, key: &str, approved: bool) -> OpResult<()> {
    // 打出字来的键（一个字、空格）：焦点在密码框里也要批准，不然一个字一个字地按就绕过了。
    let types = key == "Space" || key.chars().count() == 1;
    if types && !approved && secret_focused(cdp, s)? {
        return Err(OpError::NeedsApproval(tr!("往网页的密码框里按键").into()));
    }
    let (key, code, vk, text) = match key {
        "Enter" => ("Enter", "Enter", 13, "\r"),
        "Tab" => ("Tab", "Tab", 9, ""),
        "Escape" | "Esc" => ("Escape", "Escape", 27, ""),
        "Backspace" => ("Backspace", "Backspace", 8, ""),
        "Delete" => ("Delete", "Delete", 46, ""),
        "Space" => (" ", "Space", 32, " "),
        "ArrowUp" | "Up" => ("ArrowUp", "ArrowUp", 38, ""),
        "ArrowDown" | "Down" => ("ArrowDown", "ArrowDown", 40, ""),
        "ArrowLeft" | "Left" => ("ArrowLeft", "ArrowLeft", 37, ""),
        "ArrowRight" | "Right" => ("ArrowRight", "ArrowRight", 39, ""),
        "Home" => ("Home", "Home", 36, ""),
        "End" => ("End", "End", 35, ""),
        "PageUp" => ("PageUp", "PageUp", 33, ""),
        "PageDown" => ("PageDown", "PageDown", 34, ""),
        k if k.chars().count() == 1 => {
            cdp.call(s, "Input.insertText", json!({ "text": k }))?;
            return Ok(());
        }
        k => return Err(tr!("不认识的键：{k}", k = k).into()),
    };
    let mut down =
        json!({ "type": "keyDown", "key": key, "code": code, "windowsVirtualKeyCode": vk });
    if !text.is_empty() {
        down["text"] = json!(text);
    }
    cdp.call(s, "Input.dispatchKeyEvent", down)?;
    cdp.call(
        s,
        "Input.dispatchKeyEvent",
        json!({ "type": "keyUp", "key": key, "code": code, "windowsVirtualKeyCode": vk }),
    )?;
    Ok(())
}

/// Design Mode：标签页放到前面、进检查模式，等用户点一个元素；返回批注正文与元素截图。
fn pick(cdp: &Arc<Cdp>, tab: &Tab) -> OpResult<(String, Vec<u8>)> {
    let s = Some(tab.session.as_str());
    let _ = cdp.call(
        None,
        "Target.activateTarget",
        json!({ "targetId": tab.target }),
    );
    cdp.call(s, "Overlay.enable", json!({}))?;
    let (tx, rx) = mpsc::channel();
    {
        let mut picks = lock(&cdp.picks);
        if picks.contains_key(&tab.session) {
            return Err(tr!("这个标签页已经在等拾取了").into());
        }
        picks.insert(tab.session.clone(), tx);
    }
    cdp.call(
        s,
        "Overlay.setInspectMode",
        json!({
            "mode": "searchForNode",
            "highlightConfig": {
                "showInfo": true,
                "contentColor": { "r": 111, "g": 168, "b": 220, "a": 0.5 },
                "borderColor": { "r": 25, "g": 113, "b": 194, "a": 1 }
            }
        }),
    )?;
    let node = rx.recv_timeout(PICK_TIMEOUT);
    lock(&cdp.picks).remove(&tab.session);
    let _ = cdp.call(
        s,
        "Overlay.setInspectMode",
        json!({ "mode": "none", "highlightConfig": {} }),
    );
    let node = node.map_err(|e| match e {
        mpsc::RecvTimeoutError::Timeout => tr!("5 分钟里没有点任何元素"),
        mpsc::RecvTimeoutError::Disconnected => tr!("标签页或浏览器关了"),
    })?;
    let html = cdp.call(s, "DOM.getOuterHTML", json!({ "backendNodeId": node }))?;
    let html = html["outerHTML"].as_str().unwrap_or("").to_string();
    let pushed = cdp.call(
        s,
        "DOM.pushNodesByBackendIdsToFrontend",
        json!({ "backendNodeIds": [node] }),
    )?;
    let mut css = Vec::new();
    if let Some(id) = pushed["nodeIds"][0].as_i64() {
        let _ = cdp.call(s, "CSS.enable", json!({}));
        if let Ok(st) = cdp.call(s, "CSS.getComputedStyleForNode", json!({ "nodeId": id })) {
            for p in st["computedStyle"].as_array().into_iter().flatten() {
                if let (Some(n), Some(v)) = (p["name"].as_str(), p["value"].as_str()) {
                    css.push((n.to_string(), v.to_string()));
                }
            }
        }
    }
    let url = cdp
        .call(
            s,
            "Runtime.evaluate",
            json!({ "expression": "location.href", "returnByValue": true }),
        )
        .ok()
        .and_then(|r| r["result"]["value"].as_str().map(str::to_string))
        .unwrap_or_default();
    // 元素截图：按它的边框框出来（截不到就不附）。
    let png = cdp
        .call(s, "DOM.getBoxModel", json!({ "backendNodeId": node }))
        .ok()
        .and_then(|m| {
            let q: Vec<f64> = m["model"]["border"]
                .as_array()?
                .iter()
                .filter_map(Value::as_f64)
                .collect();
            let xs = [q.first()?, q.get(2)?, q.get(4)?, q.get(6)?];
            let ys = [q.get(1)?, q.get(3)?, q.get(5)?, q.get(7)?];
            let (x0, x1) = (xs.iter().fold(f64::MAX, |a, b| a.min(**b)), xs.iter().fold(f64::MIN, |a, b| a.max(**b)));
            let (y0, y1) = (ys.iter().fold(f64::MAX, |a, b| a.min(**b)), ys.iter().fold(f64::MIN, |a, b| a.max(**b)));
            let clip = json!({ "x": x0, "y": y0, "width": (x1 - x0).max(1.0), "height": (y1 - y0).max(1.0), "scale": 1 });
            let r = cdp
                .call(s, "Page.captureScreenshot", json!({ "format": "png", "clip": clip, "captureBeyondViewport": true }))
                .ok()?;
            decode_base64(r["data"].as_str()?)
        })
        .unwrap_or_default();
    // 源码位置：框架的开发模式在元素上留的（找不到就不写）。
    let source = cdp
        .call(s, "DOM.resolveNode", json!({ "backendNodeId": node }))
        .ok()
        .and_then(|r| r["object"]["objectId"].as_str().map(str::to_string))
        .and_then(|object| {
            cdp.call(
                s,
                "Runtime.callFunctionOn",
                json!({ "objectId": object, "functionDeclaration": SOURCE_JS, "returnByValue": true }),
            )
            .ok()
        })
        .and_then(|r| source_of(&r["result"]["value"]));
    Ok((assemble(&url, &html, &css, source.as_deref()), png))
}

/// 在拾到的元素与它的祖先上找框架开发模式留的源码位置：React（18 及以前的 `_debugSource`；
/// 19 只有组件名）、Vue（`__file`）、Svelte（`__svelte_meta`）、构建插件加的 `data-inspector-*` / `data-source-*`。
// shortcut: 不解 source map；React 19 只给组件名。要行号时用框架的开发插件（会加 data 属性）。
const SOURCE_JS: &str = r#"function () {
  let component = null;
  for (let el = this, depth = 0; el && depth < 40; el = el.parentElement, depth++) {
    const d = el.dataset || {};
    const file = d.inspectorRelativePath || d.sourceFile || d.sourcePath;
    if (file) return { file, line: +(d.inspectorLine || d.sourceLine) || 0, column: +(d.inspectorColumn || d.sourceColumn) || 0, via: "data" };
    const sv = el.__svelte_meta && el.__svelte_meta.loc;
    if (sv && sv.file) return { file: sv.file, line: sv.line || 0, column: (sv.column || 0) + 1, via: "svelte" };
    const vc = el.__vueParentComponent;
    if (vc && vc.type && vc.type.__file) return { file: vc.type.__file, line: 0, column: 0, via: "vue" };
    if (el.__vue__ && el.__vue__.$options && el.__vue__.$options.__file) return { file: el.__vue__.$options.__file, line: 0, column: 0, via: "vue" };
    const key = Object.keys(el).find(k => k.startsWith("__reactFiber$") || k.startsWith("__reactInternalInstance$"));
    if (key) {
      for (let f = el[key]; f; f = f.return) {
        const s = f._debugSource;
        if (s && s.fileName) return { file: s.fileName, line: s.lineNumber || 0, column: s.columnNumber || 0, via: "react" };
        const t = f.type;
        if (!component && typeof t === "function" && (t.displayName || t.name)) component = t.displayName || t.name;
      }
    }
  }
  return component ? { component, via: "react" } : null;
}"#;

/// 页面给的源码位置写成一行：`文件:行:列（框架）`，或只有组件名。页面不可信：去掉控制字符、截短。
fn source_of(v: &Value) -> Option<String> {
    let clean = |s: &str, max: usize| -> String {
        s.chars().filter(|c| !c.is_control()).take(max).collect()
    };
    let via = clean(v["via"].as_str().unwrap_or(""), 20);
    if let Some(file) = v["file"].as_str().filter(|f| !f.is_empty()) {
        let mut out = clean(file, 300);
        if let Some(line) = v["line"].as_u64().filter(|l| *l > 0) {
            out.push_str(&format!(":{line}"));
            if let Some(col) = v["column"].as_u64().filter(|c| *c > 0) {
                out.push_str(&format!(":{col}"));
            }
        }
        return Some(format!("{out}（{via}）"));
    }
    let component = v["component"].as_str().filter(|c| !c.is_empty())?;
    Some(format!("{}（{via}）", clean(component, 80)))
}

/// 拾取到的元素写成给 agent 的批注：源码位置（有的话）、地址、HTML 片段（截断）、不是默认值的几项样式。
pub(crate) fn assemble(
    url: &str,
    html: &str,
    css: &[(String, String)],
    source: Option<&str>,
) -> String {
    let cut = html.chars().count() > PICKED_HTML;
    let mut html: String = html.chars().take(PICKED_HTML).collect();
    if cut {
        html.push_str(tr!("\n…（截断了）"));
    }
    let styles: Vec<String> = css
        .iter()
        .filter(|(n, v)| interesting(n, v))
        .map(|(n, v)| format!("{n}: {v}"))
        .collect();
    let mut out = match source {
        Some(src) => tr!("源码：{src}\n", src = src).to_string(),
        None => String::new(),
    };
    out.push_str(&tr!(
        "网页元素（{url}）：\n```html\n{html}\n```\n",
        url = url,
        html = html
    ));
    if !styles.is_empty() {
        out.push_str(&tr!("样式：\n{v}\n", v = styles.join("\n")));
    }
    out
}

/// 值得写进批注的样式：布局、尺寸、间距、颜色、字体、边框，并且不是常见的默认值。
fn interesting(name: &str, value: &str) -> bool {
    const KEEP: &[&str] = &[
        "display",
        "position",
        "top",
        "right",
        "bottom",
        "left",
        "width",
        "height",
        "margin-top",
        "margin-right",
        "margin-bottom",
        "margin-left",
        "padding-top",
        "padding-right",
        "padding-bottom",
        "padding-left",
        "color",
        "background-color",
        "background-image",
        "font-family",
        "font-size",
        "font-weight",
        "line-height",
        "text-align",
        "border-top-width",
        "border-top-style",
        "border-top-color",
        "border-radius",
        "border-top-left-radius",
        "box-shadow",
        "opacity",
        "z-index",
        "flex-direction",
        "justify-content",
        "align-items",
        "gap",
        "grid-template-columns",
        "overflow-x",
        "overflow-y",
    ];
    const DEFAULTS: &[&str] = &[
        "auto",
        "none",
        "normal",
        "0px",
        "static",
        "visible",
        "rgba(0, 0, 0, 0)",
        "1",
        "start",
        "row",
    ];
    KEEP.contains(&name) && !DEFAULTS.contains(&value)
}

fn decode_base64(s: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(s.len() * 3 / 4);
    let (mut bits, mut n) = (0u32, 0);
    for c in s.bytes().filter(|c| !c.is_ascii_whitespace()) {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' => break,
            _ => return None,
        };
        bits = (bits << 6) | u32::from(v);
        n += 6;
        if n >= 8 {
            n -= 8;
            out.push((bits >> n) as u8);
        }
    }
    Some(out)
}

/// 找浏览器：配置的路径 → `BERTH_BROWSER` → 各平台常见的位置。
fn find_browser(configured: &str) -> OpResult<PathBuf> {
    let env = std::env::var("BERTH_BROWSER").unwrap_or_default();
    for p in [configured, env.as_str()] {
        if !p.is_empty() {
            let p = PathBuf::from(p);
            return match p.is_file() {
                true => Ok(p),
                false => Err(tr!("配置的浏览器不存在：{p}", p = p.display()).into()),
            };
        }
    }
    let mut candidates: Vec<PathBuf> = Vec::new();
    if cfg!(target_os = "macos") {
        let apps = [
            ("Google Chrome", "Google Chrome"),
            ("Microsoft Edge", "Microsoft Edge"),
            ("Chromium", "Chromium"),
            ("Brave Browser", "Brave Browser"),
        ];
        let home = std::env::var_os("HOME").map(PathBuf::from);
        for (app, exe) in apps {
            let rel = format!("{app}.app/Contents/MacOS/{exe}");
            candidates.push(Path::new("/Applications").join(&rel));
            if let Some(h) = &home {
                candidates.push(h.join("Applications").join(&rel));
            }
        }
    } else if cfg!(windows) {
        let roots: Vec<PathBuf> = ["ProgramFiles", "ProgramFiles(x86)", "LOCALAPPDATA"]
            .iter()
            .filter_map(|v| std::env::var_os(v).map(PathBuf::from))
            .collect();
        let rels = [
            r"Google\Chrome\Application\chrome.exe",
            r"Microsoft\Edge\Application\msedge.exe",
            r"Chromium\Application\chrome.exe",
            r"BraveSoftware\Brave-Browser\Application\brave.exe",
        ];
        for root in &roots {
            for rel in rels {
                candidates.push(root.join(rel));
            }
        }
    } else {
        let names = [
            "google-chrome",
            "google-chrome-stable",
            "microsoft-edge",
            "microsoft-edge-stable",
            "chromium",
            "chromium-browser",
            "brave-browser",
        ];
        let path = std::env::var_os("PATH").unwrap_or_default();
        for name in names {
            for dir in std::env::split_paths(&path) {
                candidates.push(dir.join(name));
            }
        }
    }
    candidates
        .into_iter()
        .find(|p| p.is_file())
        .ok_or_else(|| {
            OpError::Failed(
                tr!("找不到 Chromium 系浏览器（Chrome、Edge、Chromium、Brave）：装一个，或者在 config.toml 的 [browser] 写 path").into(),
            )
        })
}

#[cfg(not(any(unix, windows)))]
fn launch(_exe: &Path, _data_dir: &Path) -> OpResult<Arc<Cdp>> {
    Err(tr!("这个平台上还不支持 berth browser").into())
}

/// Windows：两条匿名管道，浏览器那一端可以继承，用 `--remote-debugging-io-pipes` 告诉它句柄的值。
// shortcut: 两个句柄可继承的那一小会儿，daemon 同时起的别的进程也会继承到（与 macOS 建管道的空当同类）；
// 没有清理上一个 daemon 留下的浏览器（Chromium 在 Windows 上用命名互斥量，不是锁文件）。
#[cfg(windows)]
fn launch(exe: &Path, data_dir: &Path) -> OpResult<Arc<Cdp>> {
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle, RawHandle};
    use std::os::windows::process::CommandExt;
    use windows_sys::Win32::Foundation::{HANDLE, HANDLE_FLAG_INHERIT, SetHandleInformation};
    use windows_sys::Win32::Security::SECURITY_ATTRIBUTES;
    use windows_sys::Win32::System::Pipes::CreatePipe;
    let profile = data_dir.join("browser-profile");
    std::fs::create_dir_all(&profile).map_err(|e| e.to_string())?;
    // (读端, 写端)；`child_reads`：读端给浏览器（写端不继承），否则写端给浏览器。
    let pipe = |child_reads: bool| -> OpResult<(OwnedHandle, OwnedHandle)> {
        let sa = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: std::ptr::null_mut(),
            bInheritHandle: 1,
        };
        let (mut r, mut w): (HANDLE, HANDLE) = (std::ptr::null_mut(), std::ptr::null_mut());
        // SAFETY: 两个输出指针有效；成功后句柄归我们所有。
        if unsafe { CreatePipe(&mut r, &mut w, &sa, 0) } == 0 {
            return Err(std::io::Error::last_os_error().to_string().into());
        }
        // SAFETY: 刚建的句柄。
        let (r, w) = unsafe {
            (
                OwnedHandle::from_raw_handle(r as RawHandle),
                OwnedHandle::from_raw_handle(w as RawHandle),
            )
        };
        // 我们这一端不让子进程继承（拿到就能绕开批准直接发 CDP）。
        let ours = if child_reads { &w } else { &r };
        // SAFETY: 有效的句柄。
        unsafe { SetHandleInformation(ours.as_raw_handle() as HANDLE, HANDLE_FLAG_INHERIT, 0) };
        Ok((r, w))
    };
    // 命令：我们写 cmd_w，浏览器读 cmd_r；应答：浏览器写 resp_w，我们读 resp_r。
    let (cmd_r, cmd_w) = pipe(true)?;
    let (resp_r, resp_w) = pipe(false)?;
    let mut cmd = std::process::Command::new(exe);
    cmd.arg(format!(
        "--remote-debugging-io-pipes={},{}",
        cmd_r.as_raw_handle() as usize,
        resp_w.as_raw_handle() as usize
    ))
    .arg(format!("--user-data-dir={}", profile.display()))
    .args([
        "--no-first-run",
        "--no-default-browser-check",
        "--disable-default-apps",
        "about:blank",
    ])
    .stdin(std::process::Stdio::null())
    .stdout(std::process::Stdio::null())
    .stderr(std::process::Stdio::null())
    // 不弹控制台窗口。
    .creation_flags(0x0800_0000);
    if std::env::var_os("BERTH_BROWSER_HEADLESS").is_some() {
        cmd.arg("--headless=new");
    }
    let spawned = cmd.spawn();
    // 浏览器那一端它已经继承了，这里关掉自己的那份。
    drop((cmd_r, resp_w));
    let child = spawned.map_err(|e| tr!("拉不起浏览器 {exe}：{e}", exe = exe.display(), e = e))?;
    let (writer, reader) = (std::fs::File::from(cmd_w), std::fs::File::from(resp_r));
    start(child, writer, reader)
}

/// 上一个 daemon 没来得及关的浏览器（daemon 被强行结束时，浏览器不跟着退）：profile 里的 `SingletonLock`
/// 记着它（「主机名-pid」）。不结束它，新起的浏览器会把这个 profile 交给它、自己退出，管道就连不上了。
/// 这个 profile 只有 Berth 用；进程名对得上 Chromium 系才动它（pid 可能早给了别的程序）。
#[cfg(unix)]
fn stop_stale(profile: &Path) {
    let lock_file = profile.join("SingletonLock");
    let Ok(target) = std::fs::read_link(&lock_file) else {
        return;
    };
    let target = target.to_string_lossy().into_owned();
    // 「主机名-pid」：主机名里也可能有连字符，pid 在最后一个之后。
    let Some((host, pid)) = target.rsplit_once('-') else {
        return;
    };
    let pid = pid.parse::<i32>().ok().filter(|p| *p > 1);
    let ours = pid.filter(|pid| host == this_host() && runs_profile(*pid, profile));
    match ours {
        Some(pid) => {
            log::info!("browser: stopping the one a previous daemon left (pid {pid})");
            // SAFETY: 只是发信号；上面核对过是用这个 profile 的浏览器。
            unsafe { libc::kill(pid, libc::SIGTERM) };
            let deadline = Instant::now() + Duration::from_secs(3);
            // SAFETY: 信号 0 只查在不在。
            while Instant::now() < deadline && unsafe { libc::kill(pid, 0) } == 0 {
                std::thread::sleep(Duration::from_millis(50));
            }
            // SAFETY: 同上。
            if unsafe { libc::kill(pid, 0) } == 0 {
                unsafe { libc::kill(pid, libc::SIGKILL) };
            }
        }
        // 不是我们的（进程早没了、pid 给了别人、别的机器上的）：只把留下的锁删掉，不碰进程。
        None => {
            for f in ["SingletonLock", "SingletonSocket", "SingletonCookie"] {
                let _ = std::fs::remove_file(profile.join(f));
            }
        }
    }
}

#[cfg(unix)]
fn this_host() -> String {
    let mut buf = [0u8; 256];
    // SAFETY: buf 够大，gethostname 写不过它的长度。
    if unsafe { libc::gethostname(buf.as_mut_ptr().cast(), buf.len()) } != 0 {
        return String::new();
    }
    let end = buf.iter().position(|b| *b == 0).unwrap_or(buf.len());
    String::from_utf8_lossy(&buf[..end]).into_owned()
}

/// 这个进程的命令行里有 `--user-data-dir=<profile>`（`ps` 在 macOS 与 Linux 上都有）。
#[cfg(unix)]
fn runs_profile(pid: i32, profile: &Path) -> bool {
    let out = std::process::Command::new("ps")
        .args(["-ww", "-o", "command=", "-p", &pid.to_string()])
        .output();
    let want = format!("--user-data-dir={}", profile.display());
    out.is_ok_and(|o| String::from_utf8_lossy(&o.stdout).contains(&want))
}

/// 拉起浏览器：专用 profile、fd 3 / 4 两条管道。`BERTH_BROWSER_HEADLESS=1`（测试）不开窗口。
#[cfg(unix)]
fn launch(exe: &Path, data_dir: &Path) -> OpResult<Arc<Cdp>> {
    use std::os::fd::{FromRawFd, RawFd};
    use std::os::unix::process::CommandExt;
    let profile = data_dir.join("browser-profile");
    std::fs::create_dir_all(&profile).map_err(|e| e.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&profile, std::fs::Permissions::from_mode(0o700));
    }
    stop_stale(&profile);
    let close = |fds: &[RawFd]| {
        for fd in fds {
            // SAFETY: 我们自己建的描述符，关一次。
            unsafe { libc::close(*fd) };
        }
    };
    // 建的时候就带 CLOEXEC（Linux 用 pipe2，一步到位）：别的线程这时 fork 出来的 pane 进程拿不到命令管道
    // （拿到就能绕开批准直接发 CDP）。macOS 没有 pipe2：建完马上设，中间有极短的空当。
    let pipe = || -> OpResult<(RawFd, RawFd)> {
        let mut fds = [0; 2];
        #[cfg(target_os = "linux")]
        // SAFETY: fds 是两个 int 的数组。
        let made = unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) };
        #[cfg(not(target_os = "linux"))]
        // SAFETY: 同上；建完马上设 CLOEXEC。
        let made = unsafe {
            let r = libc::pipe(fds.as_mut_ptr());
            if r == 0 {
                for fd in fds {
                    libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC);
                }
            }
            r
        };
        if made != 0 {
            return Err(std::io::Error::last_os_error().to_string().into());
        }
        Ok((fds[0], fds[1]))
    };
    // 命令：我们写 cmd_w，浏览器从 fd 3（cmd_r）读；应答：浏览器写 fd 4（resp_w），我们读 resp_r。
    let (cmd_r, cmd_w) = pipe()?;
    let (resp_r, resp_w) = match pipe() {
        Ok(p) => p,
        Err(e) => {
            close(&[cmd_r, cmd_w]);
            return Err(e);
        }
    };
    let mut cmd = std::process::Command::new(exe);
    cmd.arg("--remote-debugging-pipe")
        .arg(format!("--user-data-dir={}", profile.display()))
        .args([
            "--no-first-run",
            "--no-default-browser-check",
            "--disable-default-apps",
            "about:blank",
        ])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    if std::env::var_os("BERTH_BROWSER_HEADLESS").is_some() {
        cmd.arg("--headless=new");
    }
    // SAFETY: fork 之后、exec 之前只调 async-signal-safe 的 fcntl / dup2。先把两端都挪到 4 以上，再放到 3、4：
    // 不然其中一个本来就是 3 或 4 时会被另一个盖掉，或者 dup2 到自己时 CLOEXEC 还在。
    unsafe {
        cmd.pre_exec(move || {
            let a = libc::fcntl(cmd_r, libc::F_DUPFD, 5);
            let b = libc::fcntl(resp_w, libc::F_DUPFD, 5);
            if a < 0 || b < 0 || libc::dup2(a, 3) < 0 || libc::dup2(b, 4) < 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let spawned = cmd.spawn();
    // 浏览器那一端在子进程里已经 dup 过了，这里关掉自己的那份。
    close(&[cmd_r, resp_w]);
    let child = match spawned {
        Ok(c) => c,
        Err(e) => {
            close(&[cmd_w, resp_r]);
            return Err(tr!("拉不起浏览器 {exe}：{e}", exe = exe.display(), e = e).into());
        }
    };
    // SAFETY: 这两个描述符归我们，交给 File 管。
    let (writer, reader) = unsafe {
        (
            std::fs::File::from_raw_fd(cmd_w),
            std::fs::File::from_raw_fd(resp_r),
        )
    };
    start(child, writer, reader)
}

/// 浏览器起来了：开读线程，问一次版本（第一次启动建 profile 要一会儿）。起不来就别留着它。
#[cfg(any(unix, windows))]
fn start(child: Child, writer: std::fs::File, reader: std::fs::File) -> OpResult<Arc<Cdp>> {
    let cdp = Arc::new(Cdp {
        child: Mutex::new(child),
        writer: Mutex::new(writer),
        next: AtomicU64::new(1),
        waiting: Mutex::new(HashMap::new()),
        console: Mutex::new(HashMap::new()),
        picks: Mutex::new(HashMap::new()),
        alive: AtomicBool::new(true),
    });
    cdp.watch_exit();
    let r = cdp.clone();
    let started = std::thread::Builder::new()
        .name("berthd-browser".into())
        .spawn(move || r.read_loop(reader))
        .map_err(|e| e.to_string());
    // 浏览器起来了才回应：问一次版本（第一次启动建 profile 要一会儿）。起不来就别留着它。
    if let Err(e) = started.and_then(|_| cdp.call(None, "Browser.getVersion", json!({}))) {
        cdp.alive.store(false, Ordering::SeqCst);
        cdp.kill();
        return Err(e.into());
    }
    Ok(cdp)
}

/// 要用户批准的浏览器操作，挂在 Feed 请求上（`Parsed.event` 是这个）。
pub(crate) const FEED_EVENT: &str = "berth-browser";
/// 同时最多几个浏览器操作（每个一个线程）。
const MAX_OPS: usize = 8;

/// 等批准的操作：批准了用它再做一遍。
pub(crate) struct Waiting {
    pub conn: u64,
    pub req_id: u64,
    pub pane: String,
    pub req: term_proto::msg::BrowserRequest,
    /// 发请求的进程所在的 pane（不在 pane 里：None）。它不能自己批准。
    pub from: Option<String>,
}

impl crate::daemon::Daemon {
    pub(crate) fn on_browser(
        &mut self,
        conn: u64,
        req_id: u64,
        b: term_proto::msg::BrowserRequest,
    ) -> Option<term_proto::msg::response::Resp> {
        use term_proto::msg::Reason;
        let pane = match b.pane.as_str() {
            "" => match self.caller_pane(conn) {
                Some(p) => p,
                None => {
                    return Some(self.reject(
                        req_id,
                        Reason::Invalid,
                        tr!("要指定 --pane（或者在 Berth 的 pane 里运行）"),
                    ));
                }
            },
            p => match self.find(p) {
                Ok(p) => p,
                Err((reason, message)) => return Some(self.reject(req_id, reason, message)),
            },
        };
        if b.op.is_none() {
            return Some(self.reject(req_id, Reason::Invalid, tr!("空的请求")));
        }
        let from = self.caller_pane(conn);
        self.browser_run(conn, req_id, pane, b, false, from)
    }

    fn browser_run(
        &mut self,
        conn: u64,
        req_id: u64,
        pane: String,
        req: term_proto::msg::BrowserRequest,
        approved: bool,
        from: Option<String>,
    ) -> Option<term_proto::msg::response::Resp> {
        use term_proto::msg::Reason;
        if self.browser_ops >= MAX_OPS {
            return Some(self.reject(req_id, Reason::Busy, tr!("浏览器还有几个操作没做完")));
        }
        self.browser_ops += 1;
        self.browser.set_path(&self.config.browser_path);
        let browser = self.browser.clone();
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            // 操作里 panic 了也要回一句、把计数还回去（不然 CLI 白等、名额越来越少）。
            let run = std::panic::AssertUnwindSafe(|| browser.run(&pane, &req, approved));
            let result = std::panic::catch_unwind(run)
                .unwrap_or_else(|_| Err(OpError::Failed(tr!("浏览器操作出了内部错误").into())));
            let done: crate::daemon::Cont = Box::new(move |d: &mut crate::daemon::Daemon| {
                d.browser_ops -= 1;
                d.browser_done(conn, req_id, pane, req, result, from);
            });
            let _ = tx.send(crate::daemon::ToDaemon::Continue(done));
        });
        None
    }

    fn browser_done(
        &mut self,
        conn: u64,
        req_id: u64,
        pane: String,
        req: term_proto::msg::BrowserRequest,
        result: OpResult<term_proto::msg::BrowserReply>,
        from: Option<String>,
    ) {
        use term_proto::msg::{Reason, response};
        let resp = match result {
            Ok(r) => {
                // 侧栏里写着这个 pane 的标签页在哪个地址（有它才有「拾取」）。
                if !r.url.is_empty() && self.state.pane(&pane).is_some_and(|p| p.browser != r.url) {
                    let url = r.url.clone();
                    self.update(&pane, |p| p.browser = url);
                }
                response::Resp::Browser(r)
            }
            Err(OpError::Failed(e)) => {
                // 标签页或浏览器没了：侧栏里那一行（和它的「拾取」）也去掉。
                if !self.browser.has_tab(&pane)
                    && self
                        .state
                        .pane(&pane)
                        .is_some_and(|p| !p.browser.is_empty())
                {
                    self.update(&pane, |p| p.browser.clear());
                }
                self.reject(req_id, Reason::Invalid, e)
            }
            Err(OpError::NeedsApproval(summary)) => {
                // 交给用户：窗口里弹 Feed 卡片（或者 `berth feed answer`），答了再接着做。
                let id = self.browser_feed(conn, req_id, &pane, summary);
                self.browser_waiting.insert(
                    id,
                    Waiting {
                        conn,
                        req_id,
                        pane,
                        req,
                        from,
                    },
                );
                return;
            }
        };
        self.send(
            conn,
            term_proto::frame_msg::Frame::Response(term_proto::msg::Response {
                req_id,
                resp: Some(resp),
            }),
        );
    }

    /// 用户答了一个浏览器操作的批准请求。
    pub(crate) fn browser_answered(&mut self, feed: u64, allowed: bool) {
        let Some(w) = self.browser_waiting.remove(&feed) else {
            return;
        };
        if !self.conns.contains_key(&w.conn) {
            return;
        }
        let resp = match allowed {
            true => self.browser_run(w.conn, w.req_id, w.pane, w.req, true, w.from),
            false => Some(self.reject(
                w.req_id,
                term_proto::msg::Reason::Invalid,
                tr!("用户没有批准"),
            )),
        };
        if let Some(resp) = resp {
            self.send(
                w.conn,
                term_proto::frame_msg::Frame::Response(term_proto::msg::Response {
                    req_id: w.req_id,
                    resp: Some(resp),
                }),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_accessibility_tree_becomes_lines_with_refs() {
        let nodes = json!([
            { "nodeId": "1", "role": { "value": "RootWebArea" }, "name": { "value": "Demo" }, "childIds": ["2", "5"] },
            { "nodeId": "2", "role": { "value": "generic" }, "childIds": ["3", "4"] },
            { "nodeId": "3", "role": { "value": "button" }, "name": { "value": "Go \"now\"" }, "backendDOMNodeId": 12, "childIds": [] },
            { "nodeId": "4", "role": { "value": "textbox" }, "name": { "value": "Name" }, "value": { "value": "ann" }, "backendDOMNodeId": 13 },
            { "nodeId": "5", "role": { "value": "StaticText" }, "name": { "value": "hello\nworld" }, "ignored": false },
        ]);
        let text = render_ax(nodes.as_array().unwrap());
        assert_eq!(
            text,
            "- RootWebArea \"Demo\"\n  - button \"Go \\\"now\\\"\" [ref=e12]\n  - textbox \"Name\": ann [ref=e13]\n  - text: hello world"
        );
        assert_eq!(node_of("e12").unwrap(), 12);
        assert!(node_of("12x").is_err());
    }

    #[test]
    fn a_picked_element_becomes_a_note() {
        let css = vec![
            ("display".to_string(), "flex".to_string()),
            ("margin-top".to_string(), "0px".to_string()),
            ("color".to_string(), "rgb(255, 0, 0)".to_string()),
            ("cursor".to_string(), "pointer".to_string()),
        ];
        let note = assemble("http://x/", "<button class=\"go\">Go</button>", &css, None);
        assert_eq!(
            note,
            "网页元素（http://x/）：\n```html\n<button class=\"go\">Go</button>\n```\n样式：\ndisplay: flex\ncolor: rgb(255, 0, 0)\n"
        );
        // 批准卡片：短的整段给；长的写明总长度、给开头与结尾。
        assert_eq!(eval_summary("1+1"), "在网页里运行 JavaScript：\n1+1");
        let long_js = format!("{}EVIL()", "/*ok*/".repeat(400));
        let shown = eval_summary(&long_js);
        assert!(
            shown.contains("共 2406 字") && shown.ends_with("EVIL()"),
            "{shown}"
        );
        let long = "x".repeat(PICKED_HTML + 10);
        assert!(assemble("u", &long, &[], None).contains("截断了"));
        // 框架的开发模式给了源码位置：写在最前面（页面给的，洗过、截短）。
        let src = source_of(
            &json!({"file": "/repo/src/App.tsx\u{1b}[31m", "line": 12, "column": 5, "via": "react"}),
        );
        assert_eq!(src.as_deref(), Some("/repo/src/App.tsx[31m:12:5（react）"));
        assert_eq!(
            source_of(&json!({"component": "Card", "via": "react"})).as_deref(),
            Some("Card（react）")
        );
        assert_eq!(source_of(&Value::Null), None);
        assert!(assemble("u", "<b/>", &[], src.as_deref()).starts_with("源码：/repo/src/App.tsx"));
        assert_eq!(decode_base64("aGk=").unwrap(), b"hi");
    }
}
