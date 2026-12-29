//! 翻看历史（S5a 计划 1）：真的终端与协议编码当 daemon，界面模型当窗口。

use std::collections::VecDeque;

use berth_ui_model::model::{
    AppModel, CommandKey, Effect, Event, FindOption, Pointer, ScreenFrameIn, ScrollBy,
};
use term_core::{RenderCell, TermEngine, Terminal};
use term_proto::frame_msg::Frame;
use term_proto::msg::{
    HistoryFetch, KeyInput, MouseInput, NamedKey, PaneState, Snapshot, command_envelope, pane_input,
};
use term_proto::screen::{
    Subscription, Update, command_info, find_hits, history_rows, next_update, selection_text,
};

const W: u64 = 1;

struct Rig {
    term: Terminal,
    sub: Subscription,
    model: AppModel,
    /// daemon 收到、还没答的请求。
    asked: VecDeque<HistoryFetch>,
    sent: Vec<Frame>,
}

impl Rig {
    fn new(cols: u16, rows: u16, limit: usize) -> Rig {
        let mut r = Rig {
            term: Terminal::with_scrollback(cols, rows, limit),
            sub: Subscription::new(),
            model: AppModel::new(),
            asked: VecDeque::new(),
            sent: Vec::new(),
        };
        r.handle(Event::Connected(Snapshot {
            instance: "i".into(),
            epoch: 1,
            panes: vec![PaneState {
                id: "p".into(),
                argv: vec!["sh".into()],
                alive: true,
                cols: 80,
                rows: 24,
                ..Default::default()
            }],
            ..Default::default()
        }));
        r.handle(Event::WindowOpened {
            window: W,
            cols: 500,
            rows: 500,
        });
        r.frame();
        r
    }

    fn handle(&mut self, ev: Event) -> Vec<Effect> {
        let fx = self.model.handle(ev);
        for e in &fx {
            match e {
                Effect::Send(Frame::HistoryFetch(f)) => self.asked.push_back(f.clone()),
                Effect::Send(f) => self.sent.push(f.clone()),
                _ => {}
            }
        }
        fx
    }

    fn write(&mut self, s: &str) {
        self.term.feed(s.as_bytes(), &mut Vec::new());
        self.frame();
    }

    fn frame(&mut self) {
        let frame = match next_update("p", &self.term, &mut self.sub) {
            Some(Update::Snapshot(s)) => ScreenFrameIn::Snapshot(s),
            Some(Update::Delta(d)) => ScreenFrameIn::Delta(d),
            None => return,
        };
        self.handle(Event::Screen(frame));
    }

    /// 答一个请求（按现在的状态答）。
    fn answer(&mut self) -> bool {
        let Some(f) = self.asked.pop_front() else {
            return false;
        };
        assert!(self.asked.is_empty(), "one request at a time");
        let rows = history_rows("p", &self.term, &f);
        self.handle(Event::History(rows));
        true
    }

    fn settle(&mut self) {
        for _ in 0..1000 {
            if !self.answer() {
                return;
            }
        }
        panic!("never stops asking");
    }

    fn scroll(&mut self, by: ScrollBy) {
        self.handle(Event::Scroll { window: W, by });
    }

    fn wheel(&mut self, up: bool, local: bool) {
        self.handle(Event::Wheel {
            window: W,
            mouse: MouseInput {
                button: if up { 4 } else { 5 },
                ..Default::default()
            },
            lines: 3,
            local,
        });
    }

    fn lines(&self) -> Vec<String> {
        let g = self.model.screen(W).unwrap();
        g.cells.chunks(usize::from(g.cols)).map(text).collect()
    }

    /// 从绝对行号 `top` 起的一屏本来该是什么。
    fn truth(&self, top: u64) -> Vec<Vec<RenderCell>> {
        let range = self.term.history_range();
        let (_, rows) = self.term.size();
        (top..top + u64::from(rows))
            .map(|at| match at.checked_sub(range.end) {
                None => {
                    self.term
                        .history_row((at - range.first) as usize)
                        .unwrap()
                        .cells
                }
                Some(y) => {
                    let mut out = Vec::new();
                    self.term.snapshot_row(y as u16, &mut out);
                    out
                }
            })
            .collect()
    }
}

fn text(cells: &[RenderCell]) -> String {
    let s: String = cells.iter().map(|c| c.text()).collect();
    s.trim_end().to_string()
}

fn numbered(range: std::ops::Range<u32>) -> String {
    range.map(|i| format!("line {i}\r\n")).collect()
}

#[test]
fn scrolling_back_shows_history_and_output_does_not_move_it() {
    let mut r = Rig::new(20, 5, 1 << 20);
    r.write(&numbered(0..100));
    // 屏幕上是 96–99 与空行。
    r.scroll(ScrollBy::Lines(10));
    assert!(r.model.scrolled(W));
    r.settle();
    assert_eq!(
        r.lines(),
        ["line 86", "line 87", "line 88", "line 89", "line 90"]
    );
    assert_eq!(r.model.screen(W).unwrap().cursor, None);
    r.write(&numbered(100..130));
    r.settle();
    assert_eq!(r.lines()[..4], ["line 86", "line 87", "line 88", "line 89"]);
    assert!(r.lines()[4].ends_with("↓ 有新输出"), "{:?}", r.lines());
    // 点提示回到底部；提示之外的点不动。
    let click = |x: u32| Event::Mouse {
        window: W,
        mouse: MouseInput {
            button: 1,
            x,
            y: 4,
            ..Default::default()
        },
    };
    r.handle(click(0));
    assert!(r.model.scrolled(W));
    r.handle(click(19));
    assert!(!r.model.scrolled(W));
    assert_eq!(r.lines()[0], "line 126");
    assert!(r.model.screen(W).unwrap().cursor.is_some());
    // 到顶、到底。
    r.scroll(ScrollBy::Top);
    r.settle();
    assert_eq!(r.lines()[0], "line 0");
    r.scroll(ScrollBy::HalfPageDown);
    assert_eq!(r.lines()[0], "line 2");
    r.scroll(ScrollBy::Bottom);
    assert!(!r.model.scrolled(W));
}

#[test]
fn rows_that_just_left_the_screen_stay_visible_while_they_are_fetched() {
    let mut r = Rig::new(20, 5, 1 << 20);
    r.write(&numbered(0..20));
    r.scroll(ScrollBy::Lines(1));
    r.settle();
    let before = r.lines();
    r.write(&numbered(20..23));
    // 还没有答复：画面照旧，不闪空行。
    assert_eq!(r.lines()[..4], before[..4]);
    assert!(!r.asked.is_empty());
    r.settle();
    assert_eq!(r.lines()[..4], before[..4]);
}

#[test]
fn typing_and_pasting_go_back_to_the_bottom() {
    for ev in [
        Event::Text {
            window: W,
            text: "a".into(),
        },
        Event::Paste {
            window: W,
            pane: "p".into(),
            text: "a".into(),
            confirmed: true,
        },
        Event::Key {
            window: W,
            key: Default::default(),
        },
    ] {
        let mut r = Rig::new(20, 5, 1 << 20);
        r.write(&numbered(0..20));
        r.scroll(ScrollBy::Lines(5));
        r.handle(ev);
        assert!(!r.model.scrolled(W));
        assert!(matches!(r.sent.last(), Some(Frame::PaneInput(_))));
    }
}

#[test]
fn the_wheel_goes_to_whoever_wants_it() {
    let inputs = |r: &mut Rig| -> Vec<pane_input::Event> {
        std::mem::take(&mut r.sent)
            .into_iter()
            .filter_map(|f| match f {
                Frame::PaneInput(i) => i.event,
                _ => None,
            })
            .collect()
    };
    let mut r = Rig::new(20, 5, 1 << 20);
    r.write(&numbered(0..50));
    inputs(&mut r);
    // 主屏、程序没要鼠标：翻看，一格三行。
    r.wheel(true, false);
    r.settle();
    assert_eq!(r.lines()[0], "line 43");
    r.wheel(false, false);
    assert!(!r.model.scrolled(W) && inputs(&mut r).is_empty());
    // 程序要鼠标：给程序；按着 Shift 仍然翻看，翻看中的滚轮也不给程序。
    r.write("\x1b[?1000h");
    r.wheel(true, false);
    assert!(matches!(inputs(&mut r)[..], [pane_input::Event::Mouse(_)]));
    r.wheel(true, true);
    r.wheel(true, false);
    assert!(r.model.scrolled(W) && inputs(&mut r).is_empty());
    r.scroll(ScrollBy::Bottom);
    // 备用屏：方向键；关了 `?1007` 就什么都不做（没有历史可翻）。
    r.write("\x1b[?1000l\x1b[?1049h");
    r.wheel(false, false);
    let keys = inputs(&mut r);
    assert_eq!(keys.len(), 3);
    assert!(matches!(&keys[0], pane_input::Event::Key(k) if k.key == NamedKey::Down as i32));
    r.write("\x1b[?1007l");
    r.wheel(true, false);
    assert!(!r.model.scrolled(W) && inputs(&mut r).is_empty());
}

#[test]
fn the_alternate_screen_and_a_lost_connection_end_or_pause_browsing() {
    let mut r = Rig::new(20, 5, 1 << 20);
    r.write(&numbered(0..50));
    r.scroll(ScrollBy::Lines(10));
    r.write("\x1b[?1049h");
    assert!(!r.model.scrolled(W));
    r.write("\x1b[?1049l");
    r.scroll(ScrollBy::Lines(10));
    assert_eq!(r.asked.len(), 1);
    // 断线时在路上的请求没有回复了：重连之后要能重新要。
    r.asked.clear();
    r.handle(Event::Disconnected);
    r.scroll(ScrollBy::Lines(1));
    assert!(r.asked.is_empty());
    r.handle(Event::Connected(Snapshot {
        instance: "i".into(),
        epoch: 1,
        panes: vec![PaneState {
            id: "p".into(),
            alive: true,
            ..Default::default()
        }],
        ..Default::default()
    }));
    r.sub = Subscription::new();
    r.frame();
    r.settle();
    assert_eq!(r.lines()[0], "line 35");
}

