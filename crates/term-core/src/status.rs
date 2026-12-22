//! OSC 7501 程序状态（docs/02 第 2.1–2.2 节，0.4 版）：解析、限制、记录表与生命周期。纯逻辑。

/// 探测 `OSC 7501 ; ? ST` 的应答。
pub const PROBE_REPLY: &[u8] =
    b"\x1b]7501;?:states=idle,working,done,blocked,error,clear:kinds=permission,question,auth\x1b\\";

const MAX_RECORDS: usize = 256;
const MAX_KEY: usize = 16;
const MAX_MSG_ENCODED: usize = 2732;
const MAX_TITLE_ENCODED: usize = 256;
const MAX_APP: usize = 32;
const MAX_ID: usize = 128;
const MAX_SEGMENT: usize = 32;
const MAX_DEPTH: usize = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProgramState {
    Idle,
    Working,
    Done,
    Blocked,
    Error,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BlockedKind {
    Permission,
    Question,
    Auth,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StatusRecord {
    /// 根记录为 ""。
    pub id: String,
    pub state: ProgramState,
    pub kind: Option<BlockedKind>,
    pub progress: Option<u8>,
    /// 已按祖先继承（报告里没有 `app` 时取最近祖先的）。
    pub app: Option<String>,
    pub title: Option<String>,
    pub msg: Option<String>,
    /// 单调计数：越大越新（淘汰与「最近」用）。
    pub updated: u64,
}

/// 一条合规的报告。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Report {
    Probe,
    Clear {
        id: String,
    },
    Set {
        id: String,
        state: ProgramState,
        kind: Option<BlockedKind>,
        progress: Option<u8>,
        app: Option<String>,
        title: Option<String>,
        msg: Option<String>,
    },
}

fn valid_segment(s: &str) -> bool {
    (1..=MAX_SEGMENT).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'+' | b'-'))
}

fn valid_id(id: &str) -> bool {
    id.len() <= MAX_ID && id.split('/').count() <= MAX_DEPTH && id.split('/').all(valid_segment)
}

fn valid_value(v: &str) -> bool {
    v.bytes().all(|b| {
        b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b',' | b'+' | b'/' | b'=' | b'-')
    })
}

/// 标准 base64（带填充）。
fn encode_text(s: &str) -> String {
    const ABC: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in s.as_bytes().chunks(3) {
        let n = chunk.iter().fold(0u32, |n, b| n << 8 | u32::from(*b)) << (8 * (3 - chunk.len()));
        for i in 0..4 {
            match i <= chunk.len() {
                true => out.push(char::from(ABC[(n >> (18 - 6 * i) & 63) as usize])),
                false => out.push('='),
            }
        }
    }
    out
}

/// 标准 base64（填充可选）解码成 UTF-8；含控制字符（C0、DEL、C1）或解不开时为 None。
fn decode_text(s: &str) -> Option<String> {
    let mut bits = 0u32;
    let mut nbits = 0;
    let mut out = Vec::with_capacity(s.len() * 3 / 4);
    for c in s.bytes().take_while(|b| *b != b'=') {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        };
        bits = (bits << 6) | u32::from(v);
        nbits += 6;
        if nbits >= 8 {
            nbits -= 8;
            out.push((bits >> nbits) as u8);
        }
    }
    let text = String::from_utf8(out).ok()?;
    let control = |c: char| matches!(c, '\u{0}'..='\u{1f}' | '\u{7f}'..='\u{9f}');
    (!text.chars().any(control)).then_some(text)
}

/// 解析 `7501;` 之后的部分。不合规（缺 state、state 不认识、超限、文本解不开）返回 None。
pub fn parse_report(body: &str) -> Option<Report> {
    if body == "?" {
        return Some(Report::Probe);
    }
    let (mut id, mut state, mut kind, mut progress, mut app, mut title, mut msg) =
        (String::new(), None, None, None, None, None, None);
    for pair in body.split(':') {
        // 格式错的 pair 跳过；重复 key 取最后一个；未知 key 忽略。
        let Some((key, value)) = pair.split_once('=') else {
            continue;
        };
        if key.is_empty()
            || key.len() > MAX_KEY
            || !key.bytes().all(|b| b.is_ascii_lowercase())
            || !valid_value(value)
        {
            continue;
        }
        match key {
            "id" => id = value.to_string(),
            "state" => state = Some(value.to_string()),
            "kind" => kind = Some(value.to_string()),
            "progress" => progress = Some(value.to_string()),
            "app" => app = Some(value.to_string()),
            "title" => title = Some(value.to_string()),
            "msg" => msg = Some(value.to_string()),
            _ => {}
        }
    }
    if !id.is_empty() && !valid_id(&id) {
        return None;
    }
    let state = match state?.as_str() {
        "idle" => ProgramState::Idle,
        "working" => ProgramState::Working,
        "done" => ProgramState::Done,
        "blocked" => ProgramState::Blocked,
        "error" => ProgramState::Error,
        "clear" => return Some(Report::Clear { id }),
        _ => return None,
    };
    if app
        .as_ref()
        .is_some_and(|a| a.len() > MAX_APP || !valid_segment(a))
    {
        return None;
    }
    let msg = match msg {
        Some(m) if m.len() > MAX_MSG_ENCODED => return None,
        Some(m) => Some(decode_text(&m)?),
        None => None,
    };
    let title = match title {
        Some(t) if t.len() > MAX_TITLE_ENCODED => return None,
        Some(t) => Some(decode_text(&t)?),
        None => None,
    };
    // kind 只配 blocked；progress 只配 working / blocked，0–100。
    let kind = match (state, kind.as_deref()) {
        (ProgramState::Blocked, Some("permission")) => Some(BlockedKind::Permission),
        (ProgramState::Blocked, Some("question")) => Some(BlockedKind::Question),
        (ProgramState::Blocked, Some("auth")) => Some(BlockedKind::Auth),
        _ => None,
    };
    let progress = match state {
        ProgramState::Working | ProgramState::Blocked => progress
            .and_then(|p| p.parse::<u8>().ok())
            .filter(|p| *p <= 100),
        _ => None,
    };
    Some(Report::Set {
        id,
        state,
        kind,
        progress,
        app,
        title,
        msg,
    })
}

