//! 翻看历史（S5a 计划 1）：真的终端与协议编码当 daemon，界面模型当窗口。

use std::collections::VecDeque;

use berth_ui_model::model::{AppModel, Effect, Event, ScreenFrameIn, ScrollBy};
use term_core::{RenderCell, TermEngine, Terminal};
use term_proto::frame_msg::Frame;
use term_proto::msg::{HistoryFetch, MouseInput, NamedKey, PaneState, Snapshot, pane_input};
use term_proto::screen::{Subscription, Update, history_rows, next_update};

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
            cols: 0,
            rows: 0,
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
    });
    assert!(r.sent.is_empty());
}