/// 随便输出、翻看、改尺寸、清历史，回复随便晚到：安静下来之后画面正好是那些行。
#[test]
fn random_browsing_settles_on_the_truth() {
    let mut seed = 0xDEAD_BEEF_1234_5677_u64;
    let mut rand = move |n: u64| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed % n
    };
    for _ in 0..60 {
        let mut r = Rig::new(12, 4, 6000);
        let mut n = 0;
        let mut checked = 0;
        for _ in 0..300 {
            match rand(16) {
                0..=4 => {
                    let k = 1 + rand(8) as u32;
                    r.write(&numbered(n..n + k));
                    n += k;
                }
                5 => r.write("\x1b[H\x1b[31mtop\x1b[m 中文\x1b[4;1H"),
                6..=8 => r.scroll(ScrollBy::Lines(rand(30) as i64 - 10)),
                9 => r.scroll(ScrollBy::HalfPageUp),
                10 => r.scroll(ScrollBy::Top),
                11 if rand(4) == 0 => r.write("\x1b[3J"),
                12 if rand(2) == 0 => {
                    r.term.resize(8 + rand(8) as u16, 2 + rand(5) as u16);
                    r.frame();
                }
                _ => {
                    r.answer();
                }
            }
            if rand(6) == 0 {
                r.settle();
                // 让提示消失，只比内容。
                let range = r.term.history_range();
                let Some(grid) = r.model.screen(W) else {
                    continue;
                };
                let rows: Vec<&[RenderCell]> = grid.cells.chunks(usize::from(grid.cols)).collect();
                let last = rows.len() - 1;
                if !r.model.scrolled(W) {
                    let want = r.truth(range.end);
                    assert!(rows.iter().zip(&want).all(|(a, b)| text(a) == text(b)));
                    continue;
                }
                // 位置由画面认：一定等于从某个行号起的一屏。
                let found = (range.first..range.end).any(|top| {
                    let want = r.truth(top);
                    rows[..last].iter().zip(&want).all(|(a, b)| a == b)
                });
                assert!(found, "{:?}", r.lines());
                checked += 1;
            }
        }
        assert!(checked > 0);
    }
}

/// 停在上面不动、底下狂输出：手上留着的行有上限；没人翻看了就清空。
#[test]
fn browsing_during_a_flood_does_not_pile_up_rows() {
    let mut r = Rig::new(20, 5, 1 << 20);
    r.write(&numbered(0..50));
    r.handle(Event::WindowOpened {
        window: 2,
        cols: 0,
        rows: 0,
    });
    r.scroll(ScrollBy::Top);
    r.settle();
    for i in 0..500 {
        r.write(&numbered(i * 5..i * 5 + 5));
        r.settle();
    }
    let held = r.model.mirror(W).unwrap().cached_rows();
    assert!((5..200).contains(&held), "{held}");
    // 翻看的窗口关了，另一个还看着同一个 pane。
    r.handle(Event::WindowClosed(W));
    for i in 0..50 {
        r.write(&numbered(i * 5..i * 5 + 5));
    }
    assert_eq!(r.model.mirror(2).unwrap().cached_rows(), 0);
}

#[test]
fn clicking_the_hint_does_not_leak_a_release_to_the_program() {
    let mut r = Rig::new(20, 5, 1 << 20);
    r.write(&(numbered(0..50) + "\x1b[?1000h"));
    r.scroll(ScrollBy::Lines(5));
    r.write(&numbered(50..52));
    r.sent.clear();
    for kind in [0, 1] {
        r.handle(Event::Mouse {
            window: W,
            mouse: MouseInput {
                kind,
                button: 1,
                x: 19,
                y: 4,
                ..Default::default()
            },
        });
    }
    assert!(!r.model.scrolled(W));
    assert!(!r.sent.iter().any(|f| matches!(f, Frame::PaneInput(_))));
}

#[test]
fn a_paste_that_arrives_after_switching_panes_is_dropped() {
    let mut r = Rig::new(20, 5, 1 << 20);
    r.sent.clear();
    r.handle(Event::Paste {
        window: W,
        pane: "other".into(),
        text: "rm -rf /".into(),
        confirmed: true,
    });
    assert!(r.sent.is_empty());
}

// ---- 选区（S5a 计划 2） ----

impl Rig {
    fn point(&mut self, what: Pointer, x: u16, y: i32) {
        self.handle(Event::Pointer {
            window: W,
            what,
            y,
            cell: x,
            edge: x,
        });
    }

    fn select(&mut self, from: (u16, i32), to: (u16, i32)) {
        let press = Pointer::Press {
            clicks: 1,
            block: false,
        };
        self.point(press, from.0, from.1);
        self.point(Pointer::Drag, to.0, to.1);
        self.point(Pointer::Release, to.0, to.1);
    }

    /// 复制：把请求交给「daemon」答，返回要写进剪贴板的 (文本, 是不是主选区)。
    fn copy(&mut self) -> Option<(String, bool)> {
        self.handle(Event::Copy(W));
        self.answer_text()
    }

    fn answer_text(&mut self) -> Option<(String, bool)> {
        let i = self
            .sent
            .iter()
            .position(|f| matches!(f, Frame::TextFetch(_)))?;
        let Frame::TextFetch(f) = self.sent.remove(i) else {
            unreachable!()
        };
        let data = selection_text(&f.pane, &self.term, &f);
        self.handle(Event::SelectionText(data))
            .into_iter()
            .find_map(|e| match e {
                Effect::SetClipboard { text, primary, .. } => Some((text, primary)),
                _ => None,
            })
    }
}

fn clip(s: &str) -> Option<(String, bool)> {
    Some((s.to_string(), false))
}

#[test]
fn a_selection_follows_its_text_and_can_reach_into_history() {
    let mut r = Rig::new(20, 5, 1 << 20);
    r.write(&numbered(0..20));
    assert_eq!(r.copy(), None, "nothing selected");
    // 屏幕是 16–19 与空行。
    r.select((5, 1), (4, 2));
    assert_eq!(r.model.selected_cells(W), [[1, 5, 20], [2, 0, 4]]);
    assert_eq!(r.copy(), clip("17\nline"));
    // 新输出把它往上推、推进历史：选的还是那些字。
    r.write(&numbered(20..22));
    assert_eq!(r.model.selected_cells(W), [[0, 0, 4]]);
    r.write(&numbered(22..30));
    assert!(r.model.selected_cells(W).is_empty());
    assert_eq!(r.copy(), clip("17\nline"));
    // 往上拖出画面：跟着滚，选进历史里。
    let press = Pointer::Press {
        clicks: 1,
        block: false,
    };
    r.point(press, 6, 0);
    for _ in 0..4 {
        r.point(Pointer::Drag, 3, -2);
        r.settle();
    }
    assert_eq!(r.lines()[0], "line 18");
    r.point(Pointer::Release, 3, -2);
    let (text, _) = r.copy().unwrap();
    assert!(
        text.starts_with("line 18\nline 19\n") && text.ends_with("\nline 2"),
        "{text}"
    );
    // 单击取消。
    r.point(press, 0, 0);
    r.point(Pointer::Release, 0, 0);
    assert!(!r.model.has_selection(W));
}

#[test]
fn double_and_triple_clicks_and_blocks() {
    let mut r = Rig::new(10, 5, 1 << 20);
    r.write("cd /a/b-c/def x\r\nzz\r\n");
    let click = |r: &mut Rig, clicks, x, y| {
        r.point(
            Pointer::Press {
                clicks,
                block: false,
            },
            x,
            y,
        );
        r.point(Pointer::Release, x, y);
    };
    click(&mut r, 2, 5, 0);
    assert_eq!(r.copy(), clip("/a/b-c/def"));
    click(&mut r, 3, 1, 1);
    assert_eq!(r.copy(), clip("cd /a/b-c/def x"));
    // 按着 Alt 拖一块。
    let press = Pointer::Press {
        clicks: 1,
        block: true,
    };
    r.point(press, 0, 0);
    r.point(Pointer::Drag, 2, 2);
    assert_eq!(r.copy(), clip("cd\nde\nzz"));
}

#[test]
fn a_selection_ends_when_its_text_changes() {
    let start = || {
        let mut r = Rig::new(20, 5, 1 << 20);
        r.write(&(numbered(0..20) + "tail"));
        r.select((0, 1), (7, 1));
        assert!(r.model.has_selection(W));
        r
    };
    // 别的地方变了：留着。同一行没选中的部分也算别的地方。
    let mut r = start();
    r.write("\x1b[4;1HXX\x1b[2;12HYY");
    assert!(r.model.has_selection(W));
    for change in [
        "\x1b[2;3HX",
        "\x1b[2J",
        "\x1b[3J",
        "\x1b[?1049h\x1b[2J",
        "\x1b[2;1H\x1b[L",
    ] {
        let mut r = start();
        r.write(change);
        assert!(!r.model.has_selection(W), "{change:?}");
    }
    // 断线时要了还没到的文本不会落到下一个请求头上。
    let mut r = start();
    r.handle(Event::Copy(W));
    r.handle(Event::Disconnected);
    r.sent.clear();
    assert_eq!(r.answer_text(), None);
}

#[test]
fn releasing_the_button_fills_the_primary_selection_where_there_is_one() {
    let mut r = Rig::new(20, 5, 1 << 20);
    r.write("hello");
    r.select((0, 0), (4, 0));
    assert_eq!(r.answer_text(), None);
    r.model.set_primary(true);
    r.select((0, 0), (4, 0));
    assert_eq!(r.answer_text(), Some(("hell".into(), true)));
}

#[test]
fn multi_line_pastes_are_confirmed_unless_the_program_brackets_them() {
    let paste = |r: &mut Rig, text: &str, confirmed| {
        r.sent.clear();
        let fx = r.handle(Event::Paste {
            window: W,
            pane: "p".into(),
            text: text.into(),
            confirmed,
        });
        let asked = fx.iter().any(|e| matches!(e, Effect::ConfirmPaste { .. }));
        let sent = r.sent.iter().any(|f| matches!(f, Frame::PaneInput(_)));
        (asked, sent)
    };
    let mut r = Rig::new(20, 5, 1 << 20);
    assert_eq!(paste(&mut r, "one line", false), (false, true));
    assert_eq!(paste(&mut r, "a\nb", false), (true, false));
    assert_eq!(paste(&mut r, "a\r", false), (true, false));
    assert_eq!(paste(&mut r, "a\nb", true), (false, true));
    r.write("\x1b[?2004h");
    assert_eq!(paste(&mut r, "a\nb", false), (false, true));
}

/// 高亮的格子和复制出来的文本是同一批字（不算空白与换行）。
#[test]
fn what_is_highlighted_is_what_is_copied() {
    let mut seed = 0xA5A5_1234_9876_0F0F_u64;
    let mut rand = move |n: u64| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed % n
    };
    let mut r = Rig::new(13, 6, 1 << 20);
    for _ in 0..3000 {
        let n = rand(30) as usize;
        let mut s: String = (0..n)
            .map(|_| ['a', '中', ' ', '-', 'é', '文'][rand(6) as usize])
            .collect();
        if rand(3) > 0 {
            s += "\r\n";
        }
        r.write(&s);
        if rand(4) == 0 {
            r.scroll(ScrollBy::Lines(rand(12) as i64 - 4));
            r.settle();
        }
        let press = Pointer::Press {
            clicks: 1 + rand(3) as u8,
            block: rand(3) == 0,
        };
        let scrolled = r.model.scrolled(W);
        r.point(press, rand(13) as u16, rand(6) as i32);
        if scrolled != r.model.scrolled(W) {
            continue; // 正好点在「有新输出」上：回到底部，不动选区
        }
        r.point(Pointer::Drag, rand(13) as u16, rand(6) as i32);
        r.point(Pointer::Release, 0, 0);
        let grid = r.model.screen(W).unwrap();
        // 右下角的提示盖住了几格内容，这一轮不比。
        if r.lines()[5].ends_with("新输出") {
            continue;
        }
        let shown: String = r
            .model
            .selected_cells(W)
            .iter()
            .flat_map(|[y, from, to]| (*from..*to).map(|x| (x, *y)).collect::<Vec<_>>())
            .map(|(x, y)| grid.cell(x, y).text().to_string())
            .collect();
        let got = r.copy().map_or(String::new(), |(text, _)| text);
        let plain = |s: &str| -> String { s.chars().filter(|c| !c.is_whitespace()).collect() };
        // 词、逻辑行可能伸到画面外面：那时画面上的是复制出来的一段。
        assert!(plain(&got).contains(&plain(&shown)), "{shown:?} vs {got:?}");
        if matches!(press, Pointer::Press { clicks: 1, .. }) {
            assert_eq!(plain(&shown), plain(&got));
        }
    }
}

