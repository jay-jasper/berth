//! shell 集成（S5c 计划 1）：真的 zsh / bash 在真的 PTY 里，临时 HOME、各种用户配置，看报出来的命令对不对。
//! 没装的 shell 跳过。
#![cfg(unix)]

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use berthd::ids::new_pane_id;
use berthd::pane::{PaneEvent, PaneIo, PaneSpawn, build_env, spawn};
use berthd::paths::Paths;
use berthd::shims;
use term_core::commands::{Command, Which};
use term_core::{TermEngine, TermEvent, Terminal};

struct Shell {
    term: Terminal,
    io: PaneIo,
    rx: Receiver<PaneEvent>,
    cwd: String,
    home: PathBuf,
}

impl Drop for Shell {
    fn drop(&mut self) {
        self.io.kill(Duration::ZERO);
        std::thread::sleep(Duration::from_millis(100));
    }
}

impl Shell {
    /// `files`：临时 HOME 里的文件。
    fn start(name: &str, shell: &Path, files: &[(&str, &str)]) -> Shell {
        let mut s = Shell::open(name, shell, files, true);
        s.until("first prompt", |s| !s.commands().is_empty());
        s
    }

    fn open(name: &str, shell: &Path, files: &[(&str, &str)], marks: bool) -> Shell {
        let base = std::env::temp_dir().join(format!("bm{}{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let p = Paths {
            run_dir: base.join("r"),
            data_dir: base.join("d"),
        };
        p.ensure().unwrap();
        let home = base.join("h");
        std::fs::create_dir_all(&home).unwrap();
        // macOS 的临时目录是个符号链接：解开，`~` 才缩得出来。
        let home = home.canonicalize().unwrap();
        for (file, text) in files {
            std::fs::write(home.join(file), text).unwrap();
        }
        let it = shims::install(&p.data_dir, Path::new("/nonexistent/berth")).unwrap();
        let var = |k: &str, v: OsString| (OsString::from(k), v);
        let mut env = build_env(
            vec![
                var("HOME", home.clone().into()),
                var("PATH", "/usr/bin:/bin:/usr/sbin:/sbin".into()),
                var("LANG", "en_US.UTF-8".into()),
                // macOS 的 bash 3.2 启动时会劝人换 zsh。
                var("BASH_SILENCE_DEPRECATION_WARNING", "1".into()),
            ],
            "p",
        );
        let argv = shims::rewrite(&[shell.into()], &mut env, &it);
        shims::set_marks(&mut env, marks);
        let id = new_pane_id();
        let holder = berth_session::locate::holder_exe().expect("build berth-pty first");
        let spec = PaneSpawn {
            argv,
            cwd: home.clone(),
            env,
            cols: 100,
            rows: 40,
        };
        spawn(&p, &id, &holder, spec).unwrap();
        let (tx, rx) = channel();
        let (_, io) = PaneIo::connect(
            &p.holder_socket(&id).unwrap(),
            berth_pty::protocol::RESUME_OLDEST,
            Duration::from_secs(5),
            move |ev| {
                let _ = tx.send(ev);
            },
        )
        .unwrap();
        Shell {
            term: Terminal::new(100, 40),
            io,
            rx,
            cwd: String::new(),
            home,
        }
    }

    fn pump(&mut self) {
        while let Ok(ev) = self.rx.recv_timeout(Duration::from_millis(30)) {
            let PaneEvent::Output { bytes, .. } = ev else {
                continue;
            };
            let mut events = Vec::new();
            self.term.feed(&bytes, &mut events);
            self.io.write(self.term.take_replies());
            for e in events {
                if let TermEvent::Cwd { path, .. } = e {
                    self.cwd = path;
                }
            }
        }
    }

    fn until(&mut self, what: &str, done: impl Fn(&Shell) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            self.pump();
            if done(self) {
                return;
            }
            assert!(Instant::now() < deadline, "{what}:\n{}", self.screen());
        }
    }

    fn screen(&self) -> String {
        let rows: Vec<String> = (0..40).map(|y| self.term.row_text(y)).collect();
        format!("{}\n{:?}", rows.join("\n").trim_end(), self.commands())
    }

