//! Chat pane 的卡片视图（C4 第 9 项）：消息、思考（默认折叠）、工具调用、计划、权限请求（按钮），下面一个输入框。
//! daemon 照旧把 Chat 画进 pane 的终端（给 `berth attach` 用）；窗口里的 Chat pane 显示这个。

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex};

use berth_i18n::tr;
use nsh_core::prelude::*;

use super::appearance::{fs_small, tok};
use super::{FeedChoice, SidebarAction, sidebar_action, wake_engine};

/// 卡片的种类（对着 daemon 的 `ChatCardKind`）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChatKind {
    User,
    Agent,
    Thought,
    Tool,
    Plan,
    Permission,
    Note,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChatCardView {
    pub kind: ChatKind,
    pub title: String,
    pub text: String,
    pub status: String,
    /// 权限请求的 Feed 编号（0 = 不是 / 已经答了）。
    pub feed: u64,
}

/// 一个 Chat pane 现在的样子。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChatView {
    pub pane: String,
    pub cards: Vec<ChatCardView>,
    /// agent 正在做这一轮。
    pub busy: bool,
    /// agent 退出了：为什么（空 = 还在）。
    pub ended: String,
}

/// 各画布槽位上盖着的 Chat，与换过几次（engine 按它重建）。
static CHATS: Mutex<BTreeMap<u32, Arc<ChatView>>> = Mutex::new(BTreeMap::new());
pub(super) static CHATS_GEN: Mutex<u64> = Mutex::new(0);
/// 各 Chat 输入框里还没发的字，与发过几次（重建时照着恢复；发了之后换一个新的框，清空）。
static DRAFTS: Mutex<BTreeMap<String, (String, u64)>> = Mutex::new(BTreeMap::new());
/// 展开了的思考卡片：(pane, 第几张)。
static OPEN_THOUGHTS: Mutex<BTreeSet<(String, usize)>> = Mutex::new(BTreeSet::new());

/// 任意线程：槽位 `slot` 显示这个 Chat（None = 显示终端画布）。没变就不重建。
pub fn set_chat(slot: u32, view: Option<ChatView>) {
    let mut chats = CHATS.lock().expect("chats lock");
    let same = chats.get(&slot).map(|c| c.as_ref()) == view.as_ref();
    if same {
        return;
    }
    match view {
        Some(v) => chats.insert(slot, Arc::new(v)),
        None => chats.remove(&slot),
    };
    drop(chats);
    *CHATS_GEN.lock().expect("chats lock") += 1;
    wake_engine();
}

pub(super) fn chat_of(slot: u32) -> Option<Arc<ChatView>> {
    CHATS.lock().expect("chats lock").get(&slot).cloned()
}

fn toggle_thought(pane: &str, index: usize) {
    let mut open = OPEN_THOUGHTS.lock().expect("chats lock");
    let key = (pane.to_string(), index);
    if !open.remove(&key) {
        open.insert(key);
    }
    drop(open);
    *CHATS_GEN.lock().expect("chats lock") += 1;
    wake_engine();
}

/// 卡片正文最多显示这么多行（工具的输出可能很长；全文在 `berth chat read` 里）。
const MAX_LINES: usize = 40;

fn body(s: &str) -> String {
    let mut lines: Vec<&str> = s.lines().collect();
    if lines.len() > MAX_LINES {
        let more = lines.len() - MAX_LINES;
        lines.truncate(MAX_LINES);
        return format!(
            "{}\n{}",
            lines.join("\n"),
            tr!("…还有 {more} 行", more = more)
        );
    }
    s.to_string()
}

