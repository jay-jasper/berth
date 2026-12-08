//! 新建弹层里输入的命令 → argv。

/// 按空白切分（不做 shell 引号解析：`"a b"` 会被切开；S1b 计划 4 的决定）。全是空白时为 None。
pub fn parse_command(input: &str) -> Option<Vec<String>> {
    let argv: Vec<String> = input.split_whitespace().map(str::to_owned).collect();
    (!argv.is_empty()).then_some(argv)
}

#[cfg(test)]
mod tests {
    use super::parse_command;

    #[test]
    fn blank_command_is_ignored() {
        assert_eq!(parse_command(""), None);
        assert_eq!(parse_command("   \t "), None);
    }

    #[test]
    fn command_is_split_on_whitespace() {
        assert_eq!(
            parse_command(" claude  --resume "),
            Some(vec!["claude".to_string(), "--resume".to_string()])
        );
    }
}