    /// 屏幕上的各条命令，最后一条是现在的提示符。
    fn commands(&self) -> Vec<(u16, Command)> {
        (0..40)
            .filter_map(|y| {
                let id = self.term.row_command(y)?.id;
                Some((y, self.term.command(id)?.clone()))
            })
            .collect()
    }

    /// 打一行命令，等它结束（多了一个提示符），返回这条。
    fn run(&mut self, line: &str) -> Command {
        let n = self.commands().len();
        self.io.write(format!("{line}\r").into_bytes());
        self.until(line, |s| {
            let c = s.commands();
            c.len() > n && !c[n - 1].1.running
        });
        self.commands()[n - 1].1.clone()
    }

    /// 和「复制输出」走同一条路：终点核对过、去掉了 zsh 补的行尾标记。
    fn output(&self, c: &Command) -> Option<String> {
        let row = self.commands().iter().find(|(_, other)| other == c)?.0;
        let at = self.term.history_range().end + u64::from(row);
        let (start, end) = self.term.find_command(Which::At(at))?.output?;
        let block = false;
        let span = term_core::selection::Span { start, end, block };
        Some(self.term.selection_text(span, 1 << 20).0)
    }
}

fn shells(name: &str) -> Vec<PathBuf> {
    ["/bin", "/usr/bin", "/opt/homebrew/bin", "/usr/local/bin"]
        .iter()
        .map(|d| Path::new(d).join(name))
        .filter(|p| p.exists())
        .filter(|p| {
            // `/bin` 与 `/usr/bin` 常是同一个。
            !(p.starts_with("/usr/bin") && Path::new("/bin").join(name).exists())
        })
        .collect()
}

fn has_ps0(bash: &Path) -> bool {
    let out = std::process::Command::new(bash)
        .args(["-c", "echo $((BASH_VERSINFO[0] * 100 + BASH_VERSINFO[1]))"])
        .output()
        .unwrap();
    String::from_utf8_lossy(&out.stdout)
        .trim()
        .parse::<u32>()
        .unwrap()
        >= 404
}

/// 两种 shell 都该有的行为。`full`：报得出命令文字与输出。
fn check(mut s: Shell, full: bool) {
    let c = s.run("echo hi; false");
    assert_eq!(c.exit, Some(1), "{}", s.screen());
    if full {
        assert_eq!(c.text, "echo hi; false");
        assert_eq!(s.output(&c).as_deref(), Some("hi\n"), "{}", s.screen());
    }
    assert_eq!(s.run("true").exit, Some(0));
    // 空回车：不是命令，上一条的退出码不会重算一遍。
    s.run("(exit 3)");
    let n = s.commands().len();
    s.io.write(b"\r".to_vec());
    s.until("an empty line", |s| s.commands().len() > n);
    let empty = s.commands()[n - 1].1.clone();
    assert_eq!((empty.exit, empty.start), (None, None), "{}", s.screen());
    // 非 ASCII、特殊字符、没有换行结尾的输出。
    let c = s.run("printf '%s' '中 % ;\\'");
    assert_eq!(c.exit, Some(0));
    if full {
        assert_eq!(c.text, "printf '%s' '中 % ;\\'");
        // zsh 给没换行的输出补的「%」与空格不算。
        assert_eq!(s.output(&c).as_deref(), Some("中 % ;\\"), "{}", s.screen());
        // 太长、终端收不下的命令：不说是什么，输出照样有。
        let c = s.run(&format!(": {}; echo long", "中".repeat(450)));
        assert_eq!((c.exit, c.text.as_str()), (Some(0), ""));
        assert!(s.output(&c).unwrap().ends_with("long\n"), "{}", s.screen());
    }
    // 目录，带空格与非 ASCII。
    s.run("mkdir 'a 中' && cd 'a 中'");
    let want = s.home.join("a 中").canonicalize().unwrap();
    assert_eq!(Path::new(&s.cwd).canonicalize().unwrap(), want);
    // `$?` 照常。
    s.run("(exit 5)");
    let c = s.run("echo code=$?");
    assert!(s.screen().contains("code=5"), "{}", s.screen());
    if full {
        assert_eq!(s.output(&c).as_deref(), Some("code=5\n"));
    }
    // 清屏之后还认得提示符。
    s.io.write(b"\x0c".to_vec());
    s.until("after ctrl-l", |s| {
        s.commands().first().is_some_and(|c| c.0 == 0)
    });
    assert_eq!(s.run("(exit 9)").exit, Some(9), "{}", s.screen());
}