#[test]
fn a_row_that_changes_and_scrolls_away_in_one_frame_ends_the_selection() {
    let start = || {
        let mut r = Rig::new(20, 5, 1 << 20);
        r.write("progress 10%\r\nother");
        r.select((0, 0), (12, 0));
        r
    };
    let mut r = start();
    r.write(&format!(
        "\x1b[H\x1b[2Kprogress 99%\x1b[5;1H{}",
        numbered(0..8)
    ));
    assert!(!r.model.has_selection(W));
    // 只是滚走了：留着。
    let mut r = start();
    r.write(&format!("\x1b[5;1H{}", numbered(0..8)));
    assert_eq!(r.copy(), clip("progress 10%"));
}

#[test]
fn a_new_daemon_ends_browsing_and_selections() {
    let mut r = Rig::new(20, 5, 1 << 20);
    r.write(&numbered(0..20));
    r.select((0, 0), (4, 0));
    r.scroll(ScrollBy::Lines(3));
    r.handle(Event::Disconnected);
    assert!(r.model.has_selection(W) && r.model.scrolled(W));
    r.handle(Event::Connected(Snapshot {
        instance: "another".into(),
        epoch: 1,
        panes: vec![PaneState {
            id: "p".into(),
            alive: true,
            ..Default::default()
        }],
        ..Default::default()
    }));
    assert!(!r.model.has_selection(W) && !r.model.scrolled(W));
}

#[test]
fn copies_go_out_one_at_a_time() {
    let mut r = Rig::new(20, 5, 1 << 20);
    r.write("hello world");
    let fetches = |r: &Rig| {
        let is = |f: &&Frame| matches!(f, Frame::TextFetch(_));
        r.sent.iter().filter(is).count()
    };
    r.select((0, 0), (5, 0));
    for _ in 0..10 {
        r.handle(Event::Copy(W));
    }
    assert_eq!(fetches(&r), 1);
    // 等着的时候换了选区再复制：排队的换成最新的。
    r.select((6, 0), (11, 0));
    r.handle(Event::Copy(W));
    assert_eq!(r.answer_text(), clip("hello"));
    assert_eq!(r.answer_text(), clip("world"));
    assert_eq!((fetches(&r), r.answer_text()), (0, None));
}

#[test]
fn a_block_keeps_its_columns_outside_the_canvas() {
    let mut r = Rig::new(10, 3, 1 << 20);
    r.write("abcdef\r\nghijkl");
    let press = Pointer::Press {
        clicks: 1,
        block: true,
    };
    r.point(press, 1, 0);
    r.point(Pointer::Drag, 3, 5);
    assert_eq!(r.copy(), clip("bc\nhi\n"));
}

#[test]
fn every_button_sent_down_is_sent_up() {
    let mut r = Rig::new(20, 5, 1 << 20);
    r.write("\x1b[?1000h");
    r.sent.clear();
    for (kind, button) in [(0, 1), (0, 3), (1, 1), (1, 3), (1, 2)] {
        r.handle(Event::Mouse {
            window: W,
            mouse: MouseInput {
                kind,
                button,
                ..Default::default()
            },
        });
    }
    // 中键的松开没有对应的按下：不发。
    let sent = r.sent.iter().filter(|f| matches!(f, Frame::PaneInput(_)));
    assert_eq!(sent.count(), 4);
}

// ---- 链接与程序写剪贴板（S5a 计划 3） ----

fn hover(r: &mut Rig, at: Option<(u16, u16)>) -> Vec<Effect> {
    r.handle(Event::Hover { window: W, at })
}

#[test]
fn hovering_a_link_shows_where_it_really_goes() {
    let mut r = Rig::new(40, 4, 1 << 20);
    r.write("\x1b]8;;https://real.example/x\x1b\\https://fake.com\x1b]8;;\x1b\\ text");
    let fx = hover(&mut r, Some((0, 3)));
    assert!(fx.contains(&Effect::LinkPointer {
        window: W,
        on: true
    }));
    assert_eq!(r.model.link(W), Some("https://real.example/x"));
    assert_eq!(r.model.link_cells(W), [[0, 0, 16]]);
    assert_eq!(r.lines()[3], "https://real.example/x");
    // 画面变了：底下不再是链接。
    let fx = {
        r.term.feed(b"\x1b[2J", &mut Vec::new());
        let Some(Update::Delta(d)) = next_update("p", &r.term, &mut r.sub) else {
            panic!()
        };
        r.handle(Event::Screen(ScreenFrameIn::Delta(d)))
    };
    assert!(fx.contains(&Effect::LinkPointer {
        window: W,
        on: false
    }));
    assert_eq!(r.model.link(W), None);
    // 链接就在底行：地址画到顶行去。太长的截断，留开头。
    let long = format!("https://a.com/{}", "y".repeat(60));
    r.write(&format!("\x1b[4;1H\x1b]8;;{long}\x1b\\here\x1b]8;;\x1b\\"));
    hover(&mut r, Some((3, 1)));
    assert_eq!(r.lines()[0], format!("{}…", &long[..39]));
    assert_eq!(r.lines()[3], "here");
    hover(&mut r, None);
    assert_eq!((r.model.link(W), r.lines()[0].as_str()), (None, ""));
    // 翻看历史时也认得。
    r.write(&format!(
        "\x1b[2J\x1b[Hsee https://old.com/a\r\n{}",
        numbered(0..20)
    ));
    r.scroll(ScrollBy::Top);
    r.settle();
    hover(&mut r, Some((0, 6)));
    assert_eq!(r.model.link(W), Some("https://old.com/a"));
}

#[test]
fn programs_write_the_clipboard_only_by_the_rules() {
    use berth_ui_model::model::ProgramClipboard;
    use term_proto::msg::ClipboardWrite;
    let ask = |r: &mut Rig, pane: &str| {
        r.handle(Event::ProgramClipboard(ClipboardWrite {
            pane: pane.into(),
            text: "new".into(),
            primary: false,
        }))
    };
    let wrote = |fx: &[Effect]| fx.iter().any(|e| matches!(e, Effect::SetClipboard { .. }));
    let mut r = Rig::new(40, 4, 1 << 20);
    let fx = ask(&mut r, "p");
    assert!(wrote(&fx));
    // 写了要让用户看见，过一会儿自己消失；过期的是旧的那条时不动新的。
    assert!(
        r.lines()[0].ends_with("程序写入了剪贴板（3 字节）"),
        "{:?}",
        r.lines()
    );
    let id = |fx: &[Effect]| {
        fx.iter()
            .find_map(|e| match e {
                Effect::Toast { id, .. } => Some(*id),
                _ => None,
            })
            .unwrap()
    };
    // 没有 pane 时提示写在落地页上（侧栏刷新时带过去）：出现、消失都要刷新侧栏。
    let sidebar = |fx: &[Effect]| fx.iter().any(|e| matches!(e, Effect::RedrawSidebar));
    assert!(sidebar(&fx));
    let (old, new) = (id(&fx), id(&ask(&mut r, "p")));
    r.handle(Event::ToastExpired { window: W, id: old });
    assert!(!r.lines()[0].is_empty());
    let gone = r.handle(Event::ToastExpired { window: W, id: new });
    assert!(sidebar(&gone));
    assert!(r.lines()[0].is_empty());
    // 别的 pane、窗口失去焦点之后才到的、用户禁了的：都不写。
    assert!(!wrote(&ask(&mut r, "other")));
    r.model.set_program_clipboard(ProgramClipboard::Deny);
    assert!(ask(&mut r, "p").is_empty());
    r.model.set_program_clipboard(ProgramClipboard::Ask);
    let fx = ask(&mut r, "p");
    assert!(!wrote(&fx) && matches!(fx[..], [Effect::ConfirmClipboard { .. }]));
    r.model.set_program_clipboard(ProgramClipboard::Allow);
    r.handle(Event::WindowBlurred(W));
    assert!(!wrote(&ask(&mut r, "p")));
}

/// 程序想让用户看不到真实地址的几种办法。
#[test]
fn the_real_address_cannot_be_hidden() {
    let link = |uri: &str| format!("\x1b]8;;{uri}\x1b\\here\x1b]8;;\x1b\\");
    // 主机名画不全：看着像另一个网站。
    let mut r = Rig::new(40, 4, 1 << 20);
    let fake = format!("https://accounts.google.com.{}.evil.com/", "a".repeat(40));
    r.write(&link(&fake));
    hover(&mut r, Some((0, 1)));
    assert!(!r.model.link_is_readable(W));
    r.write(&format!(
        "\x1b[H{}",
        link(&format!("https://a.com/{}", "b".repeat(90)))
    ));
    assert!(r.model.link_is_readable(W));
    // 「有新输出」与写剪贴板的提示让位。
    r.write(&numbered(0..20));
    r.scroll(ScrollBy::Top);
    r.settle();
    r.write(&numbered(20..22));
    hover(&mut r, Some((0, 1)));
    assert!(r.lines()[3].starts_with("https://a.com/bbb") && !r.lines()[3].contains("新输出"));
    r.scroll(ScrollBy::Bottom);
    r.write(&format!(
        "\x1b[4;1H{}",
        link("https://google.com.evil.example/x")
    ));
    hover(&mut r, Some((3, 1)));
    r.handle(Event::ProgramClipboard(term_proto::msg::ClipboardWrite {
        pane: "p".into(),
        text: "x".into(),
        primary: false,
    }));
    assert!(r.lines()[0].starts_with("https://google.com.evil.example/x"));
    // 前景、背景改成同色：提示的颜色是写死的。
    let grid = r.model.screen(W).unwrap();
    let cell = grid.cell(0, 0);
    assert!(matches!(
        (cell.fg(), cell.bg()),
        (term_core::Color::Rgb(..), term_core::Color::Rgb(..))
    ));
    assert_ne!(cell.fg(), cell.bg());
}

