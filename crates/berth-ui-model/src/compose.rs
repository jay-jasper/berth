//! Compose 框（S5d 计划 2）：给 agent 写长提示。草稿与发过的按 pane 记着，只在内存里；文字由 daemon 检查过才写进 pane。

use berth_i18n::tr;
use std::collections::{HashMap, VecDeque};

/// 每个 pane 记多少条发过的。
const MAX_HISTORY: usize = 50;
/// 记着多少个 pane 的草稿之后，丢掉不在了的。
const MAX_DRAFTS: usize = 100;
/// 最多列几个候选。
const MAX_PICKS: usize = 8;
/// `@` 后面最多看多少个字。
const MAX_QUERY: usize = 100;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Input {
    /// 在这个 pane 上打开。
    Open(String),
    /// 在这个 pane 上打开，把 `text` 加在草稿后面；状态行写 `note`（S6a）。
    Prefill {
        pane: String,
        text: String,
        note: String,
    },
    Close,
    /// 框里的字或光标变了。`caret` 是 UTF-16 的位置（外壳报的就是它）。
    /// `rev`：哪一个输入框报的（`View::rev`）；已经换掉的框晚到的不算。
    Typed {
        rev: u64,
        text: String,
        caret: usize,
    },
    Up,
    Down,
    /// 插入选中的候选。
    Accept,
    /// 点了第几个候选。
    Pick(usize),
    /// Esc：先收起候选，再关掉。
    Escape,
    Send,
    /// 发送的结果；Err 是给用户看的原因。
    Sent {
        pane: String,
        result: Result<(), String>,
    },
    /// 图片贴进来了，正在传。`files`：(外壳已经插在光标处的占位, 文件名)。`refused`：有不收的，为什么。
    Attach {
        files: Vec<(String, String)>,
        refused: Option<String>,
    },
    /// 一张传完了：发送时用什么换掉占位、列在框里的说明；`Err` 是给用户看的原因。
    Attached {
        token: String,
        result: Result<(String, String), String>,
    },
    /// 去掉第几个附件（`View::attached` 里的）。
    Detach(usize),
    /// 文件名单到了（取不到时是空的）。
    Files {
        pane: String,
        paths: Vec<String>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Output {
    Send {
        pane: String,
        text: String,
    },
    /// 取这个 pane 的文件名单。
    Files(String),
    /// 弹层的内容变了。
    Redraw,
    /// 关掉了：键盘还给终端。
    Closed,
}

fn still_running() -> &'static str {
    berth_i18n::tr!("图片还没传完，等一下再发")
}

#[derive(Clone, Debug)]
enum Upload {
    Running,
    /// 发送时换掉占位的文字。
    Done(String),
    Failed,
}

#[derive(Clone, Debug)]
struct Attachment {
    token: String,
    label: String,
    upload: Upload,
}

#[derive(Debug, Default)]
struct Draft {
    text: String,
    /// UTF-8 的位置。
    caret: usize,
    sent: VecDeque<String>,
    /// 正停在倒数第几条历史上。
    browsing: Option<usize>,
    /// 正在发的：(框里的字, 占位换掉之后真正发的)。
    sending: Option<(String, String)>,
    attached: Vec<Attachment>,
    /// (一句话, 是不是错误)。
    status: (String, bool),
}

impl Draft {
    /// 占位还在字里的才算数：用户自己删掉了的就是不要了。
    fn attached(&self) -> impl Iterator<Item = &Attachment> {
        self.attached
            .iter()
            .filter(|a| self.text.contains(&a.token))
    }

    /// 占位换成路径。还有没传完、没传成的：为什么不能发。
    fn expanded(&self) -> Result<String, &'static str> {
        let mut text = self.text.clone();
        for a in self.attached() {
            match &a.upload {
                Upload::Done(with) => text = text.replace(&a.token, with),
                Upload::Running => return Err(still_running()),
                Upload::Failed => return Err(tr!("有图片没附上：先去掉它")),
            }
        }
        Ok(text)
    }
}

/// 画弹层要的东西。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct View {
    /// 换了就换一个新的输入框，从 `text` 与 `caret`（UTF-16）开始。
    pub rev: u64,
    pub text: String,
    pub caret: usize,
    pub picks: Vec<String>,
    pub current: usize,
    /// 上下键现在归我们（有候选、或者在翻历史）。
    pub arrows: bool,
    /// 附上的图片的说明。
    pub attached: Vec<String>,
    /// (一句话, 是不是错误)。
    pub status: (String, bool),
}

