//! 参数化快捷命令（`[[commands]]`，规格 E）：仓库的 `berth.toml` 与用户的 `config.toml` 同一种写法。
//!
//! 参数的值不拼进命令：`{{名字}}` 换成 `"${1}"` 这样的位置参数，值另外交给 shell。里面写什么都只是一个参数。

use berth_i18n::tr;
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Arg {
    pub name: String,
    /// 只能是其中之一；空 = 随便写。
    pub options: Vec<String>,
    /// 没有 = 一定要给。
    pub default: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Command {
    pub name: String,
    /// 原样的模板。
    pub run: String,
    /// 按位置参数的次序。
    pub args: Vec<Arg>,
    /// 占位换成位置参数之后的命令。
    script: String,
}

const MAX_COMMANDS: usize = 100;
const MAX_ARGS: usize = 20;
/// 一个值最多多长（字节）。
const MAX_VALUE: usize = 32 * 1024;

/// 解析 `commands` 这一项；写错的那一条略去并说明。
pub fn parse(v: &toml::Value) -> (Vec<Command>, Vec<String>) {
    let Some(items) = v.as_array() else {
        return (Vec::new(), vec![tr!("commands 要写成 [[commands]]").into()]);
    };
    let (mut out, mut warnings): (Vec<Command>, _) = (Vec::new(), Vec::new());
    if items.len() > MAX_COMMANDS {
        warnings.push(tr!(
            "commands 最多 {MAX_COMMANDS} 条，后面的没有采用",
            MAX_COMMANDS = MAX_COMMANDS
        ));
    }
    for (i, item) in items.iter().take(MAX_COMMANDS).enumerate() {
        match one(item) {
            Ok(c) if out.iter().any(|x| x.name == c.name) => {
                warnings.push(tr!("commands 第 {v} 条：名字和前面的重了", v = i + 1));
            }
            Ok(c) => out.push(c),
            Err(why) => warnings.push(tr!("commands 第 {v} 条：{why}", v = i + 1, why = why)),
        }
    }
    (out, warnings)
}

/// 看不见、或者会打乱显示的字符：控制字符、零宽字符、双向文字的控制符（和 `berth_shell::form::hidden` 一套，
/// 这里连制表符也算）。
pub fn hidden(c: char) -> bool {
    c.is_control()
        || matches!(c, '\u{AD}' | '\u{61C}' | '\u{180E}' | '\u{200B}'..='\u{200F}'
            | '\u{2028}'..='\u{202E}' | '\u{2060}'..='\u{206F}' | '\u{FEFF}'
            | '\u{E0000}'..='\u{E007F}')
}

fn text(v: Option<&toml::Value>) -> Option<String> {
    let s = v?.as_str()?;
    (!s.trim().is_empty()).then(|| s.trim().to_string())
}

fn one(v: &toml::Value) -> Result<Command, String> {
    let name = text(v.get("name"))
        .filter(|n| n.chars().count() <= 60 && !n.contains(hidden))
        .ok_or(tr!("要有 name（不超过 60 个字，没有看不见的字符）"))?;
    // `berth run a=b` 的 `a=b` 是参数，`-x` 是选项。
    if name.contains('=') || name.starts_with('-') {
        return Err(tr!("name 里不能有 =，也不能以 - 开头").into());
    }
    let run = text(v.get("run")).ok_or(tr!("要有 run（要跑的命令）"))?;
    // 批准之前给用户看的就是它：不能有看不见的、会改写屏幕的字符。
    if run.contains(|c| hidden(c) && c != '\n' && c != '\t') {
        return Err(tr!("run 里有看不见的字符").into());
    }
    let mut args = Vec::new();
    if let Some(list) = v.get("args") {
        for a in list.as_array().ok_or(tr!("args 要写成一串 { name = … }"))? {
            args.push(arg(a)?);
        }
    }
    let script = script(&run, &mut args)?;
    if args.len() > MAX_ARGS {
        return Err(tr!("最多 {MAX_ARGS} 个参数", MAX_ARGS = MAX_ARGS));
    }
    Ok(Command {
        name,
        run,
        args,
        script,
    })
}

fn arg(v: &toml::Value) -> Result<Arg, String> {
    let name = text(v.get("name"))
        .filter(|n| is_name(n))
        .ok_or(tr!("参数的 name 只能用字母、数字、_ 和 -"))?;
    let options: Option<Vec<String>> = match v.get("options") {
        None => Some(Vec::new()),
        Some(o) => o.as_array().and_then(|a| {
            let list = a.iter().map(|x| Some(x.as_str()?.to_string()));
            list.collect()
        }),
    };
    let options = options.ok_or(tr!("{name} 的 options 要写成一串字符串", name = name))?;
    let default = match v.get("default") {
        None => None,
        Some(d) => Some(
            d.as_str()
                .ok_or(tr!("{name} 的 default 要是字符串", name = name))?
                .to_string(),
        ),
    };
    if options.iter().chain(&default).any(|v| v.contains(hidden)) {
        return Err(tr!(
            "{name} 的 options、default 里有看不见的字符",
            name = name
        ));
    }
    if let Some(d) = &default
        && !options.is_empty()
        && !options.contains(d)
    {
        return Err(tr!("{name} 的 default 不在 options 里", name = name));
    }
    Ok(Arg {
        name,
        options,
        default,
    })
}

fn is_name(s: &str) -> bool {
    !s.is_empty()
        && s.chars()
            .all(|c| c.is_alphanumeric() || c == '_' || c == '-')
}

/// 把 `{{名字}}` 换成 `"${n}"`。没在 `args` 里写过的补成一个必填的。不像名字的（`{{.ID}}`）原样留着。
///
/// 引号里的 `{{…}}` 报错：再加一层引号就成了没有引号，值会被拆开、当通配符展开（值里的命令怎样都不会执行）。
/// 认不准是不是在引号里的地方（双引号里的 `$(…)` 之后、heredoc 之后）也报错。
fn script(run: &str, args: &mut Vec<Arg>) -> Result<String, String> {
    let mut out = String::new();
    // `'`、`"`；`$` 表示 `$'…'`（里面反斜杠算数）。
    let mut quote: Option<char> = None;
    let mut unsure = false;
    let mut rest = run;
    while let Some(c) = rest.chars().next() {
        if let Some(inner) = rest.strip_prefix("{{")
            && let Some(end) = inner.find("}}")
            && is_name(inner[..end].trim())
        {
            let name = inner[..end].trim();
            if quote.is_some() {
                // 和 format! 一样：{{ }} 是花括号本身，显示成 {{名字}}。
                return Err(tr!(
                    "{{{{{name}}}}} 不要写在引号里（会自己加）",
                    name = name
                ));
            }
            if unsure {
                return Err(tr!(
                    "{{{{{name}}}}} 不能写在 heredoc、双引号里的 $(…) 后面：把它挪到前面，或者先存进变量",
                    name = name
                ));
            }
            let at = args.iter().position(|a| a.name == name);
            let n = at.unwrap_or_else(|| {
                args.push(Arg {
                    name: name.into(),
                    options: Vec::new(),
                    default: None,
                });
                args.len() - 1
            });
            out.push_str(&format!("\"${{{}}}\"", n + 1));
            rest = &inner[end + 2..];
            continue;
        }
        // 一次照抄几个字节。
        let mut take = c.len_utf8();
        match (quote, c) {
            // 注释：到行尾都不算。
            (None, '#') if out.is_empty() || out.ends_with(char::is_whitespace) => {
                take = rest.find('\n').unwrap_or(rest.len());
            }
            (None, '$') if rest.starts_with("$'") => (quote, take) = (Some('$'), 2),
            (None, '<') if rest.starts_with("<<<") => take = 3,
            (None, '<') if rest.starts_with("<<") => unsure = true,
            (None, '\'' | '"') => quote = Some(c),
            (Some('$'), '\'') => quote = None,
            (Some('"'), '`') => unsure = true,
            (Some('"'), '$') if rest.starts_with("$(") => unsure = true,
            (Some(q), c) if q == c && q != '$' => quote = None,
            // 反斜杠后面的那个字不算引号（单引号里除外）。
            (None | Some('"' | '$'), '\\') => {
                take += rest[1..].chars().next().map_or(0, char::len_utf8);
            }
            _ => {}
        }
        out.push_str(&rest[..take]);
        rest = &rest[take..];
    }
    Ok(out)
}

impl Command {
    /// 每个位置参数的值。多给的、不在选项里的、没给又没有缺省的：说明哪里不对。
    pub fn values(&self, given: &[(String, String)]) -> Result<Vec<String>, String> {
        if let Some((k, _)) = given
            .iter()
            .find(|(k, _)| !self.args.iter().any(|a| a.name == *k))
        {
            let known: Vec<&str> = self.args.iter().map(|a| a.name.as_str()).collect();
            return Err(match known.is_empty() {
                true => tr!("「{name}」没有参数", name = self.name),
                false => tr!("没有参数 {k}（有：{v}）", k = k, v = known.join(tr!("、"))),
            });
        }
        let value = |a: &Arg| -> Result<String, String> {
            let given = given.iter().rev().find(|(k, _)| *k == a.name);
            let v = given.map(|(_, v)| v.clone()).or_else(|| a.default.clone());
            let v = v.ok_or_else(|| match a.options.is_empty() {
                true => tr!("要给 {name}=…", name = a.name),
                false => tr!(
                    "要给 {name}=…（{v}）",
                    name = a.name,
                    v = a.options.join(tr!("、"))
                ),
            })?;
            if !a.options.is_empty() && !a.options.contains(&v) {
                return Err(tr!(
                    "{name} 只能是 {v}",
                    name = a.name,
                    v = a.options.join(tr!("、"))
                ));
            }
            if v.contains('\0') || v.len() > MAX_VALUE {
                return Err(tr!("{name} 的值用不了", name = a.name));
            }
            Ok(v)
        };
        self.args.iter().map(value).collect()
    }

    /// 要执行的命令行。`shell`：用户的登录 shell（`$SHELL`）。
    pub fn argv(&self, shell: &str, values: Vec<String>) -> Vec<String> {
        // 登录 shell 才有用户的 PATH（cargo、brew）。别的 shell 的位置参数写法不一样，用 sh。
        let known = matches!(shell.rsplit('/').next(), Some("zsh" | "bash"));
        let (shell, flags) = match known {
            true => (shell, "-lc"),
            false => ("/bin/sh", "-c"),
        };
        let mut argv = vec![
            shell.to_string(),
            flags.into(),
            self.script.clone(),
            "berth".into(),
        ];
        argv.extend(values);
        argv
    }

    /// Windows 上给 `cmd /C` 的一行：每个 `{{名字}}` 换成加了引号的值（`values` 按 `args` 的次序）。
    /// `cmd` 没有位置参数：值里有引号、百分号、换行（会跳出引号、展开变量）的不收。
    pub fn cmd_line(&self, values: Vec<String>) -> Result<String, String> {
        if !self.args.is_empty() && self.run.contains('"') {
            return Err(
                tr!("带参数的命令在 Windows 上，模板里不能自己写双引号（值会自动加上）").into(),
            );
        }
        if let Some(bad) = values.iter().find(|v| {
            v.ends_with('\\')
                || v.chars()
                    .any(|c| matches!(c, '"' | '%' | '!' | '^' | '\r' | '\n' | '\0'))
        }) {
            return Err(tr!(
                "这个值在 Windows 的 cmd 里不能安全地传：{bad}（不能有引号、百分号、!、^、换行，不能以反斜杠结尾）",
                bad = bad
            ));
        }
        let mut out = String::new();
        let mut rest = self.run.as_str();
        while let Some(at) = rest.find("{{") {
            out.push_str(&rest[..at]);
            let inner = &rest[at + 2..];
            match inner.find("}}").map(|end| (end, inner[..end].trim())) {
                Some((end, name)) if is_name(name) => {
                    let i = self.args.iter().position(|a| a.name == name);
                    let v = i.and_then(|i| values.get(i)).cloned().unwrap_or_default();
                    out.push_str(&format!("\"{v}\""));
                    rest = &inner[end + 2..];
                }
                _ => {
                    out.push_str("{{");
                    rest = inner;
                }
            }
        }
        out.push_str(rest);
        Ok(out)
    }

    /// 给用户看、批准时算哈希的全文：命令与每个参数的规定。
    pub fn full_text(&self) -> String {
        let mut out = self.run.clone();
        for a in &self.args {
            out.push_str(&format!("\n{{{{{}}}}}", a.name));
            if !a.options.is_empty() {
                let options: Vec<String> = a.options.iter().map(|o| format!("{o:?}")).collect();
                out.push_str(&tr!("：{v}", v = options.join(" | ")));
            }
            if let Some(d) = &a.default {
                out.push_str(&format!("（缺省 {d:?}）"));
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn windows_command_lines_quote_each_value() {
        let c = cmd("cargo test -p {{crate}} {{filter}}");
        assert_eq!(
            c.cmd_line(vec!["berthd".into(), "a b&c".into()]).unwrap(),
            "cargo test -p \"berthd\" \"a b&c\""
        );
        // 引号、百分号、换行、`!`、`^`、结尾的反斜杠：在 cmd 里会跳出引号、展开变量或吃掉后面的引号，不收。
        for bad in ["a\"b", "%PATH%", "a\nb", "!x!", "a^b", "dir\\"] {
            assert!(c.cmd_line(vec!["x".into(), bad.into()]).is_err(), "{bad:?}");
        }
        assert_eq!(cmd("echo hi").cmd_line(Vec::new()).unwrap(), "echo hi");
        // 模板里自己写了引号（按 sh 的规矩检查过，cmd 的规矩不一样）：带参数的不收。
        assert!(
            cmd("echo 'it\"s' {{x}}")
                .cmd_line(vec!["a".into()])
                .is_err()
        );
    }

    use super::*;

    fn list(toml: &str) -> (Vec<Command>, Vec<String>) {
        let t: toml::Table = toml.parse().unwrap();
        parse(&t["commands"])
    }

    fn cmd(run: &str) -> Command {
        let t: toml::Table = format!("commands = [{{ name = 'x', run = {run:?} }}]")
            .parse()
            .unwrap();
        let (mut c, w) = parse(&t["commands"]);
        assert!(w.is_empty(), "{w:?}");
        c.remove(0)
    }

    fn given(v: &[(&str, &str)]) -> Vec<(String, String)> {
        v.iter()
            .map(|(a, b)| (a.to_string(), b.to_string()))
            .collect()
    }

    #[test]
    fn the_example_from_the_spec() {
        let (c, w) = list(
            "[[commands]]\nname = '跑单个测试'\nrun = 'cargo test -p {{crate}} {{name}}'\nargs = [\n\
             { name = 'crate', options = ['berthd', 'berth-app'] },\n{ name = 'name', default = '' },\n]\n",
        );
        assert!(w.is_empty(), "{w:?}");
        let c = &c[0];
        assert_eq!(c.script, "cargo test -p \"${1}\" \"${2}\"");
        assert_eq!(
            c.values(&given(&[("crate", "berthd")])).unwrap(),
            ["berthd", ""]
        );
        for (bad, says) in [
            (&[][..], "berthd、berth-app"),
            (&[("crate", "x")][..], "只能是"),
            (&[("crate", "berthd"), ("nope", "1")][..], "没有参数 nope"),
        ] {
            let e = c.values(&given(bad)).unwrap_err();
            assert!(e.contains(says), "{e}");
        }
        assert_eq!(
            c.full_text(),
            "cargo test -p {{crate}} {{name}}\n{{crate}}：\"berthd\" | \"berth-app\"\n{{name}}（缺省 \"\"）"
        );
        assert_eq!(
            c.argv("/bin/zsh", vec!["a b".into()])[..2],
            ["/bin/zsh", "-lc"]
        );
        assert_eq!(c.argv("/usr/bin/fish", vec![])[..2], ["/bin/sh", "-c"]);
    }

    #[test]
    fn placeholders_are_found_outside_quotes_only() {
        assert_eq!(
            cmd("a {{x}} {{ y }} {{x}}").script,
            "a \"${1}\" \"${2}\" \"${1}\""
        );
        assert_eq!(cmd("a 'q' \"q\" {{x}}").script, "a 'q' \"q\" \"${1}\"");
        assert_eq!(cmd("a \\' {{x}} \\\"").script, "a \\' \"${1}\" \\\"");
        // 别的工具的模板原样留着。
        let docker = "docker ps --format '{{.ID}} {{json .}}' é{{";
        assert_eq!(cmd(docker).script, docker);
        assert!(cmd(docker).args.is_empty());
        // 注释、`$'…'` 里的引号不算数；`<<<` 不是 heredoc。
        assert_eq!(
            cmd("# don't {{x}}\na {{y}}").script,
            "# don't {{x}}\na \"${1}\""
        );
        assert_eq!(
            cmd("a#'b' $'a\\'b' {{x}}").script,
            "a#'b' $'a\\'b' \"${1}\""
        );
        assert_eq!(cmd("cat <<< {{x}}").script, "cat <<< \"${1}\"");
        for bad in [
            "a '{{x}}'",
            "a \"b {{x}}\"",
            "a \"\\\" {{x}}\"",
            "a \"$(b \"{{x}}\")\"",
            "a \"`b \"{{x}}\"`\"",
            "cat <<E\n{{x}}\nE",
        ] {
            let (c, w) = list(&format!("commands = [{{ name = 'x', run = {bad:?} }}]"));
            assert!(c.is_empty() && w[0].contains("{{x}}"), "{bad}: {w:?}");
        }
    }

    /// 不管写什么，值都原样到达，一个字也不会被当成命令。
    #[cfg(unix)]
    #[test]
    fn values_are_never_run() {
        let nasty = [
            "$(touch pwned)",
            "`touch pwned`",
            "'; touch pwned; '",
            "\"; touch pwned; \"",
            "a\nb",
            "-n",
            "*",
            "\\",
            "$HOME",
            "é 中",
        ];
        // 第十个往后的位置参数要写花括号；前面的给空的。
        let tenth: String = (0..11).map(|i| format!("{{{{a{i}}}}} ")).collect();
        let tenth = format!("true {tenth}; printf %s {{{{x}}}}");
        for run in ["printf %s {{x}}", "true 'q' && printf %s {{x}}", &tenth] {
            let mut c = cmd(run);
            for a in c.args.iter_mut().filter(|a| a.name != "x") {
                a.default = Some(String::new());
            }
            for v in nasty {
                let shells = ["/bin/sh", "/bin/bash", "/bin/zsh"];
                for shell in shells
                    .into_iter()
                    .filter(|s| std::path::Path::new(s).exists())
                {
                    let argv = c.argv(shell, c.values(&given(&[("x", v)])).unwrap());
                    let dir = std::env::temp_dir();
                    let o = std::process::Command::new(&argv[0])
                        .args(&argv[1..])
                        .current_dir(&dir)
                        .env("HOME", &dir)
                        .output()
                        .unwrap();
                    assert_eq!(String::from_utf8_lossy(&o.stdout), v, "{run}");
                    assert!(!dir.join("pwned").exists());
                }
            }
        }
    }

    /// 批准之前给用户看的就是这些字：不能有能改写屏幕、看不见的。
    #[test]
    fn hidden_characters_are_refused() {
        for bad in [
            r#"name = 'x', run = "evil #\u001b[2K\rmake test""#,
            r#"name = 'x', run = "a\u202eb""#,
            r#"name = "x\u200b", run = 'a'"#,
            r#"name = 'x', run = 'a {{b}}', args = [{ name = 'b', options = ["1\n2"] }]"#,
            r#"name = 'x', run = 'a {{b}}', args = [{ name = 'b', default = "\t" }]"#,
        ] {
            let (c, w) = list(&format!("commands = [{{ {bad} }}]"));
            assert!(c.is_empty() && w[0].contains("看不见"), "{bad}: {w:?}");
        }
        assert_eq!(cmd("a\n\tb").run, "a\n\tb");
    }

    #[test]
    fn mistakes_cost_only_themselves() {
        let (c, w) = list(
            "[[commands]]\nname = 'ok'\nrun = 'make'\n[[commands]]\nname = 'ok'\nrun = 'x'\n\
             [[commands]]\nrun = 'x'\n[[commands]]\nname = 'a=b'\nrun = 'x'\n[[commands]]\nname = 'c'\n\
             [[commands]]\nname = 'd'\nrun = 'x'\nargs = [{ name = 'a', options = ['1'], default = '2' }]\n",
        );
        assert_eq!((c.len(), w.len()), (1, 5), "{w:?}");
        assert!(w[0].contains("第 2 条") && w[4].contains("default"));
        assert!(!parse(&toml::Value::Integer(1)).1.is_empty());
    }
}