/// 显示地址的那一行不画图片：不然可以拿一张图盖住它。
#[test]
fn images_do_not_cover_the_address() {
    use term_core::graphics::{ImageError, ImageHost, LoadRequest, LoadedImage};
    struct Host;
    impl ImageHost for Host {
        fn load(&mut self, r: &LoadRequest<'_>) -> Result<LoadedImage, ImageError> {
            Ok(LoadedImage {
                handle: 5,
                width: r.width,
                height: r.height,
                bytes: 1,
            })
        }
        fn free(&mut self, _: u64) {}
    }
    let mut r = Rig::new(40, 4, 1 << 20);
    r.term.set_cell_pixels(10, 20);
    r.term.set_image_host(Some(Box::new(Host)), 1 << 20);
    r.write("https://a.com\x1b[2;1H\x1b_Ga=T,s=10,v=60,f=24,C=1;\x1b\\");
    assert_eq!(r.model.screen_images(W).len(), 1);
    hover(&mut r, Some((0, 1)));
    assert!(r.model.screen_images(W).is_empty());
    hover(&mut r, None);
    assert_eq!(r.model.screen_images(W).len(), 1);
}

// ---- 设置（S5a 计划 4） ----

#[test]
fn settings_change_word_selection_and_copying() {
    let mut r = Rig::new(20, 5, 1 << 20);
    r.write("a-b c");
    let click = |r: &mut Rig| {
        r.point(
            Pointer::Press {
                clicks: 2,
                block: false,
            },
            0,
            0,
        );
        r.point(Pointer::Release, 0, 0);
    };
    click(&mut r);
    assert_eq!(r.answer_text(), None, "copying needs a key by default");
    r.model.set_word_chars("");
    r.model.set_copy_on_select(true);
    click(&mut r);
    assert_eq!(r.answer_text(), clip("a"));
    // 换了主题：重新订阅，带上新的颜色。
    r.model.set_theme(1, 2, 3);
    r.sent.clear();
    r.handle(Event::ThemeChanged);
    let theme = r.sent.iter().find_map(|f| match f {
        Frame::Subscribe(s) => s.theme.clone(),
        _ => None,
    });
    assert_eq!(theme.map(|t| (t.fg, t.bg, t.cursor)), Some((1, 2, 3)));
}

/// pane 比窗口大（别处 attach 着）：地址画在看得见的地方，画不全的照样算画不全。
#[test]
fn the_address_is_drawn_where_the_window_can_show_it() {
    let mut r = Rig::new(60, 12, 1 << 20);
    r.handle(Event::CanvasResized {
        window: W,
        cols: 30,
        rows: 6,
    });
    r.write("\x1b]8;;https://accounts.google.com.aaaaaaaa.evil.com/\x1b\\here\x1b]8;;\x1b\\");
    hover(&mut r, Some((0, 1)));
    assert_eq!(r.lines()[5], "https://accounts.google.com.a…");
    assert!(r.lines()[11].is_empty());
    assert!(!r.model.link_is_readable(W));
    r.handle(Event::CanvasResized {
        window: W,
        cols: 60,
        rows: 12,
    });
    assert!(r.model.link_is_readable(W));
}

// ---- 命令标记（S5c 计划 1） ----

#[test]
fn failed_commands_are_marked_even_after_scrolling_away() {
    let run = |exit: i32, lines: u32| {
        format!(
            "\x1b]133;A\x07$ x\r\n\x1b]133;C\x07{}\x1b]133;D;{exit}\x07",
            numbered(0..lines)
        )
    };
    let mut r = Rig::new(20, 6, 1 << 20);
    // 成功的、Ctrl+C 的不标。
    r.write(&(run(0, 0) + &run(130, 0) + &run(2, 0)));
    assert_eq!(r.model.failed_rows(W), [2]);
    // 还在跑的时候就滚进了历史；窗口翻上去看着它，之后才失败。
    r.write("\x1b]133;A\x07$ make\r\n\x1b]133;C\x07");
    r.write(&numbered(0..30));
    r.scroll(ScrollBy::Top);
    r.settle();
    assert_eq!(r.model.failed_rows(W), [2]);
    r.write("\x1b]133;D;1\x07");
    assert_eq!(r.model.failed_rows(W), [2, 3]);
    // 重新取到的也一样。
    r.scroll(ScrollBy::Bottom);
    assert!(r.model.failed_rows(W).is_empty());
    r.scroll(ScrollBy::Top);
    r.settle();
    assert_eq!(r.model.failed_rows(W), [2, 3]);
}

// ---- 跳转与复制（S5c 计划 2） ----

impl Rig {
    /// 按一下，「daemon」当场答。返回写进剪贴板的。
    fn press(&mut self, key: CommandKey) -> Option<String> {
        let mut fx = self.handle(Event::Command { window: W, key });
        // 画面顶上那条的请求也在队里：都答完。
        while let Some(c) = self.answer_command() {
            fx.extend(c);
        }
        let direct = fx.into_iter().find_map(|e| match e {
            Effect::SetClipboard { text, .. } => Some(text),
            _ => None,
        });
        direct.or_else(|| Some(self.answer_text()?.0))
    }

    fn answer_command(&mut self) -> Option<Vec<Effect>> {
        let is = |f: &Frame| matches!(f, Frame::CommandFetch(_));
        let i = self.sent.iter().position(is)?;
        let Frame::CommandFetch(f) = self.sent.remove(i) else {
            unreachable!()
        };
        let info = command_info(&f.pane, &self.term, &f);
        let fx = self.handle(Event::CommandFound(info));
        self.settle();
        Some(fx)
    }

    fn says(&self, what: &str) -> bool {
        self.lines()[0].contains(what)
    }
}

fn shell_run(cmd: &str, output: &str, exit: i32) -> String {
    format!(
        "\x1b]133;A\x07$ {cmd}\r\n\x1b]133;C;cmdline_url={}\x07{output}\x1b]133;D;{exit}\x07",
        cmd.replace(' ', "%20")
    )
}

const PROMPT: &str = "\x1b]133;A\x07$ ";

#[test]
fn jumping_goes_from_command_to_command() {
    let mut r = Rig::new(50, 6, 1 << 20);
    r.press(CommandKey::Previous);
    assert!(r.says("没有命令标记"), "{:?}", r.lines());
    let cmds: String = (0..4)
        .map(|i| shell_run(&format!("cmd {i}"), &numbered(0..10), 0))
        .collect();
    r.write(&(cmds + PROMPT));
    let first = |r: &Rig| r.lines()[0].split("  ").next().unwrap().to_string();
    for i in (0..4).rev() {
        r.press(CommandKey::Previous);
        assert!(
            first(&r).starts_with(&format!("$ cmd {i}")),
            "{:?}",
            r.lines()
        );
        assert_eq!(r.model.current_command(W), Some(0));
    }
    r.press(CommandKey::Previous);
    assert!(r.says("上面没有命令了"));
    r.press(CommandKey::Next);
    assert!(first(&r).starts_with("$ cmd 1"));
    // 自己翻到别处：从画面边上接着找。
    r.scroll(ScrollBy::HalfPageDown);
    r.scroll(ScrollBy::HalfPageDown);
    r.scroll(ScrollBy::HalfPageDown);
    r.settle();
    assert_eq!(r.model.current_command(W), None);
    r.press(CommandKey::Previous);
    assert!(first(&r).starts_with("$ cmd 1"), "{:?}", r.lines());
    // 往下跳过最后一条：回到底部。
    for _ in 0..3 {
        r.press(CommandKey::Next);
    }
    assert!(!r.model.scrolled(W) && r.model.current_command(W).is_none());
}

#[test]
fn a_command_near_the_bottom_is_marked_in_place() {
    let mut r = Rig::new(30, 8, 1 << 20);
    let cmds = shell_run("a", "1\r\n", 0) + &shell_run("b", "2\r\n", 0);
    r.write(&(cmds + PROMPT));
    r.press(CommandKey::Previous);
    assert_eq!(
        (r.model.current_command(W), r.model.scrolled(W)),
        (Some(2), false)
    );
    r.press(CommandKey::Previous);
    assert_eq!(r.model.current_command(W), Some(0));
    // 打字：不再指着它。
    r.handle(Event::Text {
        window: W,
        text: "x".into(),
    });
    assert_eq!(r.model.current_command(W), None);
}

#[test]
fn copying_gives_the_output_then_the_command() {
    let mut r = Rig::new(50, 6, 1 << 20);
    r.write(&(shell_run("make test", &numbered(0..9), 2) + &shell_run("true", "", 0) + PROMPT));
    // 最近跑完的那条没有输出：剪贴板不动。
    assert_eq!(r.press(CommandKey::CopyOutput), None);
    assert!(r.says("true 没有输出"));
    r.press(CommandKey::Previous);
    r.press(CommandKey::Previous);
    let output = numbered(0..9).replace("\r\n", "\n");
    let got = r.press(CommandKey::CopyOutput);
    assert_eq!(got.as_deref(), Some(output.trim_end()));
    assert!(r.says("已复制 make test 的输出（9 行）"), "{:?}", r.lines());
    assert!(r.model.has_selection(W));
    // 再按复制命令，第三次又是输出。
    assert_eq!(
        r.press(CommandKey::CopyOutput).as_deref(),
        Some("make test")
    );
    assert!(
        r.press(CommandKey::CopyOutput)
            .unwrap()
            .starts_with("line 0")
    );
    // 跳到别的命令之后，不会把那条当成「再按一次」。
    r.write(&format!("\r\n{}{PROMPT}", shell_run("ls", "x\r\ny\r\n", 0)));
    r.scroll(ScrollBy::Bottom);
    assert_eq!(r.press(CommandKey::CopyOutput).as_deref(), Some("x\ny"));
}

#[test]
fn a_late_answer_does_nothing() {
    let mut r = Rig::new(30, 5, 1 << 20);
    r.write(&(shell_run("a", &numbered(0..9), 0) + PROMPT));
    let key = CommandKey::CopyOutput;
    // 没答之前再按不算。
    r.handle(Event::Command { window: W, key });
    r.handle(Event::Command { window: W, key });
    let asked = |r: &Rig| {
        let is = |f: &&Frame| matches!(f, Frame::CommandFetch(_));
        r.sent.iter().filter(is).count()
    };
    assert_eq!(asked(&r), 1);
    // 答复在路上时历史清空了：行号作废。
    r.write("\x1b[3J");
    let fx = r.answer_command().unwrap();
    assert!(!fx.iter().any(|e| matches!(e, Effect::SetClipboard { .. })));
    assert!(!r.model.has_selection(W));
    // 断线时在路上的不会再答了：重连后照样能用。
    r.handle(Event::Command { window: W, key });
    r.sent.clear();
    r.handle(Event::Disconnected);
    r.handle(Event::Command { window: W, key });
    assert_eq!(asked(&r), 0);
}

