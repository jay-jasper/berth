//! 无障碍（S6f）：主屏的新输出挑出来，合并限流后交给读屏播报。

use std::time::{Duration, Instant};

/// 一次最多播报的行数（多出来的只留最后的）。
pub const MAX_NEW: usize = 20;
/// 两次播报之间至少隔多久（docs/07 第 6 节）。
pub const EVERY: Duration = Duration::from_millis(500);

/// 上一帧看到的画面。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Seen {
    /// 哪个 pane：换了 pane 不算新输出。
    pub pane: Option<String>,
    pub rows: Vec<String>,
    /// 光标在哪一行。
    pub cursor: Option<usize>,
    /// 历史的 (epoch, end)：end 涨了几行，画面就往上滚了几行。
    pub history: Option<(u64, u64)>,
}

/// 自上一帧以来新出现的行，不含光标所在的行（打字的回显读屏自己会读）。
/// 移过之后旧画面留下的非空行对不上，就是整屏重画（vim、htop），不播报。
pub fn new_lines(prev: &Seen, now: &Seen) -> Vec<String> {
    let n = now.rows.len();
    if prev.pane != now.pane || prev.rows.len() != n {
        return Vec::new();
    }
    let shift = match (prev.history, now.history) {
        (Some((e0, a)), Some((e1, b))) if e0 == e1 && b >= a => (b - a).min(n as u64) as usize,
        _ => return Vec::new(),
    };
    // 旧画面第 i + shift 行现在在第 i 行；旧光标行可能被打字改过，不算对不上。
    let old_at = |i: usize| (i + shift < n).then(|| (i + shift, &prev.rows[i + shift]));
    let matches = (0..n - shift).all(|i| {
        let (j, old) = old_at(i).expect("in range");
        old.is_empty() || prev.cursor == Some(j) || *old == now.rows[i]
    });
    if !matches {
        return Vec::new();
    }
    let mut out: Vec<String> = (0..n)
        .filter(|&i| now.cursor != Some(i) && !now.rows[i].is_empty())
        .filter(|&i| old_at(i).is_none_or(|(_, old)| old.is_empty()))
        .map(|i| now.rows[i].clone())
        .collect();
    let extra = out.len().saturating_sub(MAX_NEW);
    out.drain(..extra);
    out
}

/// 待播报的行，合并到每 `EVERY` 至多一次。
#[derive(Debug, Default)]
pub struct Announcer {
    pending: Vec<String>,
    last: Option<Instant>,
}

impl Announcer {
    pub fn push(&mut self, lines: Vec<String>) {
        self.pending.extend(lines);
        let extra = self.pending.len().saturating_sub(MAX_NEW);
        self.pending.drain(..extra);
    }

    /// 到时候了就交出待播报的。
    pub fn take(&mut self, now: Instant) -> Option<Vec<String>> {
        if self.pending.is_empty() || self.wait(now).is_some() {
            return None;
        }
        self.last = Some(now);
        Some(std::mem::take(&mut self.pending))
    }

    /// 有待播报的、还没到时候：还要等多久。
    pub fn wait(&self, now: Instant) -> Option<Duration> {
        let since = now.saturating_duration_since(self.last?);
        (!self.pending.is_empty() && since < EVERY).then(|| EVERY - since)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seen(rows: &[&str], cursor: usize, end: u64) -> Seen {
        Seen {
            pane: Some("p".into()),
            rows: rows.iter().map(|s| s.to_string()).collect(),
            cursor: Some(cursor),
            history: Some((1, end)),
        }
    }

    #[test]
    fn output_below_the_prompt_is_new() {
        let prev = seen(&["$ ls", "", "", ""], 0, 0);
        let now = seen(&["$ ls", "a  b", "c", "$"], 3, 0);
        assert_eq!(new_lines(&prev, &now), ["a  b", "c"]);
    }

    #[test]
    fn typing_is_not_announced() {
        let prev = seen(&["$ l", "", ""], 0, 0);
        let now = seen(&["$ ls", "", ""], 0, 0);
        assert!(new_lines(&prev, &now).is_empty());
    }

    #[test]
    fn scrolled_in_rows_are_new() {
        let prev = seen(&["one", "two", "$ make"], 2, 10);
        let now = seen(&["$ make", "built", "$"], 2, 12);
        assert_eq!(new_lines(&prev, &now), ["built"]);
    }

    #[test]
    fn more_than_a_screen_keeps_the_last_rows() {
        let mut prev = seen(&["$ seq 40"; 30], 29, 0);
        prev.rows[..29].iter_mut().for_each(String::clear);
        let rows: Vec<String> = (10..40).map(|i| i.to_string()).collect();
        let now = Seen {
            pane: Some("p".into()),
            rows: rows.clone(),
            cursor: None,
            history: Some((1, 40)),
        };
        assert_eq!(new_lines(&prev, &now), rows[10..]);
    }

    #[test]
    fn full_screen_redraws_are_not_announced() {
        // htop、vim：备用屏没有历史，原地改了非空行。
        let prev = seen(&["CPU 10%", "MEM 2G", "~"], 2, 5);
        let now = seen(&["CPU 12%", "MEM 2G", "~"], 2, 5);
        assert!(new_lines(&prev, &now).is_empty());
        // 历史换了代（清屏、重排）或尺寸变了：也不播报。
        let other = Seen {
            history: Some((2, 5)),
            ..seen(&["", "x", ""], 0, 5)
        };
        assert!(new_lines(&seen(&["", "", ""], 0, 5), &other).is_empty());
        assert!(new_lines(&seen(&["", ""], 0, 5), &seen(&["", "x", ""], 0, 5)).is_empty());
        // 同一个窗口换了 pane。
        let busy = Seen {
            pane: Some("q".into()),
            ..seen(&["a", "b", ""], 2, 50)
        };
        assert!(new_lines(&seen(&["", "", ""], 0, 5), &busy).is_empty());
    }

    #[test]
    fn announcements_are_merged() {
        let t = Instant::now();
        let mut a = Announcer::default();
        a.push(vec!["one".into()]);
        assert_eq!(a.take(t), Some(vec!["one".to_string()]));
        a.push(vec!["two".into()]);
        a.push(vec!["three".into()]);
        assert_eq!(a.take(t + Duration::from_millis(100)), None);
        assert_eq!(
            a.wait(t + Duration::from_millis(100)),
            Some(Duration::from_millis(400))
        );
        assert_eq!(
            a.take(t + EVERY),
            Some(vec!["two".to_string(), "three".to_string()])
        );
        assert_eq!(a.wait(t + EVERY), None);
    }
}
