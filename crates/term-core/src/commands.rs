//! shell 集成（OSC 133）标出的命令（S5c 规格 5.2）：每条一个编号。编号记在提示符那一行上，跟着行滚动、进历史；
//! 退出码、命令文字、输出的起止在这张表里。标记是程序给的，可能缺、可能乱、可能是伪造的：只影响跳转与复制。

use std::collections::{BTreeMap, VecDeque};

/// 一条命令的文字最多多少字节。
const MAX_TEXT: usize = 4096;
/// 全部命令的文字合计最多多少字节：超了先丢最旧的文字。
const MAX_ALL_TEXT: usize = 1024 * 1024;
const MAX_COMMANDS: usize = 10_000;
/// 记着最近结束的多少条（告诉窗口用）。
const MAX_FINISHED: usize = 256;

/// (绝对行号, 列)。
pub type Point = (u64, u16);

/// 一行是哪条命令的提示符。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CommandMark {
    pub id: u32,
    pub exit: Option<i32>,
    /// 正在跑（按了回车、还没结束）。
    pub running: bool,
    /// 跑了多久（毫秒；结束了才有）。
    pub duration_ms: Option<u64>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Command {
    pub exit: Option<i32>,
    pub running: bool,
    /// 程序说的命令行；没说是空的。
    pub text: String,
    /// 输出从哪里到哪里；还在跑时没有终点，没有报过「开始执行」的两个都没有。
    pub start: Option<Point>,
    pub end: Option<Point>,
    /// 开始执行的时候；结束时算出用了多久。
    pub started_at: Option<std::time::Instant>,
    pub duration_ms: Option<u64>,
}

/// 找哪条命令。行是绝对行号。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Which {
    /// 提示符在这一行上面的最近一条。
    Above(u64),
    /// 提示符在这一行下面的最近一条；`u64::MAX` = 从头找。
    Below(u64),
    /// 提示符就在这一行。
    At(u64),
    /// 最近跑完的。
    Last,
}

/// 找到的命令：提示符在哪一行，输出的起止（核对过，对不上的没有）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    pub id: u32,
    pub row: u64,
    pub exit: Option<i32>,
    pub running: bool,
    pub text: String,
    pub output: Option<(Point, Point)>,
}

impl Command {
    /// 跑过（空回车、还没按回车的不算）。
    pub(crate) fn ran(&self) -> bool {
        self.running || self.exit.is_some() || self.start.is_some()
    }
}

#[derive(Clone, Debug, Default)]
pub(crate) struct Commands {
    map: BTreeMap<u32, Command>,
    last: u32,
    /// 提示符出来了、或者正在跑的那条。
    open: Option<u32>,
    text: usize,
    /// 最近结束的，与一共结束过多少条。
    finished: VecDeque<u32>,
    total_finished: u64,
}

impl Commands {
    /// 提示符开始。`here`：光标这一行现在的编号。返回这一行该记的编号。
    pub fn prompt(&mut self, here: u32) -> u32 {
        // 又一个集成报的同一个提示符。
        if let Some(open) = self.open
            && open == here
            && self.map.get(&open).is_some_and(|c| !c.running)
        {
            return open;
        }
        // 上一条没有报结束（shell 没说、集成被换掉）：当作结束了，退出码不知道。
        if let Some(c) = self.open.and_then(|open| self.map.get_mut(&open)) {
            c.running = false;
        }
        self.last = self.last.wrapping_add(1).max(1);
        self.map.insert(self.last, Command::default());
        self.open = Some(self.last);
        if self.map.len() > MAX_COMMANDS
            && let Some((_, old)) = self.map.pop_first()
        {
            self.text -= old.text.len();
        }
        self.last
    }

    /// 开始执行。
    pub fn start(&mut self, at: Point, text: String) {
        let Some(c) = self.open.and_then(|id| self.map.get_mut(&id)) else {
            return;
        };
        if c.running {
            // 又一个集成报的：它可能带着文字而前一个没带。
            if c.text.is_empty() {
                self.text += text.len();
                c.text = text;
            }
        } else {
            c.running = true;
            c.start = Some(at);
            c.started_at = Some(std::time::Instant::now());
            self.text += text.len();
            c.text = text;
        }
        let mut old = self.map.values_mut();
        while self.text > MAX_ALL_TEXT {
            let Some(c) = old.next() else { break };
            self.text -= c.text.len();
            c.text = String::new();
        }
    }