#[test]
fn messages_do_not_claim_what_did_not_happen() {
    let mut r = Rig::new(50, 6, 1 << 20);
    r.write(&(shell_run("echo", "\r\n", 0) + &shell_run("seq", &numbered(0..9), 0) + PROMPT));
    // 从最上面往下：第一条就在第一行，别跳过它。
    r.scroll(ScrollBy::Top);
    r.settle();
    r.press(CommandKey::Next);
    assert!(r.lines()[0].starts_with("$ echo"), "{:?}", r.lines());
    // 输出只有一个换行：没有东西可复制。
    assert_eq!(r.press(CommandKey::CopyOutput), None);
    assert!(r.says("echo 没有输出"));
    // 新的 `epoch` 那一帧先到、按旧 `epoch` 问的答复后到：当作没按。
    r.handle(Event::ToastExpired { window: W, id: 1 });
    let key = CommandKey::CopyOutput;
    r.handle(Event::Command { window: W, key });
    r.write("\x1b[3J");
    r.answer_command();
    assert!(!r.says("没有命令标记"), "{:?}", r.lines());
}

// ---- 查找（S5c 计划 3） ----

impl Rig {
    /// 「daemon」答一个查找请求。
    fn answer_find(&mut self) -> bool {
        let is = |f: &Frame| matches!(f, Frame::FindFetch(_));
        assert!(self.sent.iter().filter(|f| is(f)).count() <= 1);
        let Some(i) = self.sent.iter().position(is) else {
            return false;
        };
        let Frame::FindFetch(f) = self.sent.remove(i) else {
            unreachable!()
        };
        let hits = find_hits(&f.pane, &self.term, &f);
        self.handle(Event::Found(hits));
        self.settle();
        true
    }

    fn find(&mut self, text: &str) {
        self.handle(Event::FindText {
            window: W,
            text: text.into(),
        });
        while self.answer_find() {}
    }

    fn step(&mut self, up: bool) {
        self.handle(Event::FindStep { window: W, up });
        self.settle();
        while self.answer_find() {}
    }

    fn status(&self) -> String {
        self.model.find_view(W).unwrap().status
    }

    /// 画面上现在这一处的文字。
    fn now(&self) -> String {
        let lines = self.model.screen(W).unwrap();
        let cells = self.model.found_cells(W).1;
        let mut out = String::new();
        for s in cells {
            for x in s[1]..s[2] {
                out.push_str(lines.cell(x, s[0]).text());
            }
        }
        out
    }
}

#[test]
fn finding_walks_through_the_history() {
    let mut r = Rig::new(40, 6, 1 << 20);
    r.write(&numbered(0..100));
    r.handle(Event::FindOpen(W));
    assert_eq!(r.status(), "");
    r.find("LINE 1".to_lowercase().as_str());
    // 「line 1」「line 10」到「line 19」。
    assert_eq!(r.status(), "第 1 处，共 11 处");
    assert_eq!(r.now(), "line 1");
    assert!(r.lines().iter().any(|l| l.starts_with("line 19")));
    r.step(true);
    assert_eq!(r.status(), "第 2 处，共 11 处");
    // 往下到头：绕到最旧的一处。
    r.step(false);
    r.step(false);
    assert_eq!(r.status(), "第 11 处，共 11 处");
    assert!(r.lines()[1].starts_with("line 1"), "{:?}", r.lines());
    r.step(true);
    assert_eq!(r.status(), "第 1 处，共 11 处");
    // 多打一个字：还是这一处；大写字母才区分大小写。
    r.find("line 19");
    assert_eq!(
        (r.status().as_str(), r.now().as_str()),
        ("第 1 处，共 1 处", "line 19")
    );
    r.find("Line 19");
    assert_eq!(r.status(), "没有找到");
    r.step(true);
    r.find("");
    assert_eq!(r.status(), "");
    // 关掉再开：记得上次找的。
    r.find("line 5");
    r.handle(Event::FindClose(W));
    assert!(r.model.find_view(W).is_none());
    assert!(r.model.found_cells(W).0.is_empty());
    r.handle(Event::FindOpen(W));
    while r.answer_find() {}
    assert_eq!(r.model.find_view(W).unwrap().text, "line 5");
    // 从画面底部往上找：画面还停在最上面，最近的是最旧的那一处。
    assert_eq!(r.status(), "第 11 处，共 11 处");
}

#[test]
fn output_while_finding_neither_moves_nor_loses_hits() {
    let mut r = Rig::new(20, 5, 1 << 20);
    r.write(&numbered(0..60));
    r.handle(Event::FindOpen(W));
    r.find("line 3");
    assert_eq!(r.status(), "第 1 处，共 11 处");
    let view = r.lines();
    // 一边来新的一边找，折行的也来几条。
    for i in 0..30 {
        r.write(&format!("........ new line 3{i}\r\n"));
        r.answer_find();
    }
    while r.answer_find() {}
    assert_eq!(r.status(), "第 31 处，共 41 处");
    assert_eq!(r.lines()[..4], view[..4], "the view stays put");
    // 屏幕上的被擦掉：跟着少。
    r.write("\x1b[2J");
    while r.answer_find() {}
    let after = r.status();
    assert!(
        after.starts_with("第 2") && after.contains("共 3"),
        "{after}"
    );
    // 备用屏里只找备用屏；回来从头找。
    r.write("\x1b[?1049h\x1b[Hline 3 in vim");
    while r.answer_find() {}
    assert!(r.status().ends_with("共 1 处"), "{}", r.status());
    r.write("\x1b[?1049l");
    while r.answer_find() {}
    assert!(
        r.status().ends_with(after.split('，').nth(1).unwrap()),
        "{}",
        r.status()
    );
    // 清空历史。
    r.write("\x1b[3J\x1b[2J");
    while r.answer_find() {}
    assert_eq!(r.status(), "没有找到");
}

/// 一直有输出时，往上找历史的也往前走。
#[test]
fn constant_output_does_not_starve_the_search() {
    let mut r = Rig::new(20, 5, 64 << 20);
    r.write("needle\r\n");
    for _ in 0..80 {
        r.write(&"hay\r\n".repeat(1000));
    }
    r.handle(Event::FindOpen(W));
    r.handle(Event::FindText {
        window: W,
        text: "needle".into(),
    });
    for n in 0.. {
        assert!(n < 30, "{}", r.status());
        r.write("more\r\n");
        r.answer_find();
        if r.status() == "第 1 处，共 1 处" {
            break;
        }
    }
    assert!(r.model.scrolled(W));
    assert_eq!(r.now(), "needle");
}

#[test]
fn stale_results_are_dropped() {
    let mut r = Rig::new(20, 5, 1 << 20);
    r.write(&numbered(0..30));
    r.handle(Event::FindOpen(W));
    r.handle(Event::FindText {
        window: W,
        text: "line 1".into(),
    });
    let Some(Frame::FindFetch(old)) = r.sent.pop() else {
        panic!()
    };
    r.handle(Event::FindText {
        window: W,
        text: "line 2".into(),
    });
    let late = find_hits("p", &r.term, &old);
    r.handle(Event::Found(late));
    assert!(r.model.found_cells(W).0.is_empty());
    while r.answer_find() {}
    assert_eq!(r.status(), "第 1 处，共 11 处");
    // 断线：关掉。
    r.handle(Event::Disconnected);
    assert!(r.model.find_view(W).is_none());
}

/// 新开的 pane 还没有历史：第一处照样选中，没找完之前不说没有。
#[test]
fn the_first_hit_is_selected_without_any_history() {
    let mut r = Rig::new(20, 5, 1 << 20);
    r.write("needle\r\nneedle\r\n");
    r.handle(Event::FindOpen(W));
    r.handle(Event::FindText {
        window: W,
        text: "needle".into(),
    });
    assert_eq!(r.status(), "正在找");
    while r.answer_find() {}
    assert_eq!(r.status(), "第 1 处，共 2 处");
    r.find(&"x".repeat(300));
    assert_eq!(r.status(), "要找的文字太长");
}

#[test]
fn searching_again_does_not_move_the_view() {
    let mut r = Rig::new(20, 5, 1 << 20);
    r.write(&("needle\r\n".to_string() + &numbered(0..50)));
    r.handle(Event::FindOpen(W));
    r.find("needle");
    assert!(r.model.scrolled(W));
    r.scroll(ScrollBy::Bottom);
    // 进出备用屏之后从头找：人已经回到底部了，别把画面拽走。
    for s in ["\x1b[?1049h", "\x1b[?1049l"] {
        r.write(s);
        while r.answer_find() {}
    }
    assert!(!r.model.scrolled(W));
    assert!(r.status().ends_with("共 1 处"), "{}", r.status());
}

/// 行号对不上时等下一帧，不一直重发。
#[test]
fn a_stale_epoch_waits_for_the_next_frame() {
    let mut r = Rig::new(20, 5, 1 << 20);
    r.write(&("needle\r\n".to_string() + &numbered(0..50)));
    r.handle(Event::FindOpen(W));
    // daemon 那边清了历史，那一帧还没到。
    r.term.feed(b"\x1b[3J", &mut Vec::new());
    r.handle(Event::FindText {
        window: W,
        text: "line".into(),
    });
    assert!(r.answer_find());
    assert!(!r.answer_find(), "asked again without a new frame");
    r.frame();
    while r.answer_find() {}
    assert!(r.status().starts_with("第 1 处"), "{}", r.status());
}

// ---- 交给 agent、顶上那条（S6a） ----

impl Rig {
    /// 再加一个 pane（同一个 daemon）。
    fn add(&mut self, p: PaneState) {
        use term_proto::msg::{StateOp, StatePatch, state_op};
        self.handle(Event::Patch(StatePatch {
            epoch: 2,
            ops: vec![StateOp {
                op: Some(state_op::Op::UpsertPane(p)),
            }],
        }));
    }

    /// 按交给 agent 的键，「daemon」当场答。返回 (交给谁, 文字, 状态行)。
    fn hand_off(&mut self) -> Option<(String, String, String)> {
        let key = CommandKey::HandOff;
        let mut fx = self.handle(Event::Command { window: W, key });
        while let Some(more) = self.answer_command() {
            fx.extend(more);
        }
        let is_text = |f: &Frame| matches!(f, Frame::TextFetch(_));
        if let Some(i) = self.sent.iter().position(is_text) {
            let Frame::TextFetch(f) = self.sent.remove(i) else {
                unreachable!()
            };
            let data = selection_text(&f.pane, &self.term, &f);
            fx.extend(self.handle(Event::SelectionText(data)));
        }
        fx.into_iter().find_map(|e| match e {
            Effect::HandOff {
                target, text, note, ..
            } => Some((target, text, note)),
            _ => None,
        })
    }
}

fn agent(id: &str, worktree: &str) -> PaneState {
    use term_proto::msg::{AgentState, PaneStatus};
    PaneState {
        id: id.into(),
        argv: vec!["claude".into()],
        alive: true,
        worktree: worktree.into(),
        status: Some(PaneStatus {
            state: AgentState::Idle as i32,
            ..Default::default()
        }),
        ..Default::default()
    }
}

