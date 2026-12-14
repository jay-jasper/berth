//! OSC（`ESC ] 编号 ; 内容 ST`）：程序经它告诉终端的事情——标题、当前目录、通知、状态……
//!
//! 内容都来自不可信的输出：进事件之前剥掉控制字符；畸形的整条丢弃；长度由解析器的上限管着
//!（超限的不会到这里）。没有一种 OSC 会把内容原样送回程序的输入。

use crate::engine::TermEvent;
use crate::screen::Screen;

/// 标题栈的深度上限（xterm 是 10）；超出时丢最旧的。
const TITLE_STACK_MAX: usize = 10;

/// 剥掉控制字符（C0、DEL、C1）：这些文字会显示在界面上、写进日志。
fn clean(text: &str) -> String {
    text.chars().filter(|c| !c.is_control()).collect()
}

fn hex_digit(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// 百分号解码。编码写了一半、解码之后不是合法的 UTF-8、带控制字符：都不要。
fn percent_decode(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hi = hex_digit(*bytes.get(i + 1)?)?;
            let lo = hex_digit(*bytes.get(i + 2)?)?;
            out.push(hi << 4 | lo);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    let decoded = String::from_utf8(out).ok()?;
    (!decoded.chars().any(char::is_control)).then_some(decoded)
}

/// OSC 7 的内容 `file://主机/路径` → (主机, 路径)。主机可以空着；路径是绝对的、解码过的，
/// 里面没有 `..`（目录是给界面显示、给「在这里开新 pane」用的，不接受要再解析一遍的写法）。
/// 主机是不是本机由用它的一方判断（daemon 知道自己的主机名）。
fn parse_cwd(text: &str) -> Option<(String, String)> {
    let rest = text.strip_prefix("file://")?;
    let slash = rest.find('/')?;
    let (host, path) = rest.split_at(slash);
    // 主机名：字母、数字、点、连字符（含 IPv6 的冒号与方括号）；别的（空格、百分号编码）不要。
    if !host
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | ':' | '[' | ']'))
    {
        return None;
    }
    let path = percent_decode(path)?;
    if path.split('/').any(|part| part == "..") {
        return None;
    }
    Some((host.to_string(), path))
}

impl Screen {
    /// 设标题并通知出去。
    fn set_title(&mut self, title: String) {
        self.title.clone_from(&title);
        self.push_event(TermEvent::Title(title));
    }

    /// XTWINOPS 22：把当前的标题压栈。`which`：0 图标名与窗口标题、1 只图标名、2 只窗口标题。
    /// 图标名我们不管，所以只压图标名（1）时什么也不做。
    pub(crate) fn push_title(&mut self, which: u16) {
        if !matches!(which, 0 | 2) {
            return;
        }
        if self.title_stack.len() == TITLE_STACK_MAX {
            self.title_stack.remove(0);
        }
        self.title_stack.push(self.title.clone());
    }

    /// XTWINOPS 23：弹出一个标题，恢复成它。栈空时什么也不做。
    pub(crate) fn pop_title(&mut self, which: u16) {
        if !matches!(which, 0 | 2) {
            return;
        }
        if let Some(title) = self.title_stack.pop() {
            self.set_title(title);
        }
    }

    /// 一条完整的 OSC（不含结束符）：`编号 ; 内容`。不认识的编号忽略。
    pub(crate) fn osc(&mut self, data: &[u8]) {
        let s = String::from_utf8_lossy(data);
        let Some((code, rest)) = s.split_once(';') else {
            return;
        };
        match code {
            // 标题。OSC 1（图标名）没有地方显示，忽略。
            "0" | "2" => self.set_title(clean(rest)),
            // 当前目录。
            "7" => {
                if let Some((host, path)) = parse_cwd(rest) {
                    self.push_event(TermEvent::Cwd { host, path });
                }
            }
            "7501" => match crate::status::parse_report(rest) {
                Some(crate::status::Report::Probe) => self.reply(crate::status::PROBE_REPLY),
                Some(report) => {
                    if self.status.apply(report) {
                        self.push_event(TermEvent::Status);
                    }
                }
                None => {}
            },
            // OSC 133 ; A：新提示符，丢弃 working / blocked 记录。
            "133" if rest.starts_with('A') => {
                if self.status.drop_transient() {
                    self.push_event(TermEvent::Status);
                }
            }
            "9" => {
                // `9;4;…`（ConEmu 进度）这类第二段是数字的不是通知。
                let first = rest.split(';').next().unwrap_or("");
                if !first.is_empty() && first.bytes().all(|b| b.is_ascii_digit()) {
                    return;
                }
                let text: String = rest.chars().filter(|c| !c.is_control()).collect();
                self.push_event(TermEvent::Osc9(text));
            }
            // OSC 777 ; notify ; 标题 ; 正文（rxvt / Warp）。
            "777" => {
                let mut parts = rest.splitn(3, ';');
                if parts.next() != Some("notify") {
                    return;
                }
                let clean = |s: Option<&str>| -> String {
                    s.unwrap_or("")
                        .chars()
                        .filter(|c| !c.is_control())
                        .collect()
                };
                let title = clean(parts.next());
                let body = clean(parts.next());
                self.push_event(TermEvent::Notify { title, body });
            }
            // OSC 99 ; 元数据 ; 内容（kitty）。只处理单段：`d=0` 表示还有后续，忽略。
            "99" => {
                let Some((meta, payload)) = rest.split_once(';') else {
                    return;
                };
                let keys: Vec<(&str, &str)> = meta
                    .split(':')
                    .filter_map(|kv| kv.split_once('='))
                    .collect();
                if keys.iter().any(|(k, v)| *k == "d" && *v == "0") {
                    return;
                }
                let text: String = payload.chars().filter(|c| !c.is_control()).collect();
                let (title, body) = if keys.iter().any(|(k, v)| *k == "p" && *v == "title") {
                    (text, String::new())
                } else {
                    (String::new(), text)
                };
                self.push_event(TermEvent::Notify { title, body });
            }
            _ => {}
        }
    }
}
