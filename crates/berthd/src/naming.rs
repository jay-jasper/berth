//! pane 命名的 agent 总结（pane 命名规格 3.4，默认关）：一轮结束时把用户这轮说的话交给 agent 自己的命令行，
//! 让它给出 2–5 个词的名字。失败了只记日志，名字不变。

use std::process::Command;
use std::time::Duration;

const TIMEOUT: Duration = Duration::from_secs(60);
/// 名字最多多少个字。
const NAME_MAX: usize = 40;
fn instruction() -> &'static str {
    berth_i18n::tr!(
        "用 2 到 5 个词概括下面这个任务，当作终端标签页的名字。\
只输出名字本身，不要引号、标点或解释；用任务本身的语言。\n\n任务：\n"
    )
}

/// 跑 `command`，stdin 给指令加 `prompt`。
pub(crate) fn summarize(command: &[String], prompt: &str) -> Option<String> {
    let (program, args) = command.split_first()?;
    let Some(exe) = crate::prs::locate(program) else {
        log::info!("naming: {program} not found");
        return None;
    };
    let mut cmd = Command::new(exe);
    cmd.args(args)
        .current_dir(std::env::temp_dir())
        // 不是哪个 pane 里的 agent：Berth 的 hook 不认它。
        .env_remove("BERTH_PANE_ID");
    let input = format!("{}{prompt}\n", instruction()).into_bytes();
    let Ok((status, out, err)) = crate::prs::run_captured(cmd, Some(input), TIMEOUT) else {
        log::info!("naming: {program} did not finish");
        return None;
    };
    if !status.success() {
        let err = String::from_utf8_lossy(&err);
        log::info!("naming: {program} failed: {}", err.trim());
        return None;
    }
    tidy(&String::from_utf8_lossy(&out?))
}

/// 输出的第一行非空文字：去掉控制字符与改书写方向的字符、两头的引号与 Markdown 记号、句末标点，最多 40 个字。
pub(crate) fn tidy(out: &str) -> Option<String> {
    let line = out.lines().map(str::trim).find(|l| !l.is_empty())?;
    let bidi = |c| matches!(c, '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}');
    let line: String = line
        .chars()
        .filter(|c| !c.is_control() && !bidi(*c))
        .collect();
    // 引号与句末标点可能互相包着（`"名字".`）：反复剥到不变为止。
    let mut line = line.as_str();
    loop {
        let next = line
            .trim_matches(|c: char| c.is_whitespace() || "\"'“”‘’「」『』`*#".contains(c))
            .trim_end_matches(|c: char| "。.!！?？,，;；:：".contains(c));
        if next == line {
            break;
        }
        line = next;
    }
    let name: String = line.chars().take(NAME_MAX).collect();
    (!name.is_empty()).then_some(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_answer_is_tidied() {
        assert_eq!(
            tidy("\n  \"修复登录跳转\"。\n解释……").as_deref(),
            Some("修复登录跳转")
        );
        assert_eq!(
            tidy("**Fix login redirect.**").as_deref(),
            Some("Fix login redirect")
        );
        assert_eq!(tidy("a\u{1b}[31mb\u{202e}").as_deref(), Some("a[31mb"));
        assert_eq!(
            tidy("x".repeat(100).as_str()).map(|s| s.chars().count()),
            Some(40)
        );
        assert_eq!(tidy("  \n\"\"\n"), None);
        assert_eq!(
            tidy("\"Fix login redirect\".").as_deref(),
            Some("Fix login redirect")
        );
    }
}