#[test]
fn a_failed_command_goes_to_the_agent_in_the_same_worktree() {
    let mut r = Rig::new(50, 6, 1 << 20);
    let me = PaneState {
        id: "p".into(),
        argv: vec!["sh".into()],
        alive: true,
        worktree: "w1".into(),
        now_in: "/src/app".into(),
        ..Default::default()
    };
    r.add(me);
    r.write(&(shell_run("make test", &numbered(0..300), 2) + PROMPT));
    assert_eq!(r.hand_off(), None);
    assert!(r.says("这个 worktree 里没有 agent"));
    r.add(agent("elsewhere", "w2"));
    r.add(agent("a1", "w1"));
    r.add(agent("a2", "w1"));
    // 最近看过的那个在前。
    r.handle(Event::Select {
        window: W,
        pane: "a2".into(),
    });
    r.handle(Event::Select {
        window: W,
        pane: "p".into(),
    });
    // 回来时重新订阅：「daemon」给一份新快照。
    r.sub = Subscription::new();
    r.frame();
    r.settle();
    let (to, text, note) = r.hand_off().unwrap();
    assert_eq!(to, "a2");
    assert!(
        text.starts_with(
            "我在 /src/app 跑了 `make test`，退出码 2。输出的最后 200 行（前面还有 100 行没带上）："
        ),
        "{text}"
    );
    assert!(text.contains("line 299\n```"), "{text}");
    assert!(!text.contains("line 99\n"));
    assert_eq!(note, "同一个 worktree 里还有 1 个 agent");
    // 没有输出的、跳到的那条。
    r.write(&(shell_run("true", "", 0) + PROMPT));
    r.press(CommandKey::Previous);
    let (_, text, _) = r.hand_off().unwrap();
    assert!(text.contains("`true`，退出码 0，没有输出"), "{text}");
}

#[test]
fn the_command_being_read_stays_on_top() {
    let mut r = Rig::new(40, 6, 1 << 20);
    r.write(&(shell_run("make test", &numbered(0..30), 2) + &shell_run("ls", "a\r\n", 0) + PROMPT));
    assert!(!r.lines()[0].contains("make test"));
    // 翻到「make test」的输出中间。
    r.scroll(ScrollBy::To(10));
    while r.answer_command().is_some() {}
    r.settle();
    assert!(
        r.lines()[0].starts_with("✕ 2  $ make test"),
        "{:?}",
        r.lines()
    );
    // 提示符就在第一行：不用提示。
    r.scroll(ScrollBy::To(0));
    while r.answer_command().is_some() {}
    assert!(r.lines()[0].starts_with("$ make test"), "{:?}", r.lines());
    assert!(!r.lines()[0].starts_with("✕"));
    // 点它跳到那条命令。
    r.scroll(ScrollBy::To(12));
    while r.answer_command().is_some() {}
    r.handle(Event::Pointer {
        window: W,
        what: Pointer::Press {
            clicks: 1,
            block: false,
        },
        y: 0,
        cell: 3,
        edge: 3,
    });
    r.settle();
    while r.answer_command().is_some() {}
    assert!(r.lines()[0].starts_with("$ make test"), "{:?}", r.lines());
    // 回到底部就没有了；一次只问一个。
    for top in 2..20 {
        r.scroll(ScrollBy::To(top));
    }
    let asked = r
        .sent
        .iter()
        .filter(|f| matches!(f, Frame::CommandFetch(_)))
        .count();
    assert_eq!(asked, 1);
    while r.answer_command().is_some() {}
    r.scroll(ScrollBy::Bottom);
    while r.answer_command().is_some() {}
    assert!(!r.lines()[0].starts_with("✕"));
}

/// 终审：结果在路上时换了 pane，不把窗口拽到 agent 那边；顶上那条被按键挡住过也会补上。
#[test]
fn late_answers_do_not_move_the_window() {
    let mut r = Rig::new(50, 6, 1 << 20);
    r.add(PaneState {
        id: "p".into(),
        argv: vec!["sh".into()],
        alive: true,
        worktree: "w1".into(),
        ..Default::default()
    });
    r.add(agent("a1", "w1"));
    r.add(PaneState {
        id: "q".into(),
        alive: true,
        ..Default::default()
    });
    r.write(&(shell_run("make", &numbered(0..30), 2) + PROMPT));
    let key = CommandKey::HandOff;
    r.handle(Event::Command { window: W, key });
    while r.answer_command().is_some() {}
    r.handle(Event::Select {
        window: W,
        pane: "q".into(),
    });
    let is_text = |f: &Frame| matches!(f, Frame::TextFetch(_));
    let i = r.sent.iter().position(is_text).unwrap();
    let Frame::TextFetch(f) = r.sent.remove(i) else {
        unreachable!()
    };
    let fx = r.handle(Event::SelectionText(selection_text(&f.pane, &r.term, &f)));
    assert!(!fx.iter().any(|e| matches!(e, Effect::HandOff { .. })));
}

#[test]
fn the_top_line_catches_up_after_a_key() {
    let mut r = Rig::new(40, 6, 1 << 20);
    r.write(&(shell_run("make test", &numbered(0..30), 2) + PROMPT));
    let key = CommandKey::CopyOutput;
    r.handle(Event::Command { window: W, key });
    r.scroll(ScrollBy::To(10));
    while r.answer_command().is_some() {}
    r.settle();
    assert!(
        r.lines()[0].starts_with("✕ 2  $ make test"),
        "{:?}",
        r.lines()
    );
    // 点在那几格右边：不是点它。
    r.handle(Event::Pointer {
        window: W,
        what: Pointer::Press {
            clicks: 1,
            block: false,
        },
        y: 0,
        cell: 39,
        edge: 39,
    });
    assert!(r.lines()[0].starts_with("✕ 2"));
}

// ---- PR 上失败的 check 交给 agent（S6d） ----

#[test]
fn failed_checks_go_to_the_worktrees_agent() {
    use term_proto::msg::{PrState, StateOp, StatePatch, WorktreeState, state_op};
    let mut r = Rig::new(50, 6, 1 << 20);
    let ask = |r: &mut Rig| {
        r.handle(Event::FixChecks {
            window: W,
            worktree: "w1".into(),
        })
    };
    let pr = PrState {
        number: 7,
        state: "OPEN".into(),
        failed: 2,
        failed_names: vec![
            "test".into(),
            "token ghp_0123456789abcdefghijklmnopqrstuvwxyzAB".into(),
        ],
        ..Default::default()
    };
    r.handle(Event::Patch(StatePatch {
        epoch: 2,
        ops: vec![StateOp {
            op: Some(state_op::Op::UpsertWorktree(WorktreeState {
                id: "w1".into(),
                branch: "feat".into(),
                pr: Some(pr.clone()),
                ..Default::default()
            })),
        }],
    }));
    assert_eq!(berth_ui_model::wtree::pr_label(&pr), "PR #7 ✗2");
    // 没有 agent：不交，只说一声。
    let fx = ask(&mut r);
    assert!(!fx.iter().any(|e| matches!(e, Effect::HandOff { .. })));
    r.add(agent("a1", "w1"));
    r.add(agent("a2", "w2"));
    let fx = ask(&mut r);
    let (target, text) = fx
        .into_iter()
        .find_map(|e| match e {
            Effect::HandOff { target, text, .. } => Some((target, text)),
            _ => None,
        })
        .expect("handed off");
    assert_eq!(target, "a1");
    assert!(
        text.contains("PR #7") && text.contains("test") && text.contains("gh pr checks 7"),
        "{text}"
    );
    // check 的名字是别人起的：像密钥的照样隐去。
    assert!(!text.contains("ghp_0123456789"), "{text}");
}

// ---- 正则、只看匹配的行、只在这条命令里找（过滤规格） ----

impl Rig {
    fn option(&mut self, what: FindOption) {
        self.handle(Event::FindOption { window: W, what });
        self.settle();
        while self.answer_find() {}
    }

    fn list_key(&mut self, key: NamedKey) {
        self.handle(Event::Key {
            window: W,
            key: KeyInput {
                key: key as i32,
                ..Default::default()
            },
        });
        self.settle();
    }

    fn pointer_at(&mut self, what: Pointer, y: i32) -> Vec<Effect> {
        let fx = self.handle(Event::Pointer {
            window: W,
            what,
            y,
            cell: 9,
            edge: 9,
        });
        self.settle();
        fx
    }

    /// 列表各行去掉左边位置之后的文字（空行不要）。
    fn listed(&self) -> Vec<String> {
        assert!(self.model.listing(W));
        let lines = self.lines().into_iter();
        let body = lines.map(|l| l.chars().skip(7).collect::<String>().trim_end().to_string());
        body.filter(|l| !l.is_empty()).collect()
    }
}

/// 每 10 行一条 error，其余是杂音。
fn noisy(range: std::ops::Range<u32>) -> String {
    range
        .map(|i| match i % 10 {
            0 => format!("error: number {i}\r\n"),
            _ => format!("noise {i}\r\n"),
        })
        .collect()
}

const PRESS: Pointer = Pointer::Press {
    clicks: 1,
    block: false,
};

#[test]
fn only_matching_lines_are_listed_and_lead_back_to_the_text() {
    let mut r = Rig::new(40, 6, 1 << 20);
    r.write(&noisy(0..200));
    r.handle(Event::FindOpen(W));
    r.find("error");
    let before = r.lines();
    r.option(FindOption::List);
    // 最新的在最下面，满屏都是命中的行。
    let want: Vec<String> = [150, 160, 170, 180, 190]
        .iter()
        .map(|n| format!("error: number {n}"))
        .collect();
    assert_eq!(r.listed()[1..], want[..]);
    assert!(r.model.screen(W).unwrap().cursor.is_none());
    assert_eq!(r.now(), "error", "the current hit is highlighted in place");
    // 一次只要看得见的那几行，不是整段。
    assert!(r.asked.is_empty());
    // 上下键按条走，走出画面就跟着滚；不送给程序。
    r.sent.clear();
    for _ in 0..8 {
        r.list_key(NamedKey::Up);
    }
    assert!(r.listed()[0].ends_with("110"), "{:?}", r.listed());
    r.handle(Event::Text {
        window: W,
        text: "x".into(),
    });
    assert!(!r.sent.iter().any(|f| matches!(f, Frame::PaneInput(_))));
    assert!(!r.model.program_wants_mouse(W));
    // 滚轮翻列表。
    r.wheel(true, false);
    r.settle();
    assert!(r.listed()[0].ends_with(" 80"), "{:?}", r.listed());
    // 回车：回到原文，那一行放在中间，查找还开着。
    r.list_key(NamedKey::Enter);
    assert!(!r.model.listing(W));
    assert_eq!(r.now(), "error");
    assert!(
        r.lines()[3].starts_with("error: number 110"),
        "{:?}",
        r.lines()
    );
    assert!(r.model.find_view(W).is_some());
    // Esc：先回原文原来的位置，再关查找。
    r.scroll(ScrollBy::Bottom);
    let bottom = r.lines();
    r.option(FindOption::List);
    r.list_key(NamedKey::Up);
    r.handle(Event::FindClose(W));
    r.settle();
    assert_eq!(r.lines(), bottom);
    assert!(r.model.find_view(W).is_some());
    r.handle(Event::FindClose(W));
    assert!(r.model.find_view(W).is_none());
    let _ = before;
}