#[test]
fn zsh_reports_its_commands() {
    for zsh in shells("zsh") {
        check(Shell::start("z1", &zsh, &[]), true);
    }
}

#[test]
fn bash_reports_its_commands() {
    for (i, bash) in shells("bash").iter().enumerate() {
        let full = has_ps0(bash);
        check(Shell::start(&format!("b{i}"), bash, &[]), full);
    }
}

#[test]
fn zsh_user_hooks_and_odd_options_keep_working() {
    // 每次重建提示符的框架、自己的 precmd / preexec、打印东西、数组从 0 开始、严格模式。
    let rc = r#"
setopt ksh_arrays prompt_subst nounset sh_word_split
autoload -Uz add-zsh-hook
mine() { local s=$?; echo "mine $s"; PROMPT="[$s] %~ > "; }
add-zsh-hook precmd mine
before() { echo "before $1"; }
add-zsh-hook preexec before
"#;
    for zsh in shells("zsh") {
        let mut s = Shell::start("z2", &zsh, &[(".zshrc", rc)]);
        let c = s.run("(exit 4)");
        assert_eq!((c.exit, c.text.as_str()), (Some(4), "(exit 4)"));
        // 自己的 precmd 打印的（mine 4）不算进输出。
        assert_eq!(s.output(&c).as_deref(), Some("before (exit 4)\n"));
        assert!(
            s.screen().contains("mine 4") && s.screen().contains("[4] ~"),
            "{}",
            s.screen()
        );
        assert_eq!(s.run("echo ok").exit, Some(0));
        assert!(!s.screen().contains("parameter not set"), "{}", s.screen());
        // 多行命令。
        let c = s.run("for i in 1 2; do\recho n$i\rdone");
        assert_eq!(c.exit, Some(0));
        assert!(
            c.text.contains("echo n$i") && c.text.contains('\n'),
            "{:?}",
            c.text
        );
    }
}

#[test]
fn bash_user_prompt_commands_keep_working() {
    let string = "PROMPT_COMMAND='s=$?; echo \"mine $s\"; PS1=\"[$s] \"; '\nset -u\n";
    let array = "PROMPT_COMMAND=('s=$?; PS1=\"[$s] \"' 'echo mine $s')\nPS0='zero '\n";
    let trap = "trap 'debugged=1' DEBUG\nHISTCONTROL=ignoreboth\n";
    for (i, bash) in shells("bash").iter().enumerate() {
        let modern = has_ps0(bash);
        for (j, rc) in [string, array, trap].into_iter().enumerate() {
            if !modern && j == 1 {
                continue; // 旧 bash 不支持数组的 PROMPT_COMMAND 与 PS0
            }
            let mut s = Shell::start(&format!("c{i}{j}"), bash, &[(".bashrc", rc)]);
            assert_eq!(s.run("(exit 4)").exit, Some(4), "{}", s.screen());
            if j < 2 {
                let text = s.screen();
                assert!(text.contains("mine 4") && text.contains("[4]"), "{text}");
            }
            let c = s.run("echo ok");
            assert_eq!(c.exit, Some(0), "{}", s.screen());
            assert!(!s.screen().contains("unbound variable"), "{}", s.screen());
            if modern {
                assert_eq!(c.text, "echo ok");
                let out = s.output(&c).unwrap();
                assert!(out.ends_with("ok\n") && !out.contains("mine"), "{out:?}");
                // 不进历史的命令：不冒充上一条的文字。
                if j == 2 {
                    let c = s.run(" echo hidden");
                    assert_eq!((c.exit, c.text.as_str()), (Some(0), ""));
                }
            }
        }
    }
}