#[derive(Debug, Default)]
pub struct Compose {
    pane: Option<String>,
    drafts: HashMap<String, Draft>,
    rev: u64,
    /// 输入框从哪里开始的（`rev` 变时才变：打字不重建它）。
    start: (String, usize),
    /// 名单是哪个 pane 的；None = 还没要过。
    files: Option<(String, Vec<String>)>,
    picks: Vec<String>,
    current: usize,
    /// 用户按 Esc 收起了候选：这个 `@` 从第几个字节开始。
    dismissed: Option<usize>,
}

fn utf16_to_byte(text: &str, at: usize) -> usize {
    let mut seen = 0;
    for (i, c) in text.char_indices() {
        if seen >= at {
            return i;
        }
        seen += c.len_utf16();
    }
    text.len()
}

/// 光标前面正在打的 `@…`：(从哪个字节开始, 后面的字)。`@` 前面得是空白或开头（不是邮箱地址）。
fn mention(text: &str, caret: usize) -> Option<(usize, &str)> {
    let head = text.get(..caret)?;
    let at = head.rfind('@')?;
    let query = &head[at + 1..];
    let starts = head[..at]
        .chars()
        .next_back()
        .is_none_or(char::is_whitespace);
    let ok = starts
        && !query.contains(|c: char| c.is_whitespace() || c == '"')
        && query.chars().count() <= MAX_QUERY;
    ok.then_some((at, query))
}

/// 越小越靠前；None = 不匹配。`query` 已经是小写。
fn rank(path: &str, query: &str) -> Option<u8> {
    let path = path.to_lowercase();
    let name = path.rsplit('/').next().unwrap_or(&path);
    if name.starts_with(query) {
        return Some(0);
    }
    if name.contains(query) {
        return Some(1);
    }
    if path.contains(query) {
        return Some(2);
    }
    let mut chars = path.chars();
    query.chars().all(|q| chars.any(|c| c == q)).then_some(3)
}

fn matches(paths: &[String], query: &str) -> Vec<String> {
    let query = query.to_lowercase();
    let mut hits: Vec<(u8, usize, &String)> = paths
        .iter()
        .filter_map(|p| Some((rank(p, &query)?, p.len(), p)))
        .collect();
    let n = hits.len().min(MAX_PICKS);
    if n < hits.len() {
        hits.select_nth_unstable(n);
        hits.truncate(n);
    }
    hits.sort();
    hits.into_iter().map(|h| h.2.clone()).collect()
}

impl Compose {
    pub fn new() -> Compose {
        Compose::default()
    }

    pub fn pane(&self) -> Option<&str> {
        self.pane.as_deref()
    }

    fn draft(&mut self) -> Option<&mut Draft> {
        Some(self.drafts.entry(self.pane.clone()?).or_default())
    }

    /// 让输入框从 `text` 重新开始。
    fn reset(&mut self, text: String, caret: usize) {
        self.rev += 1;
        self.start = (text.clone(), caret);
        if let Some(d) = self.draft() {
            (d.text, d.caret) = (text, caret);
        }
    }

    /// 输入框刚被别的弹层换下去过：重新画的时候要从草稿开始。
    pub fn remount(&mut self) {
        if let Some(d) = self.draft() {
            let (text, caret) = (d.text.clone(), d.caret);
            self.reset(text, caret);
        }
    }

    /// 已经不在的 pane 可能还会恢复（撤销关闭）：草稿先留着，攒多了才丢。
    pub fn tidy(&mut self, alive: &dyn Fn(&str) -> bool) {
        if self.drafts.len() > MAX_DRAFTS {
            self.drafts.retain(|pane, _| alive(pane));
        }
    }