#[test]
fn clicking_a_listed_line_opens_it_and_dragging_copies_lines() {
    let mut r = Rig::new(40, 6, 1 << 20);
    r.write(&noisy(0..100));
    r.handle(Event::FindOpen(W));
    r.find("error");
    r.option(FindOption::List);
    // 列着 50、60 … 90 之前的六条：拖第 1 到第 3 条。
    let lines = r.listed();
    r.pointer_at(PRESS, 1);
    r.pointer_at(Pointer::Drag, 3);
    r.pointer_at(Pointer::Release, 3);
    assert!(r.model.listing(W), "a drag is not a click");
    assert_eq!(r.model.selected_cells(W).len(), 3);
    let fx = r.handle(Event::Copy(W));
    let copied = fx.iter().find_map(|e| match e {
        Effect::SetClipboard { text, .. } => Some(text.clone()),
        _ => None,
    });
    assert_eq!(copied.unwrap(), lines[1..=3].join("\n"));
    // 点一条。
    r.pointer_at(PRESS, 2);
    r.pointer_at(Pointer::Release, 2);
    assert!(!r.model.listing(W));
    assert!(
        r.lines().contains(&format!("{:<40}", lines[2]))
            || r.lines().iter().any(|l| l.trim_end() == lines[2])
    );
}

#[test]
fn new_output_joins_the_list_without_moving_a_reader() {
    let mut r = Rig::new(40, 6, 1 << 20);
    r.write(&noisy(0..200));
    r.handle(Event::FindOpen(W));
    r.find("error");
    r.option(FindOption::List);
    r.write(&noisy(200..212));
    r.settle();
    while r.answer_find() {}
    assert!(r.listed().last().unwrap().ends_with("210"));
    // 停在上面看：不动。
    r.wheel(true, false);
    r.settle();
    let view = r.listed();
    r.write(&noisy(212..260));
    r.settle();
    while r.answer_find() {}
    assert_eq!(r.listed(), view);
    // 清空历史、换 pane：不留旧东西。
    r.write("\x1b[3J\x1b[2J\x1b[H");
    r.settle();
    while r.answer_find() {}
    assert!(r.lines()[0].starts_with("没有匹配的行"), "{:?}", r.lines());
}

#[test]
fn long_lines_keep_the_hit_in_view() {
    let mut r = Rig::new(40, 6, 1 << 20);
    r.write(&format!("{}需要的 needle\r\n", "填".repeat(12)));
    r.write(&noisy(1..9));
    r.handle(Event::FindOpen(W));
    r.find("needle");
    r.option(FindOption::List);
    assert_eq!(r.now(), "needle", "{:?}", r.lines());
}

#[test]
fn regex_searches_and_explains_mistakes() {
    let mut r = Rig::new(40, 6, 1 << 20);
    r.write("Warning: a\r\nerror 12\r\nerror x\r\nfine\r\n");
    r.handle(Event::FindOpen(W));
    r.option(FindOption::Regex);
    r.find(r"error \d+|warning");
    assert_eq!(r.status(), "第 1 处，共 2 处");
    // `\W` 里的大写不算要区分大小写。
    r.find(r"ERROR\W".to_lowercase().replace("\\w", "\\W").as_str());
    assert!(r.status().ends_with("共 2 处"), "{}", r.status());
    r.find("(");
    assert!(r.status().starts_with("正则写错了："), "{}", r.status());
    // 关掉再开，还是正则；切回普通文字。
    r.handle(Event::FindClose(W));
    r.handle(Event::FindOpen(W));
    while r.answer_find() {}
    assert!(r.model.find_view(W).unwrap().regex);
    r.option(FindOption::Regex);
    assert_eq!(r.status(), "没有找到");
}

#[test]
fn a_search_can_stay_inside_one_command() {
    let mut r = Rig::new(40, 6, 1 << 20);
    r.write(&shell_run("make a", "hit one\r\nhit two\r\n", 0));
    r.write(&shell_run("make b", "hit three\r\n", 1));
    r.write(PROMPT);
    r.write("hit typed");
    r.handle(Event::FindOpen(W));
    r.answer_command();
    r.find("hit");
    assert!(r.status().ends_with("共 4 处"), "{}", r.status());
    let scope = r.model.find_view(W).unwrap().scope;
    assert_eq!(scope, Some(("make b".into(), false)));
    r.option(FindOption::Scope);
    assert_eq!(r.status(), "第 1 处，共 1 处");
    // 有新输出、重找也不越界。
    r.write("\r\nhit later\r\nhit later\r\n");
    while r.answer_find() {}
    assert_eq!(r.status(), "第 1 处，共 1 处");
    r.option(FindOption::Scope);
    assert!(r.status().ends_with("共 6 处"), "{}", r.status());
    // 没有命令边界（agent 的界面、没有注入的 shell）：不给这个开关。
    let mut r = Rig::new(40, 6, 1 << 20);
    r.write("plain\r\n");
    r.handle(Event::FindOpen(W));
    r.answer_command();
    assert_eq!(r.model.find_view(W).unwrap().scope, None);
}

// ---- 书签（过滤规格 3.3） ----

impl Rig {
    /// 按一下书签键，「daemon」照做。
    fn bookmark(&mut self) -> bool {
        self.sent.clear();
        self.handle(Event::ToggleBookmark(W));
        let asked = self.sent.iter().find_map(|f| match f {
            Frame::Command(c) => match &c.command {
                Some(command_envelope::Command::ToggleBookmark(t)) => Some(t.clone()),
                _ => None,
            },
            _ => None,
        });
        let t = asked.expect("asks the daemon");
        assert_eq!(t.epoch, self.term.history_range().epoch);
        let on = self.term.toggle_bookmark(t.row).unwrap();
        self.frame();
        while self.answer_find() {}
        on
    }

    fn marked(&self) -> Vec<String> {
        let lines = self.lines();
        let rows = self.model.bookmarked_rows(W).into_iter();
        rows.map(|y| lines[usize::from(y)].trim_end().to_string())
            .collect()
    }
}

#[test]
fn bookmarks_show_and_lead_back() {
    let mut r = Rig::new(40, 6, 1 << 20);
    r.write(&noisy(0..200));
    // 查找的现在这处。
    r.handle(Event::FindOpen(W));
    r.find("number 50");
    assert!(r.bookmark());
    assert_eq!(r.marked(), ["error: number 50"]);
    r.find("number 120");
    assert!(r.bookmark());
    r.handle(Event::FindClose(W));
    // 跟着底部：光标那行。
    r.scroll(ScrollBy::Bottom);
    r.write("typing");
    assert!(r.bookmark());
    assert_eq!(r.marked(), ["typing"]);
    // 查找框空着：上一处、下一处走书签，到头绕回来。
    r.write(&noisy(200..260));
    r.handle(Event::FindOpen(W));
    r.find("");
    assert!(r.status().starts_with("3 个书签"), "{}", r.status());
    r.step(true);
    assert_eq!(r.status(), "第 1 个书签，共 3 个");
    r.step(true);
    assert_eq!(r.marked(), ["error: number 120"]);
    r.step(true);
    r.step(true);
    assert_eq!(r.status(), "第 1 个书签，共 3 个");
    r.step(false);
    assert_eq!(r.marked(), ["error: number 50"]);
    // 停在书签上再按：去掉它。
    assert!(!r.bookmark());
    assert!(r.marked().is_empty());
    assert!(r.status().starts_with("2 个书签"), "{}", r.status());
    // 列表里也看得见。
    r.find("error");
    r.option(FindOption::List);
    r.list_key(NamedKey::Home);
    for _ in 0..30 {
        r.list_key(NamedKey::Up);
    }
    r.list_key(NamedKey::Enter);
    r.find("number 120");
    r.option(FindOption::List);
    assert_eq!(r.model.bookmarked_rows(W), [0]);
}

#[test]
fn a_bookmark_defaults_to_the_middle_while_reading_back() {
    let mut r = Rig::new(40, 7, 1 << 20);
    r.write(&noisy(0..100));
    r.scroll(ScrollBy::Top);
    r.settle();
    assert!(r.bookmark());
    assert_eq!(r.marked(), ["noise 3"]);
    // 没有书签时按「上一处」：说怎么打。
    let mut r = Rig::new(40, 7, 1 << 20);
    r.write("x\r\n");
    r.handle(Event::FindOpen(W));
    r.step(true);
    assert!(r.says("还没有书签"));
}

// ---- 终审补的 ----

impl Rig {
    /// 按一个键（kind：0 按下、1 重复、2 松开），返回有没有送给程序。
    fn raw_key(&mut self, key: NamedKey, kind: u32) -> bool {
        self.sent.clear();
        self.handle(Event::Key {
            window: W,
            key: KeyInput {
                key: key as i32,
                kind: kind as _,
                ..Default::default()
            },
        });
        self.settle();
        let sent = self.sent.iter().any(|f| matches!(f, Frame::PaneInput(_)));
        while self.answer_find() {}
        sent
    }

    fn open_list(&mut self, text: &str) {
        self.handle(Event::FindOpen(W));
        self.find(text);
        self.option(FindOption::List);
    }
}

/// 离开列表的那个键不漏给程序：Esc 会打断 agent，回车会把提示发出去。
#[test]
fn keys_that_leave_the_list_do_not_reach_the_program() {
    let mut r = Rig::new(40, 6, 1 << 20);
    // 程序要松开事件（Kitty 键盘协议）。
    r.write(&(noisy(0..100) + "\x1b[>3u"));
    r.open_list("error");
    assert!(!r.raw_key(NamedKey::Enter, 0));
    assert!(!r.model.listing(W));
    assert!(!r.raw_key(NamedKey::Enter, 1) && !r.raw_key(NamedKey::Enter, 1));
    assert!(!r.raw_key(NamedKey::Enter, 2));
    // 接着按 Esc：关查找。按着不放、松开也不漏。
    assert!(!r.raw_key(NamedKey::Escape, 0));
    assert!(r.model.find_view(W).is_none());
    assert!(!r.raw_key(NamedKey::Escape, 1) && !r.raw_key(NamedKey::Escape, 2));
    // 之后的 Esc 照常给程序。
    assert!(r.raw_key(NamedKey::Escape, 0));

    // Esc 两下：先回原文，再关查找。
    r.open_list("error");
    assert!(!r.raw_key(NamedKey::Escape, 0));
    assert!(!r.model.listing(W) && r.model.find_view(W).is_some());
    assert!(!r.raw_key(NamedKey::Escape, 2) && !r.raw_key(NamedKey::Escape, 0));
    assert!(r.model.find_view(W).is_none());
    r.raw_key(NamedKey::Escape, 2);
    // 中间打过别的：不再拦。
    r.open_list("error");
    r.raw_key(NamedKey::Escape, 0);
    r.raw_key(NamedKey::Escape, 2);
    assert!(r.raw_key(NamedKey::Up, 0) && r.raw_key(NamedKey::Escape, 0));
}

