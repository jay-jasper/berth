//! 文件标签里的查找与跳到行（工作区与标签页规格 5.6）：一个输入框，`:120` 跳到第 120 行，别的字是找下一处（不分大小写）。

use super::FileLine;

/// `:行号` → 第几行（从 1 数）；不是这种写法是 None。
pub fn jump(query: &str) -> Option<usize> {
    query
        .trim()
        .strip_prefix(':')?
        .trim()
        .parse()
        .ok()
        .filter(|n| *n > 0)
}

/// 从 `after` 那一行之后找下一处（到尾了从头再找）：(行下标, 第几处, 一共几处)。找不到是 None。
pub fn next_match(
    lines: &[FileLine],
    query: &str,
    after: Option<usize>,
) -> Option<(usize, usize, usize)> {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return None;
    }
    let hits: Vec<usize> = lines
        .iter()
        .enumerate()
        .filter(|(_, (t, _))| t.to_lowercase().contains(&q))
        .map(|(i, _)| i)
        .collect();
    let k = match after {
        Some(a) => hits.iter().position(|&i| i > a).unwrap_or(0),
        None => 0,
    };
    hits.get(k).map(|&i| (i, k + 1, hits.len()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(texts: &[&str]) -> Vec<FileLine> {
        texts.iter().map(|t| (t.to_string(), Vec::new())).collect()
    }

    #[test]
    fn colon_number_jumps() {
        assert_eq!(jump(":120"), Some(120));
        assert_eq!(jump(" : 7 "), Some(7));
        assert_eq!(jump(":0"), None);
        assert_eq!(jump("120"), None);
        assert_eq!(jump(":x"), None);
    }

    #[test]
    fn find_wraps_and_counts() {
        let l = lines(&["Alpha", "beta", "ALPHA beta", "gamma"]);
        assert_eq!(next_match(&l, "alpha", None), Some((0, 1, 2)));
        assert_eq!(next_match(&l, "alpha", Some(0)), Some((2, 2, 2)));
        assert_eq!(
            next_match(&l, "alpha", Some(2)),
            Some((0, 1, 2)),
            "wraps to the top"
        );
        assert_eq!(next_match(&l, "delta", None), None);
        assert_eq!(next_match(&l, "", None), None);
    }
}