    pub fn handle(&mut self, input: Input) -> Vec<Output> {
        let mut out = Vec::new();
        match input {
            Input::Open(pane) => {
                self.pane = Some(pane);
                self.files = None;
                self.dismissed = None;
                self.remount();
                self.complete(&mut out);
                out.push(Output::Redraw);
            }
            Input::Prefill { pane, text, note } => {
                out = self.handle(Input::Open(pane));
                if let Some(d) = self.draft() {
                    let old = d.text.trim_end();
                    let text = match old {
                        "" => text,
                        old => format!("{old}\n\n{text}"),
                    };
                    d.status = (note, false);
                    let end = text.len();
                    self.reset(text, end);
                }
            }
            Input::Close => self.close(&mut out),
            Input::Typed { rev, .. } if rev != self.rev => {}
            Input::Typed { text, caret, .. } => {
                let before = self.view();
                let caret = utf16_to_byte(&text, caret);
                let Some(d) = self.draft() else { return out };
                let changed = d.text != text;
                if !changed && d.caret == caret {
                    return out;
                }
                let seen = d.attached().count();
                (d.text, d.caret) = (text, caret);
                // 只是刚贴的占位到了：同一次里拒收了别的，那句话要留着。
                let pasted = d.attached().count() > seen;
                if changed {
                    d.browsing = None;
                    if d.sending.is_none() && !pasted {
                        d.status = Default::default();
                    }
                }
                self.complete(&mut out);
                // 打字时多半什么都没变：不重画。
                if before != self.view() {
                    out.push(Output::Redraw);
                }
            }
            Input::Up | Input::Down => {
                let up = input == Input::Up;
                if self.picks.is_empty() {
                    self.browse(up);
                } else {
                    let n = self.picks.len();
                    self.current = (self.current + if up { n - 1 } else { 1 }) % n;
                }
                out.push(Output::Redraw);
            }
            Input::Accept => self.pick(self.current, &mut out),
            Input::Pick(n) => self.pick(n, &mut out),
            Input::Escape => {
                if self.picks.is_empty() {
                    self.close(&mut out);
                } else {
                    let d = self.draft();
                    let at = d.and_then(|d| Some(mention(&d.text, d.caret)?.0));
                    self.dismissed = at;
                    self.picks.clear();
                    out.push(Output::Redraw);
                }
            }
            Input::Send => {
                let Some(pane) = self.pane.clone() else {
                    return out;
                };
                let Some(d) = self.draft().filter(|d| d.sending.is_none()) else {
                    return out;
                };
                if d.text.trim().is_empty() {
                    return out;
                }
                let text = match d.expanded() {
                    Ok(text) => text,
                    Err(why) => {
                        d.status = (why.into(), true);
                        out.push(Output::Redraw);
                        return out;
                    }
                };
                d.sending = Some((d.text.clone(), text.clone()));
                d.status = (tr!("正在发送…").into(), false);
                out.push(Output::Send { pane, text });
                out.push(Output::Redraw);
            }
            Input::Sent { pane, result } => self.sent(&pane, result, &mut out),
            Input::Attach { files, refused } => {
                let Some(d) = self.draft() else { return out };
                d.attached
                    .extend(files.into_iter().map(|(token, name)| Attachment {
                        token,
                        label: tr!("{name}（正在传）", name = name),
                        upload: Upload::Running,
                    }));
                if let Some(why) = refused {
                    d.status = (why, true);
                }
                out.push(Output::Redraw);
            }
            Input::Attached { token, result } => {
                // 传的时候可能已经换到别的 pane：占位不重复，按它找。
                let mut all = self.drafts.values_mut();
                let has = |d: &&mut Draft| d.attached.iter().any(|a| a.token == token);
                let Some(d) = all.find(has) else { return out };
                if d.status.0 == still_running() {
                    d.status = Default::default();
                }
                let Some(a) = d.attached.iter_mut().find(|a| a.token == token) else {
                    return out;
                };
                (a.label, a.upload) = match result {
                    Ok((with, label)) => (label, Upload::Done(with)),
                    Err(why) => (tr!("没附上：{why}", why = why), Upload::Failed),
                };
                out.push(Output::Redraw);
            }
            Input::Detach(n) => {
                let Some(d) = self.draft() else { return out };
                let Some(token) = d.attached().nth(n).map(|a| a.token.clone()) else {
                    return out;
                };
                d.attached.retain(|a| a.token != token);
                if let Some(at) = d.text.find(&token) {
                    let rest = &d.text[at + token.len()..];
                    let rest = rest.strip_prefix(' ').unwrap_or(rest);
                    let text = format!("{}{rest}", &d.text[..at]);
                    self.reset(text, at);
                    self.complete(&mut out);
                }
                out.push(Output::Redraw);
            }
            Input::Files { pane, paths } => {
                if self.files.as_ref().is_some_and(|f| f.0 == pane) {
                    self.files = Some((pane, paths));
                    self.complete(&mut out);
                    out.push(Output::Redraw);
                }
            }
        }
        out
    }