    /// 结束。没有开着的命令时不算。
    pub fn finish(&mut self, at: Point, exit: Option<i32>) {
        let Some(id) = self.open.take() else { return };
        let Some(c) = self.map.get_mut(&id) else {
            return;
        };
        c.exit = exit;
        c.running = false;
        c.duration_ms = c
            .started_at
            .map(|t| u64::try_from(t.elapsed().as_millis()).unwrap_or(u64::MAX));
        // 起点在终点后面：中间清过屏、乱报的。
        c.end = c.start.filter(|s| *s <= at).map(|_| at);
        if c.end.is_none() {
            c.start = None;
        }
        self.finished.push_back(id);
        self.total_finished += 1;
        if self.finished.len() > MAX_FINISHED {
            self.finished.pop_front();
        }
    }

    /// 开着的、还在提示符上的那条（还没按回车）。
    pub fn at_prompt(&self) -> Option<u32> {
        self.open
            .filter(|id| self.map.get(id).is_some_and(|c| !c.running))
    }

    pub fn get(&self, id: u32) -> Option<&Command> {
        self.map.get(&id)
    }

    pub fn mark(&self, id: u32) -> Option<CommandMark> {
        let c = self.map.get(&id)?;
        Some(CommandMark {
            id,
            exit: c.exit,
            running: c.running,
            duration_ms: c.duration_ms,
        })
    }

    /// 一共结束过多少条。
    pub fn finished(&self) -> u64 {
        self.total_finished
    }

    /// 第 `since` 条之后结束的（太久以前的不记得了）。
    pub fn finished_since(&self, since: u64) -> Vec<CommandMark> {
        let new = self.total_finished.saturating_sub(since);
        let skip = (self.finished.len() as u64).saturating_sub(new) as usize;
        self.finished
            .iter()
            .skip(skip)
            .filter_map(|id| self.mark(*id))
            .collect()
    }

    /// 各条命令的输出起止（重排时一起换算）。
    pub(crate) fn points_mut(&mut self) -> impl Iterator<Item = &mut Point> {
        self.map
            .values_mut()
            .flat_map(|c| c.start.iter_mut().chain(c.end.iter_mut()))
    }

    /// 全复位：命令都没了，编号接着数。
    pub fn clear(&mut self) {
        *self = Commands {
            last: self.last,
            total_finished: self.total_finished,
            ..Commands::default()
        };
    }
}

/// `C` 的参数里的命令行：`cmdline_url=` 后面是百分号编码的 UTF-8（kitty 的扩展）。
/// 控制字符换成空格；太长的截断；编码坏了的当作没说。
pub(crate) fn command_line(params: &str) -> String {
    let Some(code) = params
        .split(';')
        .find_map(|p| p.strip_prefix("cmdline_url="))
    else {
        return String::new();
    };
    let mut out = Vec::new();
    let mut bytes = code.bytes();
    while let Some(b) = bytes.next() {
        let byte = if b == b'%' {
            let mut digit = || char::from(bytes.next()?).to_digit(16);
            match (digit(), digit()) {
                (Some(a), Some(b)) => (a * 16 + b) as u8,
                _ => return String::new(),
            }
        } else {
            b
        };
        out.push(byte);
        if out.len() >= MAX_TEXT {
            break;
        }
    }
    let text = match String::from_utf8(out) {
        Ok(t) => t,
        // 截断截在一个字中间：只要前面好的部分。真的坏了的也只留好的开头。
        Err(e) => {
            let good = e.utf8_error().valid_up_to();
            String::from_utf8(e.into_bytes()[..good].to_vec()).unwrap_or_default()
        }
    };
    text.trim_end()
        .chars()
        .map(|c| if c.is_control() && c != '\n' { ' ' } else { c })
        .collect()
}

#[cfg(test)]
mod duration_tests {
    use super::*;

    /// 结束时记下跑了多久；还在跑的没有。
    #[test]
    fn a_finished_command_has_a_duration() {
        let mut c = Commands::default();
        let id = c.prompt(0);
        c.start((1, 0), "sleep 0".into());
        assert_eq!(c.mark(id).unwrap().duration_ms, None);
        c.finish((2, 0), Some(0));
        assert!(c.mark(id).unwrap().duration_ms.is_some());
    }
}
