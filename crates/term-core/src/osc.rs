//! OSC（`ESC ] 编号 ; 内容 ST`）：程序经它告诉终端的事情——标题、当前目录、通知、状态……
//!
//! 内容都来自不可信的输出：进事件之前剥掉控制字符；畸形的整条丢弃；长度由解析器的上限管着
//!（超限的不会到这里）。没有一种 OSC 会把内容原样送回程序的输入。

use crate::engine::{ClipboardSelection, MarkKind, TermEvent};
use crate::palette::{Dynamic, format_color, parse_color};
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

/// 剪贴板内容解码之后的上限。
const MAX_CLIPBOARD: usize = 100 * 1024;

/// OSC 52 的内容 `选哪个 ; base64` → (写哪一个, 解码后的字节)。读请求（`?`）、解不出来的、太长的：`None`。
fn parse_clipboard(text: &str) -> Option<(ClipboardSelection, Vec<u8>)> {
    let (which, encoded) = text.split_once(';')?;
    if encoded == "?" {
        return None;
    }
    // 几个字母里按第一个认识的来：c 剪贴板、p 主选区；别的（s、0–7……）我们没有，当剪贴板。
    let selection = which
        .chars()
        .find_map(|c| match c {
            'c' => Some(ClipboardSelection::Clipboard),
            'p' => Some(ClipboardSelection::Primary),
            _ => None,
        })
        .unwrap_or(ClipboardSelection::Clipboard);
    let data = crate::base64::decode(encoded.as_bytes())?;
    (data.len() <= MAX_CLIPBOARD).then_some((selection, data))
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
    /// 颜色类的 OSC：4（调色板）、10 / 11 / 12（前景、背景、光标）、104 / 110 / 111 / 112（复位）。
    /// 是这几种之一就处理掉并返回 true。查询的应答用和请求一样的结束符（xterm）。
    fn osc_color(&mut self, data: &[u8], bell: bool) -> bool {
        let Ok(text) = std::str::from_utf8(data) else {
            return false;
        };
        let (code, rest) = text.split_once(';').unwrap_or((text, ""));
        let end = if bell { "\x07" } else { "\x1b\\" };
        let mut changed = false;
        match code {
            // `OSC 4 ; 编号 ; 颜色 ; 编号 ; 颜色 …`；颜色写成 `?` 是查询。
            "4" => {
                let mut parts = rest.split(';');
                while let (Some(index), Some(spec)) = (parts.next(), parts.next()) {
                    let Ok(n) = index.parse::<u8>() else {
                        continue;
                    };
                    if spec == "?" {
                        let color = format_color(self.palette.resolve_indexed(n));
                        self.reply(format!("\x1b]4;{n};{color}{end}").as_bytes());
                    } else if let Some(color) = parse_color(spec) {
                        self.palette.set_indexed(n, Some(color));
                        changed = true;
                    }
                }
            }
            // `OSC 10 ; 颜色 ; 颜色 …`：后面的参数顺次是 11、12……（13 以后的我们没有）。
            "10" | "11" | "12" => {
                let first: u16 = code.parse().expect("matched");
                for (number, spec) in (first..).zip(rest.split(';')) {
                    let which = match number {
                        10 => Dynamic::Foreground,
                        11 => Dynamic::Background,
                        12 => Dynamic::Cursor,
                        _ => break,
                    };
                    if spec == "?" {
                        let color = format_color(self.palette.resolve_dynamic(which));
                        self.reply(format!("\x1b]{number};{color}{end}").as_bytes());
                    } else if let Some(color) = parse_color(spec) {
                        self.palette.set_dynamic(which, Some(color));
                        changed = true;
                    }
                }
            }
            // `OSC 104 ; 编号 ; 编号 …` 复位这几项；不带编号是全部复位。
            "104" => {
                if rest.is_empty() {
                    self.palette.reset_indexed();
                } else {
                    for n in rest.split(';').filter_map(|p| p.parse::<u8>().ok()) {
                        self.palette.set_indexed(n, None);
                    }
                }
                changed = true;
            }
            "110" => {
                self.palette.set_dynamic(Dynamic::Foreground, None);
                changed = true;
            }
            "111" => {
                self.palette.set_dynamic(Dynamic::Background, None);
                changed = true;
            }
            "112" => {
                self.palette.set_dynamic(Dynamic::Cursor, None);
                changed = true;
            }
            _ => return false,
        }
        // 颜色变了：屏幕上用到它的字都要重画。
        if changed {
            self.mark_all();
        }
        true
    }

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
    pub(crate) fn osc(&mut self, data: &[u8], bell: bool) {
        // 颜色的几种不一定带内容（`OSC 104 ST`），先看它们。
        if self.osc_color(data, bell) {
            return;
        }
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
            // 超链接。
            "8" => {
                if let Some((id, uri)) = crate::links::parse(rest) {
                    self.set_link(id, uri);
                }
            }
            // 剪贴板：只有写。读请求（`?`）不答——剪贴板的内容不凭程序的一句话交出去。
            "52" => {
                if let Some((selection, data)) = parse_clipboard(rest) {
                    self.push_event(TermEvent::Clipboard { selection, data });
                }
            }
            // shell 集成的标记：`133 ; A|B|C|D [; 退出码] [; 键=值 …]`。
            "133" => {
                let mut parts = rest.split(';');
                let kind = match parts.next() {
                    Some("A") => MarkKind::PromptStart,
                    Some("B") => MarkKind::CommandStart,
                    Some("C") => MarkKind::OutputStart,
                    Some("D") => MarkKind::CommandEnd,
                    _ => return,
                };
                // 新提示符：丢弃 working / blocked 的状态记录（上一条命令已经结束了）。
                if kind == MarkKind::PromptStart && self.status.drop_transient() {
                    self.push_event(TermEvent::Status);
                }
                let exit = match kind {
                    MarkKind::CommandEnd => parts.next().and_then(|p| p.parse::<i32>().ok()),
                    _ => None,
                };
                // 命令表只记主屏的：备用屏里的程序重画，块边界没有意义（docs/02 第 1 节）。
                if !self.alt {
                    let at = (self.history.range().end + u64::from(self.y), self.x);
                    match kind {
                        MarkKind::PromptStart => {
                            // kitty 的约定：`redraw=1` 是说改尺寸时 shell 自己会重画提示符。
                            let redraw = rest.split(';').any(|p| p == "redraw=1");
                            self.redraw_prompt = redraw.then_some(at.0);
                            let here = self.grid.row_meta(self.y).command;
                            let id = self.commands.prompt(here);
                            self.grid.row_meta_mut(self.y).command = id;
                        }
                        MarkKind::CommandStart => {}
                        MarkKind::OutputStart => {
                            self.redraw_prompt = None;
                            let text = crate::commands::command_line(rest);
                            self.commands.start(at, text);
                        }
                        MarkKind::CommandEnd => self.commands.finish(at, exit),
                    }
                }
                // 标记记在光标所在的行上，跟着行一起滚动、进历史。
                let y = self.y;
                self.grid.row_meta_mut(y).marks.insert(kind);
                self.push_event(TermEvent::Mark { kind, exit });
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