/// 终审找出来的几种：末尾的 `&` 与注释、`set -x`、只读的时间格式、给命令计时的 DEBUG trap、`set -e`。
#[test]
fn bash_survives_awkward_configs() {
    let background = "PROMPT_COMMAND='hooked=1 &'\n";
    let comment = "PROMPT_COMMAND='hooked=1 # note'\n";
    let trace = "set -x\n";
    let stamps = "readonly HISTTIMEFORMAT='%F '\n";
    let timer = "t0() { : ${began:=$SECONDS}; }\nt1() { took=$((SECONDS - began)); unset began; PS1=\"[last ${took}s] \"; }\n\
                 trap t0 DEBUG\nPROMPT_COMMAND=t1\n";
    let strict = "set -e\n";
    let allexport = "set -a\n";
    for (i, bash) in shells("bash").iter().enumerate() {
        let modern = has_ps0(bash);
        let all = [background, comment, trace, stamps, timer, strict, allexport];
        for (j, rc) in all.into_iter().enumerate() {
            let mut s = Shell::start(&format!("d{i}{j}"), bash, &[(".bashrc", rc)]);
            let cmd = "! true";
            let c = s.run(cmd);
            assert_eq!(c.exit, Some(1), "{rc}{}", s.screen());
            let expect = if modern && rc != stamps { cmd } else { "" };
            assert_eq!(c.text, expect, "{rc}");
            if rc == timer {
                std::thread::sleep(Duration::from_secs(2));
            }
            let c = s.run("echo out");
            assert_eq!(c.exit, Some(0), "{rc}{}", s.screen());
            let text = s.screen();
            assert!(
                !text.contains("syntax error") && !text.contains("readonly"),
                "{text}"
            );
            // `set -x` 时我们的 hook 别刷屏：两个提示符之间没有多少行。
            let rows: Vec<u16> = s.commands().iter().map(|c| c.0).collect();
            let gap = rows[rows.len() - 1] - rows[rows.len() - 2];
            assert!(gap < 20, "{gap} rows after {rc}{text}");
            if rc == timer {
                assert!(
                    !text.contains("[last 2s]") && !text.contains("[last 3s]"),
                    "{text}"
                );
            }
            if rc == allexport {
                s.run("env | grep -c 'echo out'");
                assert!(s.screen().contains("\n0\n"), "{}", s.screen());
            }
        }
    }
}

/// 粘进来的很长的命令：回车之后不能卡住。
#[test]
fn a_very_long_command_does_not_stall_the_shell() {
    for name in ["zsh", "bash"] {
        for (i, shell) in shells(name).iter().enumerate() {
            let mut s = Shell::start(&format!("l{name}{i}"), shell, &[]);
            std::fs::write(
                s.home.join("long.sh"),
                format!(": {}\necho done-$((1+1))\n", "ab ".repeat(30_000)),
            )
            .unwrap();
            // 从历史里执行：不必把几万个字敲进行编辑器。
            let long = "eval \"$(cat long.sh)\"";
            assert_eq!(s.run(long).exit, Some(0));
            if name == "bash" {
                s.run("history -s \"$(cat long.sh)\"");
                let at = Instant::now();
                assert_eq!(s.run("echo after").exit, Some(0));
                assert!(at.elapsed() < Duration::from_secs(5), "{:?}", at.elapsed());
            }
        }
    }
}

#[test]
fn zsh_recovers_when_the_hook_list_is_replaced() {
    let rc = "mine() { :; }\nprecmd_functions=(mine)\n";
    for zsh in shells("zsh") {
        let mut s = Shell::open("z3", &zsh, &[(".zshrc", rc)], true);
        s.until("a prompt", |s| !s.term.row_text(0).is_empty());
        s.io.write(b"true\r".to_vec());
        s.until("marks are back", |s| !s.commands().is_empty());
        assert_eq!(s.run("(exit 6)").exit, Some(6));
    }
}

/// 配置里关掉：一个标记都不发，shell 照常可用（严格模式也不报错）。
#[test]
fn it_can_be_turned_off() {
    for name in ["zsh", "bash"] {
        for (i, shell) in shells(name).iter().enumerate() {
            let files = [(".zshrc", "setopt nounset\n"), (".bashrc", "set -u\n")];
            let mut s = Shell::open(&format!("o{name}{i}"), shell, &files, false);
            s.until("a prompt", |s| !s.term.row_text(0).is_empty());
            s.io.write(b"echo result-$((40+2))\r".to_vec());
            s.until("the output", |s| s.screen().contains("\nresult-42"));
            assert!(s.commands().is_empty() && s.cwd.is_empty());
            let text = s.screen();
            assert!(
                !text.contains("unbound") && !text.contains("not set"),
                "{text}"
            );
        }
    }
}
