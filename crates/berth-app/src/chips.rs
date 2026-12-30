//! 现代输入框上的小标签点了弹的菜单（照 Warp）：目录标签选一个目录 `cd` 过去，分支标签选一个分支
//! `git switch` 过去。这里只算菜单里有什么、选了要执行什么命令。

use std::path::Path;

/// 目录菜单里的一项。
#[derive(Clone, Debug, PartialEq)]
pub enum DirChoice {
    /// 去这个目录。
    Go(String),
    /// 弹系统的选文件夹框。
    Browse,
}

/// 目录菜单：上几级（最多 4 级）、主目录、别的 pane 在的目录（最多 6 个），最后「选择文件夹…」。
/// 去掉现在就在的、重复的。
pub fn dir_choices(cwd: &str, home: &str, others: &[String]) -> Vec<DirChoice> {
    let mut out: Vec<String> = Vec::new();
    let mut add = |d: &str| {
        if !d.is_empty() && d != cwd && !out.iter().any(|o| o == d) {
            out.push(d.to_string());
        }
    };
    for up in Path::new(cwd).ancestors().skip(1).take(4) {
        add(&up.display().to_string());
    }
    add(home);
    for o in others.iter().take(6) {
        add(o);
    }
    let mut v: Vec<DirChoice> = out.into_iter().map(DirChoice::Go).collect();
    v.push(DirChoice::Browse);
    v
}

/// 去 `dir` 的命令：只有字母、数字和 `/._-~+@,:` 的原样写；别的用单引号包起来（里面的单引号写成 `'\''`），
/// 不让 shell 展开 `$`、空格断开。
pub fn cd_command(dir: &str) -> String {
    format!("cd {}", shell_word(dir))
}

/// 命令里的一个词：普通的原样，别的单引号包起来。
pub fn shell_word(s: &str) -> String {
    let plain = !s.is_empty()
        && s.chars()
            .all(|c| c.is_alphanumeric() || "/._-~+@,:".contains(c));
    match plain {
        true => s.to_string(),
        false => format!("'{}'", s.replace('\'', "'\\''")),
    }
}

/// `git branch` 的输出 → 别的本地分支（现在这个不要），最多 20 个。
pub fn other_branches(listing: &str, current: &str) -> Vec<String> {
    listing
        .lines()
        .map(str::trim)
        .filter(|b| !b.is_empty() && *b != current)
        .take(20)
        .map(String::from)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dir_menu_lists_parents_home_and_other_panes() {
        let others = vec!["/w/app".to_string(), "/w/berth/crates".to_string()];
        let v = dir_choices("/w/berth/crates", "/home/me", &others);
        assert_eq!(
            v,
            vec![
                DirChoice::Go("/w/berth".into()),
                DirChoice::Go("/w".into()),
                DirChoice::Go("/".into()),
                DirChoice::Go("/home/me".into()),
                DirChoice::Go("/w/app".into()),
                DirChoice::Browse,
            ]
        );
    }

    #[test]
    fn commands_quote_and_branches_skip_current() {
        assert_eq!(cd_command("/w/my dir"), "cd '/w/my dir'");
        assert_eq!(cd_command("/w/app"), "cd /w/app");
        assert_eq!(cd_command("/w/$HOME it's"), "cd '/w/$HOME it'\\''s'");
        assert_eq!(
            other_branches("main\n  feature/x\nfix\n", "main"),
            ["feature/x", "fix"]
        );
    }
}