    fn close(&mut self, out: &mut Vec<Output>) {
        if self.pane.take().is_some() {
            self.files = None;
            self.picks.clear();
            out.push(Output::Redraw);
            out.push(Output::Closed);
        }
    }

    fn browse(&mut self, up: bool) {
        let Some(d) = self.draft() else { return };
        // 写了一半的不能被历史盖掉。
        if d.browsing.is_none() && !d.text.is_empty() {
            return;
        }
        let next = match (d.browsing, up) {
            (None, true) => Some(0),
            (Some(n), true) => Some((n + 1).min(d.sent.len().saturating_sub(1))),
            (Some(n), false) => n.checked_sub(1),
            (None, false) => None,
        };
        let text = next.and_then(|n| d.sent.get(n).cloned());
        d.browsing = next.filter(|_| text.is_some());
        let text = text.unwrap_or_default();
        let end = text.len();
        self.reset(text, end);
        self.picks.clear();
    }

    fn pick(&mut self, n: usize, out: &mut Vec<Output>) {
        let Some(path) = self.picks.get(n).cloned() else {
            return;
        };
        let Some(d) = self.draft() else { return };
        let Some((at, _)) = mention(&d.text, d.caret) else {
            return;
        };
        let insert = match path.contains(char::is_whitespace) {
            true => format!("@\"{path}\" "),
            false => format!("@{path} "),
        };
        let text = format!("{}{insert}{}", &d.text[..at], &d.text[d.caret..]);
        self.reset(text, at + insert.len());
        self.picks.clear();
        out.push(Output::Redraw);
    }

    /// 按光标前面的 `@…` 重算候选。
    fn complete(&mut self, out: &mut Vec<Output>) {
        (self.picks, self.current) = (Vec::new(), 0);
        let Some(pane) = self.pane.clone() else {
            return;
        };
        let Some(d) = self.drafts.get(&pane) else {
            return;
        };
        let Some((at, query)) = mention(&d.text, d.caret) else {
            self.dismissed = None;
            return;
        };
        if self.dismissed == Some(at) {
            return;
        }
        match &self.files {
            Some((_, paths)) => self.picks = matches(paths, query),
            None => {
                self.files = Some((pane.clone(), Vec::new()));
                out.push(Output::Files(pane));
            }
        }
    }

    fn sent(&mut self, pane: &str, result: Result<(), String>, out: &mut Vec<Output>) {
        let here = self.pane.as_deref() == Some(pane);
        let Some(d) = self.drafts.get_mut(pane) else {
            return;
        };
        let Some((typed, text)) = d.sending.take() else {
            return;
        };
        match result {
            // 人已经走开了也记着：回来时看得到为什么没发。
            Err(why) => d.status = (why, true),
            Ok(()) => {
                d.status = Default::default();
                d.sent.retain(|old| *old != text);
                d.sent.push_front(text.clone());
                d.sent.truncate(MAX_HISTORY);
                d.browsing = None;
                // 发送途中又改了字：改过的留着，框也不关。
                if d.text == typed {
                    (d.text, d.caret) = (String::new(), 0);
                    d.attached.clear();
                    if here {
                        return self.close(out);
                    }
                }
            }
        }
        out.push(Output::Redraw);
    }