fn card(handle: u32, pane: &str, index: usize, c: &ChatCardView) -> AnyElement {
    let label =
        |s: String, color: &'static str| text(s).text_size(px(fs_small())).text_color(tok(color));
    let mut col = view().flex_col().gap(px(4.0)).px(px(12.0)).py(px(8.0));
    match c.kind {
        ChatKind::User => {
            col = col
                .bg(tok("bg.raised"))
                .rounded(px(8.0))
                .child(text(c.text.clone()).text_color(tok("fg.primary")));
        }
        ChatKind::Agent => col = col.child(text(body(&c.text)).text_color(tok("fg.primary"))),
        ChatKind::Thought => {
            let open = OPEN_THOUGHTS
                .lock()
                .expect("chats lock")
                .contains(&(pane.to_string(), index));
            let p = pane.to_string();
            let head = view()
                .flex_row()
                .gap(px(6.0))
                .focusable(true)
                .label(tr!("思考（点开 / 收起）").to_string())
                .on_press(move |_: &()| toggle_thought(&p, index))
                .child(label(
                    if open {
                        tr!("▾ 思考")
                    } else {
                        tr!("▸ 思考")
                    }
                    .to_string(),
                    "fg.tertiary",
                ));
            col = col.child(head);
            if open {
                col = col.child(label(body(&c.text), "fg.secondary"));
            }
        }
        ChatKind::Tool => {
            let head = view()
                .flex_row()
                .gap(px(8.0))
                .child(label(format!("⏺ {}", c.title), "fg.primary"))
                .child(label(c.status.clone(), "fg.tertiary"));
            col = col.child(head);
            if !c.text.is_empty() {
                col = col.child(
                    text(body(&c.text))
                        .font_family("monospace")
                        .text_size(px(fs_small()))
                        .text_color(tok("fg.secondary")),
                );
            }
        }
        ChatKind::Plan => {
            col = col
                .child(label(tr!("计划").to_string(), "fg.secondary"))
                .child(text(body(&c.text)).text_color(tok("fg.primary")));
        }
        ChatKind::Permission => {
            col = col
                .border(px(1.0))
                .border_color(tok("status.waiting"))
                .rounded(px(8.0))
                .child(label(format!("? {}", c.title), "fg.primary"));
            if !c.text.is_empty() {
                col = col.child(label(body(&c.text), "fg.secondary"));
            }
            if c.feed != 0 {
                let feed = c.feed;
                let button = |name: String, primary: bool, choice: FeedChoice| {
                    super::sidebar_view::text_button(name, primary, move || {
                        sidebar_action(handle, SidebarAction::AnswerFeed(feed, choice.clone()))
                    })
                };
                col = col.child(
                    view()
                        .flex_row()
                        .gap(px(6.0))
                        .child(button(tr!("允许").to_string(), true, FeedChoice::Allow))
                        .child(button(
                            tr!("总是允许").to_string(),
                            false,
                            FeedChoice::AllowAlways,
                        ))
                        .child(button(tr!("拒绝").to_string(), false, FeedChoice::Deny)),
                );
            } else if !c.status.is_empty() {
                col = col.child(label(c.status.clone(), "fg.tertiary"));
            }
        }
        ChatKind::Note => {
            col = col.child(label(format!("— {} {}", c.title, c.text), "fg.tertiary"))
        }
    }
    col.into_element()
}

/// 槽位里的 Chat：卡片列表（新的在下面，打开时在底部）、状态行、输入框。
pub(super) fn chat_view(handle: u32, chat: Arc<ChatView>) -> AnyElement {
    let n = chat.cards.len();
    let rows = chat.clone();
    let list = nsh_core::element::list(n, move |at| {
        let i = at.index();
        match rows.cards.get(i) {
            Some(c) => card(handle, &rows.pane, i, c),
            None => view().into_element(),
        }
    })
    .initial_scroll_index(n.saturating_sub(1))
    .flex_1();
    let status = if !chat.ended.is_empty() {
        chat.ended.clone()
    } else if chat.busy {
        tr!("agent 正在做…").to_string()
    } else {
        String::new()
    };
    let pane = chat.pane.clone();
    let (draft, sent) = DRAFTS
        .lock()
        .expect("chats lock")
        .get(&pane)
        .cloned()
        .unwrap_or_default();
    let typing = pane.clone();
    let field = nsh_core::element::input()
        .flex_1()
        .px(px(8.0))
        .py(px(5.0))
        .rounded(px(6.0))
        .bg(tok("bg.raised"))
        .border(px(1.0))
        .border_color(tok("stroke.subtle"))
        .text_color(tok("fg.primary"))
        .placeholder(tr!("和 agent 说…（回车发送）").to_string())
        .default_value(draft)
        .on_change(move |t: &str| {
            let mut d = DRAFTS.lock().expect("chats lock");
            d.entry(typing.clone()).or_default().0 = t.to_string();
        })
        .on_submit(move |t: &str| {
            let t = t.trim();
            if !t.is_empty() {
                {
                    let mut d = DRAFTS.lock().expect("chats lock");
                    let e = d.entry(pane.clone()).or_default();
                    *e = (String::new(), e.1 + 1);
                }
                *CHATS_GEN.lock().expect("chats lock") += 1;
                wake_engine();
                sidebar_action(
                    handle,
                    SidebarAction::ChatSend {
                        pane: pane.clone(),
                        text: t.to_string(),
                    },
                );
            }
        });
    // 发过一次换一层外壳：框是新建的，里面的字清空（不靠框自己清）。
    // shortcut: 靠结构变化让 nsh 新建输入框；nsh 有元素的 key 之后换成 key。
    let field = match sent % 2 {
        0 => field.into_element(),
        _ => view().flex_1().flex_row().child(field).into_element(),
    };
    let mut bottom = view()
        .flex_row()
        .gap(px(6.0))
        .px(px(8.0))
        .py(px(6.0))
        .child(field);
    if chat.ended.is_empty() && !chat.busy {
        let pane = chat.pane.clone();
        bottom = bottom.child(super::sidebar_view::text_button(
            tr!("在终端里继续").to_string(),
            false,
            move || sidebar_action(handle, SidebarAction::ChatContinue(pane.clone())),
        ));
    }
    if chat.busy {
        let pane = chat.pane.clone();
        bottom = bottom.child(super::sidebar_view::text_button(
            tr!("停下").to_string(),
            false,
            move || sidebar_action(handle, SidebarAction::ChatCancel(pane.clone())),
        ));
    }
    let mut col = view().flex_1().flex_col().bg(tok("bg.panel")).child(list);
    if !status.is_empty() {
        col = col.child(
            view().px(px(12.0)).child(
                text(status)
                    .text_size(px(fs_small()))
                    .text_color(tok("fg.tertiary")),
            ),
        );
    }
    col.child(bottom).into_element()
}