/// 要的行刚好没了（清空、改尺寸）：下一帧接着要，不会一直空着。
#[test]
fn a_refused_fetch_does_not_leave_the_list_blank() {
    let mut r = Rig::new(40, 6, 1 << 20);
    r.write(&noisy(0..200));
    r.handle(Event::FindOpen(W));
    r.find("error");
    let what = FindOption::List;
    r.handle(Event::FindOption { window: W, what });
    assert_eq!(r.asked.len(), 1);
    // 请求在路上时行号作废，空的答复先到。
    r.term.resize(38, 6);
    r.answer();
    r.frame();
    r.settle();
    while r.answer_find() {}
    r.settle();
    let listed = r.listed();
    assert_eq!(listed.len(), 6, "{listed:?}");
}

#[test]
fn copying_reaches_rows_that_scrolled_out_of_the_list() {
    let mut r = Rig::new(40, 6, 1 << 20);
    r.write(&noisy(0..400));
    r.open_list("error");
    let tail = r.listed();
    r.pointer_at(PRESS, 5);
    // 拖到上边外面：跟着翻，选中的越来越多。
    for _ in 0..4 {
        r.pointer_at(Pointer::Drag, -3);
    }
    r.pointer_at(Pointer::Release, -3);
    assert!(r.model.listing(W));
    // 翻到别处再复制。
    r.handle(Event::Scroll {
        window: W,
        by: ScrollBy::Top,
    });
    r.settle();
    let mut fx = r.handle(Event::Copy(W));
    while let Some(f) = r.asked.pop_front() {
        let rows = history_rows("p", &r.term, &f);
        fx.extend(r.handle(Event::History(rows)));
    }
    let copied = fx.iter().find_map(|e| match e {
        Effect::SetClipboard { text, .. } => Some(text.clone()),
        _ => None,
    });
    let copied = copied.expect("copied");
    let lines: Vec<&str> = copied.lines().collect();
    assert_eq!(lines.len(), 18, "{lines:?}");
    assert_eq!(*lines.last().unwrap(), tail[5]);
    assert_eq!(lines[0], "error: number 220");
}

/// 改了宽度、命令跑完了，「只在这条命令里」还是那条命令。
#[test]
fn the_command_scope_follows_its_command() {
    let answer = |r: &mut Rig| {
        for _ in 0..20 {
            while r.answer_find() {}
            if r.answer_command().is_none() {
                break;
            }
        }
    };
    let mut r = Rig::new(40, 6, 1 << 20);
    r.write(&shell_run("make a", "hit one\r\n", 0));
    r.write(&shell_run("make b", "hit two\r\nhit three\r\n", 0));
    r.write(PROMPT);
    r.handle(Event::FindOpen(W));
    answer(&mut r);
    r.find("hit");
    r.option(FindOption::Scope);
    assert_eq!(r.status(), "第 1 处，共 2 处");
    // 之后又跑了一条，再改宽度：要往上找回原来那条。
    r.write(&("hit".to_owned() + &shell_run("make c", "hit four\r\n", 0) + PROMPT));
    answer(&mut r);
    assert!(r.status().ends_with("共 2 处"), "{}", r.status());
    r.term.resize(30, 6);
    r.frame();
    answer(&mut r);
    assert!(r.status().ends_with("共 2 处"), "{}", r.status());
    assert_eq!(
        r.model.find_view(W).unwrap().scope,
        Some(("make b".into(), true))
    );
    // 清空历史：那条没了，说明白，改为全部查找。
    r.write("\x1b[3J\x1b[2J\x1b[Hhit new\r\n");
    answer(&mut r);
    assert_eq!(r.model.find_view(W).unwrap().scope, None);
    assert!(r.status().ends_with("共 1 处"), "{}", r.status());
}

/// 两栏看同一个 pane：一栏列着，一栏翻原文，互不耽误。
#[test]
fn a_list_beside_the_text_of_the_same_pane() {
    let mut r = Rig::new(40, 6, 1 << 20);
    r.write(&noisy(0..400));
    r.handle(Event::Split {
        window: 100,
        from: W,
        show: Some("p".into()),
        argv: vec![],
        cwd: String::new(),
        tab: String::new(),
    });
    r.open_list("error");
    r.handle(Event::Scroll {
        window: 100,
        by: ScrollBy::To(50),
    });
    r.settle();
    r.list_key(NamedKey::Home);
    let g = r.model.screen(100).unwrap();
    assert!(text(&g.cells[..40]).starts_with("error: number 50"));
    assert!(r.listed()[0].ends_with("number 0"), "{:?}", r.listed());
}

/// 一直有新的命中也不会越攒越多。
#[test]
fn hits_are_capped() {
    let mut r = Rig::new(40, 6, 64 << 20);
    r.handle(Event::FindOpen(W));
    r.find("e");
    for _ in 0..30 {
        r.write(&"eeeeeeeeee\r\n".repeat(100));
        while r.answer_find() {}
    }
    let status = r.status();
    assert!(status.contains("共 10000 处以上"), "{status}");
}

#[test]
fn switching_panes_or_losing_the_connection_ends_the_list() {
    let mut r = Rig::new(40, 6, 1 << 20);
    r.write(&noisy(0..100));
    r.open_list("error");
    r.handle(Event::Disconnected);
    assert!(!r.model.listing(W));
}

/// 双击列表里的一条：第二下不点在原文上，也不给要鼠标的程序。
#[test]
fn a_double_click_only_opens_the_line() {
    let mut r = Rig::new(40, 6, 1 << 20);
    r.write(&(noisy(0..31) + "\x1b[?1000h"));
    r.open_list("error");
    assert_eq!(r.model.list_cursor(W), Some((7, 3)));
    r.pointer_at(PRESS, 3);
    r.pointer_at(Pointer::Release, 3);
    assert!(!r.model.listing(W) && r.model.list_cursor(W).is_none());
    r.scroll(ScrollBy::Bottom);
    assert!(!r.model.program_wants_mouse(W), "the second click");
    let twice = Pointer::Press {
        clicks: 2,
        block: false,
    };
    r.pointer_at(twice, 3);
    r.pointer_at(Pointer::Release, 3);
    assert!(!r.model.has_selection(W));
    assert!(r.model.program_wants_mouse(W), "then back to normal");
}

// ---- 命令块（终端像 Mac 的 spec B7） ----

#[test]
fn blocks_span_from_prompt_to_prompt_and_right_click_selects_one() {
    use berth_ui_model::model::BlockState;
    let mut r = Rig::new(40, 8, 1 << 20);
    r.write(&(shell_run("ok", "a\r\n", 0) + &shell_run("bad", "b\r\n", 2) + PROMPT));
    let blocks = r.model.blocks(W);
    let tops: Vec<u16> = blocks.iter().map(|b| b.top).collect();
    assert_eq!(tops, [0, 2, 4], "{blocks:?}");
    assert_eq!(blocks[0].end, 2);
    assert_eq!(blocks[1].state, BlockState::Failed);
    assert!(blocks.iter().all(|b| !b.current));
    // 右键点在「bad」的输出上：选中那一块。
    r.handle(Event::SelectBlock { window: W, y: 3 });
    assert_eq!(r.model.current_command(W), Some(2));
    assert!(r.model.blocks(W)[1].current);
    // 复制命令、重新执行都对选中的那条。
    assert_eq!(r.press(CommandKey::CopyCommand).as_deref(), Some("bad"));
    r.sent.clear();
    let mut fx = r.handle(Event::Command {
        window: W,
        key: CommandKey::Rerun,
    });
    while let Some(c) = r.answer_command() {
        fx.extend(c);
    }
    use term_proto::msg::pane_input::Event as In;
    let sent: Vec<In> = r
        .sent
        .iter()
        .filter_map(|f| match f {
            Frame::PaneInput(p) => p.event.clone(),
            _ => None,
        })
        .collect();
    assert_eq!(
        sent,
        [
            In::Text("\u{5}\u{15}".into()),
            In::Paste("bad".into()),
            In::Text("\r".into())
        ]
    );
}

// ---- 现代输入框（终端像 Mac 的 spec B4） ----

/// 提示符出来、shell 开着括号粘贴：在等输入；命令在跑、跑完还没出新提示符、没开括号粘贴：不是。
#[test]
fn prompt_ready_follows_marks_and_bracketed_paste() {
    let mut r = Rig::new(40, 8, 1 << 20);
    r.write("\x1b]133;A\x07$ ");
    assert!(!r.model.prompt_ready(W), "no bracketed paste yet");
    r.write("\x1b[?2004h");
    assert!(r.model.prompt_ready(W));
    // 多行的提示符：标记在上一行，光标在下一行。
    r.write("\r\n> ");
    assert!(r.model.prompt_ready(W));
    // 回车执行：shell 关掉括号粘贴、发 C。
    r.write("\x1b[?2004l\x1b]133;C\x07\r\nworking\r\n");
    assert!(!r.model.prompt_ready(W));
    r.write("\x1b]133;D;0\x07");
    assert!(!r.model.prompt_ready(W));
    r.write("\x1b]133;A\x07$ \x1b[?2004h");
    assert!(r.model.prompt_ready(W));
}

/// 全屏程序（fzf 接管的 ⌃R、vim）切到备用屏：即使它开着括号粘贴，输入框也不出来；回到主屏又出来。
#[test]
fn prompt_ready_is_false_on_the_alternate_screen() {
    let mut r = Rig::new(40, 8, 1 << 20);
    r.write("\x1b]133;A\x07$ \x1b[?2004h");
    assert!(r.model.prompt_ready(W));
    r.write("\x1b[?1049h");
    assert!(!r.model.prompt_ready(W), "alt screen");
    r.write("\x1b[?1049l");
    assert!(r.model.prompt_ready(W));
}

/// 右键点在没有命令标记的地方：清掉之前选中的块（菜单不会对看不见的旧块做事）。
#[test]
fn right_click_without_a_block_clears_the_selection() {
    let mut r = Rig::new(40, 8, 1 << 20);
    r.write(&("plain line\r\n".to_string() + &shell_run("ok", "a\r\n", 0) + PROMPT));
    r.handle(Event::SelectBlock { window: W, y: 2 });
    assert!(r.model.has_current(W));
    r.handle(Event::SelectBlock { window: W, y: 0 });
    assert!(!r.model.has_current(W));
}