    pub fn view(&self) -> Option<View> {
        let d = self.drafts.get(self.pane.as_ref()?);
        let idle = d.is_none_or(|d| d.text.is_empty() || d.browsing.is_some());
        let has_history = d.is_some_and(|d| !d.sent.is_empty());
        let (text, caret) = self.start.clone();
        let caret = text.get(..caret).unwrap_or(&text).encode_utf16().count();
        Some(View {
            rev: self.rev,
            text,
            caret,
            picks: self.picks.clone(),
            current: self.current,
            arrows: !self.picks.is_empty() || (idle && has_history),
            attached: d
                .into_iter()
                .flat_map(|d| d.attached())
                .map(|a| format!("{} {}", a.token, a.label))
                .collect(),
            status: d.map(|d| d.status.clone()).unwrap_or_default(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn open(pane: &str) -> Compose {
        let mut c = Compose::new();
        c.handle(Input::Open(pane.into()));
        c
    }

    fn typed(c: &mut Compose, text: &str) -> Vec<Output> {
        c.handle(Input::Typed {
            rev: c.rev,
            text: text.into(),
            caret: text.encode_utf16().count(),
        })
    }

    fn send(c: &mut Compose, text: &str) {
        typed(c, text);
        c.handle(Input::Send);
        let pane = c.pane().unwrap().to_string();
        sent(c, &pane, Ok(()));
    }

    fn sent(c: &mut Compose, pane: &str, result: Result<(), String>) -> Vec<Output> {
        c.handle(Input::Sent {
            pane: pane.into(),
            result,
        })
    }

    fn start(c: &Compose) -> String {
        c.view().unwrap().text
    }

    #[test]
    fn drafts_stay_with_their_pane() {
        let mut c = open("a");
        // 打字不换输入框，也不重画：不然会打断输入法。
        let rev = c.view().unwrap().rev;
        assert!(typed(&mut c, "第一").is_empty());
        assert_eq!(c.view().unwrap().rev, rev);
        c.handle(Input::Open("b".into()));
        assert_eq!(start(&c), "");
        typed(&mut c, "second");
        assert!(c.handle(Input::Escape).contains(&Output::Closed));
        assert!(c.view().is_none());
        c.handle(Input::Open("a".into()));
        assert_eq!((start(&c).as_str(), c.view().unwrap().caret), ("第一", 2));
        // 不在了的先留着（可能会恢复），攒多了才丢。
        c.tidy(&|p| p != "b");
        c.handle(Input::Open("b".into()));
        assert_eq!(start(&c), "second");
        for i in 0..MAX_DRAFTS {
            c.handle(Input::Open(format!("p{i}")));
        }
        c.tidy(&|p| p == "a");
        assert_eq!(c.drafts.len(), 1);
    }

    #[test]
    fn a_refused_message_is_kept_and_explained() {
        let mut c = open("a");
        assert!(c.handle(Input::Send).is_empty(), "nothing to send");
        typed(&mut c, "go");
        let out = c.handle(Input::Send);
        let want = Output::Send {
            pane: "a".into(),
            text: "go".into(),
        };
        assert!(out.contains(&want));
        assert!(c.handle(Input::Send).is_empty(), "one at a time");
        sent(&mut c, "a", Err("agent 正在等你回答".into()));
        assert_eq!(
            c.view().unwrap().status,
            ("agent 正在等你回答".into(), true)
        );
        // 接着改：原因收起，再发一次成了就关掉。
        assert!(typed(&mut c, "go on").contains(&Output::Redraw));
        assert_eq!(c.view().unwrap().status.0, "");
        c.handle(Input::Send);
        assert!(sent(&mut c, "a", Ok(())).contains(&Output::Closed));
        c.handle(Input::Open("a".into()));
        assert_eq!(start(&c), "");
    }

    #[test]
    fn editing_or_leaving_while_sending_loses_nothing() {
        let mut c = open("a");
        typed(&mut c, "one");
        c.handle(Input::Send);
        typed(&mut c, "one two");
        assert!(!sent(&mut c, "a", Ok(())).contains(&Output::Closed));
        c.remount();
        assert_eq!(start(&c), "one two");
        c.handle(Input::Send);
        c.handle(Input::Open("b".into()));
        typed(&mut c, "one two");
        assert!(!sent(&mut c, "a", Ok(())).contains(&Output::Closed));
        c.remount();
        assert_eq!(start(&c), "one two", "the other pane's draft is its own");
        c.handle(Input::Open("a".into()));
        assert_eq!(start(&c), "");
    }

    #[test]
    fn one_slow_send_does_not_hold_up_another_pane() {
        let mut c = open("a");
        typed(&mut c, "one");
        c.handle(Input::Send);
        c.handle(Input::Open("b".into()));
        assert_eq!(c.view().unwrap().status.0, "");
        typed(&mut c, "two");
        assert!(!c.handle(Input::Send).is_empty());
        // 走开之后才知道没发成：回来时看得到原因，字也还在。
        sent(&mut c, "a", Err("不行".into()));
        assert_eq!(c.view().unwrap().status.0, "正在发送…");
        assert!(sent(&mut c, "b", Ok(())).contains(&Output::Closed));
        c.handle(Input::Open("a".into()));
        let v = c.view().unwrap();
        assert_eq!((v.text.as_str(), v.status), ("one", ("不行".into(), true)));
    }

    #[test]
    fn handed_off_text_joins_the_draft() {
        let mut c = open("a");
        typed(&mut c, "先看这个");
        c.handle(Input::Close);
        let fill = |c: &mut Compose, text: &str| {
            c.handle(Input::Prefill {
                pane: "a".into(),
                text: text.into(),
                note: "隐去了 1 处".into(),
            })
        };
        assert!(fill(&mut c, "失败了\n").contains(&Output::Redraw));
        let v = c.view().unwrap();
        assert_eq!((v.text.as_str(), v.caret), ("先看这个\n\n失败了\n", 10));
        assert_eq!(v.status, ("隐去了 1 处".into(), false));
        c.handle(Input::Open("b".into()));
        fill(&mut c, "x");
        assert_eq!(c.pane(), Some("a"));
    }

    #[test]
    fn history_is_for_an_empty_box() {
        let mut c = open("a");
        for text in ["x", "y", "x", "z"] {
            c.handle(Input::Open("a".into()));
            send(&mut c, text);
        }
        c.handle(Input::Open("a".into()));
        assert!(c.view().unwrap().arrows);
        let mut step = |input: Input| {
            c.handle(input);
            start(&c)
        };
        let walk = [Input::Up, Input::Up, Input::Up, Input::Up].map(&mut step);
        assert_eq!(walk, ["z", "x", "y", "y"]);
        let back = [Input::Down, Input::Down, Input::Down].map(&mut step);
        assert_eq!(back, ["x", "z", ""]);
        typed(&mut c, "half");
        assert!(!c.view().unwrap().arrows);
        c.handle(Input::Up);
        c.remount();
        assert_eq!(start(&c), "half");
        for i in 0..60 {
            c.handle(Input::Open("a".into()));
            send(&mut c, &format!("m{i}"));
        }
        assert_eq!(c.drafts["a"].sent.len(), MAX_HISTORY);
    }

    #[test]
    fn mentions_complete_to_paths() {
        let mut c = open("a");
        assert!(
            typed(&mut c, "mail me@x").is_empty(),
            "an address, not a file"
        );
        assert!(typed(&mut c, "看 @mo").contains(&Output::Files("a".into())));
        assert!(!typed(&mut c, "看 @mod").contains(&Output::Files("a".into())));
        let paths = [
            "src/model.rs",
            "a/b/mod.rs",
            "docs/my model.md",
            "src/main_old.rs",
            "x.txt",
        ];
        c.handle(Input::Files {
            pane: "a".into(),
            paths: paths.map(String::from).to_vec(),
        });
        let picks = c.view().unwrap().picks;
        assert_eq!(
            picks,
            [
                "a/b/mod.rs",
                "src/model.rs",
                "docs/my model.md",
                "src/main_old.rs"
            ]
        );
        assert!(c.view().unwrap().arrows);
        c.handle(Input::Down);
        c.handle(Input::Accept);
        assert_eq!(start(&c), "看 @src/model.rs ");
        // 在中间插，后面的字留着；有空格的加引号；光标在插进去的后面。
        c.handle(Input::Typed {
            rev: c.rev,
            text: "see @my 好的".into(),
            caret: 7,
        });
        c.handle(Input::Pick(0));
        let v = c.view().unwrap();
        assert_eq!(v.text, "see @\"docs/my model.md\"  好的");
        assert_eq!(v.caret, "see @\"docs/my model.md\" ".len());
        // Esc 先收起候选；接着打同一个词不再冒出来，换一个 `@` 又有。
        typed(&mut c, "@mo");
        assert!(!c.handle(Input::Escape).contains(&Output::Closed));
        typed(&mut c, "@mod");
        assert!(c.view().unwrap().picks.is_empty());
        typed(&mut c, "@mod @mod");
        assert!(!c.view().unwrap().picks.is_empty());
    }

    #[test]
    fn matching_fifty_thousand_files_is_quick() {
        let paths: Vec<String> = (0..50_000)
            .map(|i| format!("crates/part{}/src/deep/module_{i}.rs", i % 97))
            .collect();
        let at = std::time::Instant::now();
        assert_eq!(matches(&paths, "Module_499").len(), MAX_PICKS);
        eprintln!("50k files: {:?}", at.elapsed());
        assert!(at.elapsed() < std::time::Duration::from_secs(2));
    }

    /// 外壳贴进一张图：先登记，占位随后作为打字报上来。
    fn paste(c: &mut Compose, token: &str) {
        c.handle(Input::Attach {
            files: vec![(token.into(), "截图.png".into())],
            refused: None,
        });
        let text = format!("{} {token} ", c.draft().unwrap().text);
        typed(c, &text);
    }

    fn uploaded(c: &mut Compose, token: &str, result: Result<(&str, &str), &str>) {
        let out = c.handle(Input::Attached {
            token: token.into(),
            result: result
                .map(|(a, b)| (a.into(), b.into()))
                .map_err(|e| e.into()),
        });
        assert_eq!(out, [Output::Redraw]);
    }

    #[test]
    fn an_image_is_sent_as_its_path() {
        let mut c = open("a");
        typed(&mut c, "看");
        paste(&mut c, "[图片 1]");
        let rev = c.view().unwrap().rev;
        assert_eq!(c.view().unwrap().attached, ["[图片 1] 截图.png（正在传）"]);
        // 没传完不发，也不丢字。
        let out = c.handle(Input::Send);
        assert!(!out.iter().any(|o| matches!(o, Output::Send { .. })));
        assert!(c.view().unwrap().status.1);
        uploaded(
            &mut c,
            "[图片 1]",
            Ok(("\"/d a/1.png\"", "截图.png（1.2 MB）")),
        );
        // 传完了：那句话收起，框不重建。
        let v = c.view().unwrap();
        assert_eq!((v.rev, v.attached.len()), (rev, 1));
        assert!(v.attached[0].contains("1.2 MB"));
        assert_eq!(v.status.0, "");
        typed(&mut c, "看 [图片 1] 里的按钮");
        let out = c.handle(Input::Send);
        let want = Output::Send {
            pane: "a".into(),
            text: "看 \"/d a/1.png\" 里的按钮".into(),
        };
        assert!(out.contains(&want), "{out:?}");
        assert!(sent(&mut c, "a", Ok(())).contains(&Output::Closed));
        c.handle(Input::Open("a".into()));
        assert_eq!(
            (start(&c).as_str(), c.view().unwrap().attached.len()),
            ("", 0)
        );
        // 历史里是真正发的那一句。
        c.handle(Input::Up);
        assert_eq!(start(&c), "看 \"/d a/1.png\" 里的按钮");
    }

    #[test]
    fn a_failed_image_blocks_sending_until_it_is_removed() {
        let mut c = open("a");
        typed(&mut c, "看");
        paste(&mut c, "[图片 1]");
        paste(&mut c, "[图片 2]");
        c.handle(Input::Open("b".into()));
        uploaded(&mut c, "[图片 1]", Err("太大"));
        uploaded(&mut c, "[图片 2]", Ok(("/2.png", "b.png")));
        assert!(c.view().unwrap().attached.is_empty());
        c.handle(Input::Open("a".into()));
        assert!(c.view().unwrap().attached[0].contains("没附上：太大"));
        c.handle(Input::Send);
        assert!(c.view().unwrap().status.0.contains("先去掉"));
        c.handle(Input::Detach(0));
        let v = c.view().unwrap();
        assert_eq!((v.text.as_str(), v.attached.len()), ("看  [图片 2] ", 1));
        // 自己把占位删了，就是不要了。
        assert!(typed(&mut c, "看").contains(&Output::Redraw));
        assert!(c.view().unwrap().attached.is_empty());
        assert!(
            c.handle(Input::Send)
                .iter()
                .any(|o| matches!(o, Output::Send { .. }))
        );
    }

    #[test]
    fn a_refusal_outlives_the_placeholder_it_came_with() {
        let mut c = open("a");
        c.handle(Input::Attach {
            files: vec![("[图片 1]".into(), "a.png".into())],
            refused: Some("远端读不到".into()),
        });
        typed(&mut c, "[图片 1] ");
        assert_eq!(c.view().unwrap().status, ("远端读不到".into(), true));
        typed(&mut c, "[图片 1] 看");
        assert_eq!(c.view().unwrap().status.0, "");
    }

    #[test]
    fn a_replaced_box_cannot_overwrite_the_draft() {
        let mut c = open("a");
        typed(&mut c, "旧的");
        let old = c.view().unwrap().rev;
        c.remount();
        typed(&mut c, "新的");
        c.handle(Input::Typed {
            rev: old,
            text: "旧的 x".into(),
            caret: 0,
        });
        c.remount();
        assert_eq!(start(&c), "新的");
    }
}
