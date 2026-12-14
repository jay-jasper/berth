//! 超链接（OSC 8）的表：单元格的画笔里存一个编号，地址在这里。内核只存不点。
//!
//! 表有上限。满了的时候扫一遍屏幕，把没有格子在用的回收掉——不在每次覆盖、擦除、滚动时维护引用计数
//!（那些是最热的路径）。扫一遍的代价是整屏的格子数，所以满了之后不是每来一个新链接都扫：
//! 扫过一次、没腾出地方的话，要再攒够一批失败才扫下一次。回收不了时新链接不记（文字照常写）。

use std::collections::HashMap;

/// 表里最多这么多条（编号 1 起；0 = 没有链接）。
pub(crate) const MAX_LINKS: usize = 4096;
/// 地址的长度上限（字节）。
pub(crate) const MAX_URI: usize = 2048;
/// `id=` 参数的长度上限。
const MAX_ID: usize = 256;
/// 表满且扫了没用之后，再失败这么多次才扫下一次。
const SWEEP_EVERY: u32 = 256;

/// 一个链接：`id` 是程序给的（可能是空的），`uri` 是地址。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Link<'a> {
    pub id: &'a str,
    pub uri: &'a str,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct LinkTable {
    /// 下标是编号；0 号不用。
    entries: Vec<Option<(String, String)>>,
    index: HashMap<(String, String), u16>,
    free: Vec<u16>,
    /// 表满之后失败了多少次（决定什么时候再扫）。
    misses: u32,
}

impl LinkTable {
    pub fn get(&self, n: u16) -> Option<Link<'_>> {
        let (id, uri) = self.entries.get(usize::from(n))?.as_ref()?;
        Some(Link { id, uri })
    }

    pub fn len(&self) -> usize {
        self.index.len()
    }

    /// 已经有的链接的编号。
    pub fn lookup(&self, id: &str, uri: &str) -> Option<u16> {
        self.index.get(&(id.to_string(), uri.to_string())).copied()
    }

    /// 表满了、并且该扫一遍了（调用方扫完用 `retain` 回收）。
    pub fn wants_sweep(&mut self) -> bool {
        if self.len() + 1 < MAX_LINKS {
            return false;
        }
        let due = self.misses.is_multiple_of(SWEEP_EVERY);
        self.misses = self.misses.wrapping_add(1);
        due
    }

    /// 只留下还在用的（`used[n]` 为真的）。
    pub fn retain(&mut self, used: &[bool]) {
        for n in 1..self.entries.len() {
            if used.get(n).copied().unwrap_or(false) {
                continue;
            }
            if let Some(key) = self.entries[n].take() {
                self.index.remove(&key);
                self.free.push(n as u16);
            }
        }
        // 腾出了地方：下次满了立刻可以再扫。
        if self.len() + 1 < MAX_LINKS {
            self.misses = 0;
        }
    }

    /// 记下一个新链接，返回它的编号；满了返回 0（不记）。
    pub fn insert(&mut self, id: &str, uri: &str) -> u16 {
        if self.len() + 1 >= MAX_LINKS {
            return 0;
        }
        let key = (id.to_string(), uri.to_string());
        let n = match self.free.pop() {
            Some(n) => n,
            None => {
                if self.entries.is_empty() {
                    self.entries.push(None);
                }
                self.entries.push(None);
                (self.entries.len() - 1) as u16
            }
        };
        self.entries[usize::from(n)] = Some(key.clone());
        self.index.insert(key, n);
        n
    }
}

/// OSC 8 的内容 `参数 ; 地址` → (id, 地址)。地址是空的表示关闭链接。
/// 太长、带控制字符的不要（`None`）；`id` 太长就当没有 id。
pub(crate) fn parse(text: &str) -> Option<(&str, &str)> {
    let (params, uri) = text.split_once(';')?;
    if uri.len() > MAX_URI || uri.chars().any(char::is_control) {
        return None;
    }
    let id = params
        .split(':')
        .find_map(|kv| kv.strip_prefix("id="))
        .filter(|id| id.len() <= MAX_ID && !id.chars().any(char::is_control))
        .unwrap_or("");
    Some((id, uri))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_are_reused_after_reclaiming() {
        let mut t = LinkTable::default();
        let a = t.insert("", "http://a/");
        let b = t.insert("", "http://b/");
        assert_eq!((a, b), (1, 2));
        assert_eq!(t.lookup("", "http://a/"), Some(1));
        assert_eq!(t.lookup("x", "http://a/"), None);
        let mut used = vec![false; 3];
        used[2] = true;
        t.retain(&used);
        assert!(t.get(1).is_none());
        assert_eq!(t.get(2).unwrap().uri, "http://b/");
        assert_eq!(t.insert("", "http://c/"), 1);
        assert_eq!(t.len(), 2);
    }

    #[test]
    fn a_full_table_refuses_and_rations_sweeps() {
        let mut t = LinkTable::default();
        for i in 0..MAX_LINKS * 2 {
            t.insert("", &format!("http://h/{i}"));
        }
        assert_eq!(t.len(), MAX_LINKS - 1);
        assert_eq!(t.insert("", "http://more/"), 0);
        // 第一次满了就该扫；扫了没用的话，要攒够一批才再扫。
        assert!(t.wants_sweep());
        let sweeps = (0..SWEEP_EVERY * 3).filter(|_| t.wants_sweep()).count();
        assert_eq!(sweeps, 3);
    }
}