/// 每个终端的记录表。
#[derive(Clone, Debug, Default)]
pub struct StatusTable {
    /// 最后一条记录是程序自己撤回的（不是提示符出来时丢掉的）。
    withdrawn: bool,
    records: Vec<StatusRecord>,
    clock: u64,
}

impl StatusTable {
    pub fn new() -> StatusTable {
        StatusTable::default()
    }

    /// 重新报一遍现有的记录（检查点用），旧的在前。
    pub(crate) fn replay(&self, out: &mut String) {
        use std::fmt::Write;
        let mut list: Vec<&StatusRecord> = self.records.iter().collect();
        list.sort_by_key(|r| r.updated);
        for r in list {
            let state = match r.state {
                ProgramState::Idle => "idle",
                ProgramState::Working => "working",
                ProgramState::Done => "done",
                ProgramState::Blocked => "blocked",
                ProgramState::Error => "error",
            };
            out.push_str("\x1b]7501;");
            if !r.id.is_empty() {
                let _ = write!(out, "id={}:", r.id);
            }
            let _ = write!(out, "state={state}");
            if let Some(kind) = r.kind {
                let kind = match kind {
                    BlockedKind::Permission => "permission",
                    BlockedKind::Question => "question",
                    BlockedKind::Auth => "auth",
                };
                let _ = write!(out, ":kind={kind}");
            }
            if let Some(p) = r.progress {
                let _ = write!(out, ":progress={p}");
            }
            if let Some(app) = &r.app {
                let _ = write!(out, ":app={app}");
            }
            if let Some(title) = &r.title {
                let _ = write!(out, ":title={}", encode_text(title));
            }
            if let Some(msg) = &r.msg {
                let _ = write!(out, ":msg={}", encode_text(msg));
            }
            out.push_str("\x1b\\");
        }
    }

    pub fn len(&self) -> usize {
        self.records.len()
    }

    pub fn is_empty(&self) -> bool {
        self.records.is_empty()
    }

    /// 应用一条报告（`Probe` 由调用方应答，这里忽略）。返回记录表是否变了。
    pub fn apply(&mut self, report: Report) -> bool {
        match report {
            Report::Probe => false,
            Report::Clear { id } => {
                let before = self.records.len();
                self.records.retain(|r| r.id != id);
                let changed = before != self.records.len();
                self.withdrawn |= changed && self.records.is_empty();
                changed
            }
            Report::Set {
                id,
                state,
                kind,
                progress,
                app,
                title,
                msg,
            } => {
                self.withdrawn = false;
                let app = app.or_else(|| self.inherited_app(&id));
                self.clock += 1;
                let record = StatusRecord {
                    id: id.clone(),
                    state,
                    kind,
                    progress,
                    app,
                    title,
                    msg,
                    updated: self.clock,
                };
                match self.records.iter_mut().find(|r| r.id == id) {
                    Some(slot) => *slot = record,
                    None => {
                        if self.records.len() >= MAX_RECORDS
                            && let Some(oldest) = self
                                .records
                                .iter()
                                .enumerate()
                                .min_by_key(|(_, r)| r.updated)
                                .map(|(i, _)| i)
                        {
                            self.records.remove(oldest);
                        }
                        self.records.push(record);
                    }
                }
                true
            }
        }
    }

    /// 最近祖先的 `app`。
    fn inherited_app(&self, id: &str) -> Option<String> {
        let mut cur = id;
        while !cur.is_empty() {
            cur = cur.rsplit_once('/').map_or("", |(parent, _)| parent);
            if let Some(app) = self
                .records
                .iter()
                .find(|r| r.id == cur)
                .and_then(|r| r.app.clone())
            {
                return Some(app);
            }
        }
        None
    }

    /// 丢弃 working / blocked 记录（新提示符 OSC 133 A、进程退出）。返回是否变了。
    pub fn drop_transient(&mut self) -> bool {
        let before = self.records.len();
        self.records
            .retain(|r| !matches!(r.state, ProgramState::Working | ProgramState::Blocked));
        before != self.records.len()
    }

    pub fn clear(&mut self) -> bool {
        let changed = !self.records.is_empty();
        self.records.clear();
        changed
    }

    /// 程序自己撤回了全部记录：它不在了。
    pub fn withdrawn(&self) -> bool {
        self.withdrawn
    }

    /// 有哪一条在等用户（子任务的也算）。
    pub fn blocked(&self) -> bool {
        let mut all = self.records.iter();
        all.any(|r| r.state == ProgramState::Blocked)
    }

    /// 有根记录取根记录，否则取最近更新的。
    pub fn effective(&self) -> Option<&StatusRecord> {
        self.records
            .iter()
            .find(|r| r.id.is_empty())
            .or_else(|| self.records.iter().max_by_key(|r| r.updated))
    }
}
