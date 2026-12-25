//! 远端（S6e 计划 1）：经 `berth daemon proxy --stdio` 连 daemon（测试里不经 SSH，直接在本机跑 proxy）。

mod common;

use std::process::Command;
use std::time::{Duration, Instant};

use berthd::client::{Client, ClientError};
use common::*;
use term_proto::msg::ClientKind;

const T: Duration = Duration::from_secs(20);

/// 跑本机的 proxy、连到测试 daemon 的传输命令。
fn proxy(p: &berthd::paths::Paths) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_berth"));
    c.args(["daemon", "proxy", "--stdio"]).envs(envs(p));
    c
}

fn new_pane(p: &berthd::paths::Paths, argv: Vec<String>) -> String {
    let mut args = vec!["pane", "new", "--"];
    args.extend(argv.iter().map(String::as_str));
    ok(berth(p, &args)).trim().to_string()
}

fn wait_text(c: &mut Client, pane: &str, needle: &str) {
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        let text = c.capture(pane, 0).unwrap();
        if text.contains(needle) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "{needle:?} never appeared:\n{text}"
        );
        std::thread::sleep(Duration::from_millis(100));
    }
}

#[test]
fn a_proxied_connection_works_and_catches_up_after_a_drop() {
    let d = start_daemon("rp");
    let id = new_pane(
        &d.paths,
        sh(&format!("echo hello-remote && {}", sleep_cmd(60))),
    );
    let mut c = Client::connect_command(proxy(&d.paths), ClientKind::App, None, T).unwrap();
    assert!(c.snapshot().panes.iter().any(|p| p.id == id));
    wait_text(&mut c, &id, "hello-remote");
    let pid = c.transport_pid().expect("proxy pid");
    let before = c.snapshot().clone();
    // 断线：proxy 没了（SSH 断开时它也跟着退出）。
    kill(pid);
    let deadline = Instant::now() + Duration::from_secs(10);
    while !matches!(
        c.wait(Duration::from_millis(200), |_| false),
        Err(ClientError::Closed | ClientError::Frame(_))
    ) {
        assert!(Instant::now() < deadline, "drop not noticed");
    }
    drop(c);
    // 期间又多了一个 pane：重连后追平，原来的 pane 还在跑。
    let second = new_pane(&d.paths, sh(&sleep_cmd(60)));
    let mut c = Client::connect_command(proxy(&d.paths), ClientKind::App, Some(before), T).unwrap();
    let ids: Vec<&str> = c.snapshot().panes.iter().map(|p| p.id.as_str()).collect();
    assert!(
        ids.contains(&id.as_str()) && ids.contains(&second.as_str()),
        "{ids:?}"
    );
    assert!(c.snapshot().panes.iter().all(|p| p.alive));
    wait_text(&mut c, &id, "hello-remote");
}

#[test]
fn a_failing_transport_says_why() {
    // 像 ssh 认证失败那样：什么都不传，在 stderr 上说一句就退出。
    let mut cmd = if cfg!(windows) {
        let mut c = Command::new("cmd");
        c.args(["/c", "echo Permission denied (publickey). 1>&2 & exit 255"]);
        c
    } else {
        let mut c = Command::new("/bin/sh");
        c.args(["-c", "echo 'Permission denied (publickey).' >&2; exit 255"]);
        c
    };
    cmd.env("X", "1");
    match Client::connect_command(cmd, ClientKind::App, None, T) {
        Err(ClientError::Transport(said)) => assert!(said.contains("Permission denied"), "{said}"),
        Err(e) => panic!("{e:?}"),
        Ok(_) => panic!("connected"),
    }
}

#[cfg(unix)]
fn sh_cmd(script: &str) -> Command {
    let mut c = Command::new("/bin/sh");
    c.args(["-c", script]);
    c
}

/// 终审：传输命令卡住（等输入、网络不通）时不一直等，超时后它被结束。
#[cfg(unix)]
#[test]
fn a_stuck_transport_times_out() {
    let start = Instant::now();
    let r = Client::connect_command(
        sh_cmd("sleep 30"),
        ClientKind::App,
        None,
        Duration::from_secs(1),
    );
    assert!(matches!(r, Err(ClientError::Timeout)), "{:?}", r.err());
    assert!(start.elapsed() < Duration::from_secs(10));
}

/// 终审：关了 stdout 之后才说话的也认得出来；远端 shell 先往输出里写了东西的，说明白、不当作「断了」。
#[cfg(unix)]
#[test]
fn late_words_and_stdout_noise_are_explained() {
    let late = sh_cmd("exec 1>&-; sleep 0.5; echo 'Permission denied' >&2; exit 255");
    match Client::connect_command(late, ClientKind::App, None, T) {
        Err(ClientError::Transport(s)) => assert!(s.contains("Permission denied"), "{s}"),
        other => panic!("{:?}", other.err()),
    }
    let noise = sh_cmd("echo hello from bashrc; exec cat");
    match Client::connect_command(noise, ClientKind::App, None, Duration::from_secs(3)) {
        Err(ClientError::Transport(s)) => assert!(s.contains("启动文件"), "{s}"),
        other => panic!("{:?}", other.err()),
    }
}

fn kill(pid: u32) {
    let status = if cfg!(windows) {
        Command::new("taskkill")
            .args(["/F", "/PID", &pid.to_string()])
            .status()
    } else {
        Command::new("kill").args(["-9", &pid.to_string()]).status()
    };
    assert!(status.unwrap().success());
}

/// `berth remote install` 的测试台（远端自动安装规格第 4 节）：PATH 最前面放一个假 ssh，
/// 它跳过选项与主机名，把远端命令交给本机的 /bin/sh 在临时 HOME 下跑；假 uname 冒充 Linux。不碰真的 ssh。
#[cfg(unix)]
struct FakeRemote {
    root: std::path::PathBuf,
    home: std::path::PathBuf,
    path: String,
}

#[cfg(unix)]
impl FakeRemote {
    fn new(tag: &str, uname: &str) -> FakeRemote {
        use std::os::unix::fs::PermissionsExt;
        let root = std::env::temp_dir().join(format!("berth-fr-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let bin = root.join("bin");
        let home = root.join("home");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::create_dir_all(&home).unwrap();
        let script = |name: &str, body: &str| {
            let f = bin.join(name);
            std::fs::write(&f, format!("#!/bin/sh\n{body}\n")).unwrap();
            std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o755)).unwrap();
        };
        script(
            "ssh",
            // `-N`（berth forward）：只记下参数。
            "case \" $* \" in *\" -N \"*) printf '%s\\n' \"$@\" > \"$HOME/ssh-args\"; exit 0 ;; esac\nwhile [ $# -gt 1 ]; do case $1 in -o|-L) shift 2 ;; -*) shift ;; *) shift; break ;; esac; done\nexec /bin/sh -c \"$*\"",
        );
        script("uname", &format!("echo {uname}"));
        // PATH 里没有 berth：连上了就说明用的是装好的那份。
        let path = format!("{}:/usr/bin:/bin", bin.display());
        FakeRemote { root, home, path }
    }

    /// 一个远端包：`berth-<版本>-x86_64-linux/` 下三个可执行文件（这里就是本机构建的）。
    fn tarball(&self, berth: &std::path::Path) -> std::path::PathBuf {
        let name = format!("berth-{}-x86_64-linux", berth_client::config::VERSION);
        let dir = self.root.join("pkg").join(&name);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::copy(berth, dir.join("berth")).unwrap();
        std::fs::copy(berthd_exe(), dir.join("berthd")).unwrap();
        std::fs::copy(holder_exe(), dir.join("berth-pty")).unwrap();
        let out = self.root.join(format!("{name}.tar.gz"));
        let ok = Command::new("tar")
            .arg("-czf")
            .arg(&out)
            .arg("-C")
            .arg(self.root.join("pkg"))
            .arg(&name)
            .status()
            .unwrap()
            .success();
        assert!(ok);
        out
    }

    fn install(&self, p: &berthd::paths::Paths, from: &std::path::Path) -> std::process::Output {
        self.berth(
            p,
            &["remote", "install", "dev", "--from", from.to_str().unwrap()],
        )
    }

    /// 带着「dev = 这台假远端」的配置跑 berth。
    fn berth(&self, p: &berthd::paths::Paths, args: &[&str]) -> std::process::Output {
        std::fs::create_dir_all(&p.data_dir).unwrap();
        std::fs::write(
            p.data_dir.join("config.toml"),
            "[[remote]]\nname = \"dev\"\nssh = \"me@devbox\"\n",
        )
        .unwrap();
        Command::new(env!("CARGO_BIN_EXE_berth"))
            .args(args)
            .envs(envs(p))
            .env("HOME", &self.home)
            .env("PATH", &self.path)
            .output()
            .unwrap()
    }

    fn installed(&self) -> std::path::PathBuf {
        self.home
            .join(berth_client::config::REMOTE_BIN_DIR)
            .join(berth_client::config::VERSION)
    }

    /// 安装目录里除了装好的版本没有别的（失败时临时目录删干净了）。
    fn leftovers(&self) -> Vec<String> {
        let dir = self.home.join(berth_client::config::REMOTE_BIN_DIR);
        std::fs::read_dir(dir)
            .map(|d| {
                d.map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
                    .filter(|n| n != berth_client::config::VERSION)
                    .collect()
            })
            .unwrap_or_default()
    }
}

#[cfg(unix)]
impl Drop for FakeRemote {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

#[cfg(unix)]
#[test]
fn remote_install_puts_the_same_version_where_connecting_finds_it() {
    let d = start_daemon("ri");
    let id = new_pane(
        &d.paths,
        sh(&format!("echo hello-installed && {}", sleep_cmd(60))),
    );
    let r = FakeRemote::new("ok", "Linux x86_64");
    let out = r.install(
        &d.paths,
        &r.tarball(std::path::Path::new(env!("CARGO_BIN_EXE_berth"))),
    );
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(r.installed().join("berth").is_file());
    assert!(r.leftovers().is_empty(), "{:?}", r.leftovers());
    // 再装一遍覆盖旧的。
    let out = r.install(
        &d.paths,
        &r.tarball(std::path::Path::new(env!("CARGO_BIN_EXE_berth"))),
    );
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );

    // 连接时用的就是装好的那份（PATH 里没有 berth）。
    let argv = berth_client::config::ssh_argv(
        "me@devbox",
        &berth_client::config::proxy_command(berth_client::config::VERSION),
    );
    let mut cmd = Command::new(&argv[0]);
    cmd.args(&argv[1..])
        .envs(envs(&d.paths))
        .env("HOME", &r.home)
        .env("PATH", &r.path);
    let mut c = Client::connect_command(cmd, ClientKind::App, None, T).unwrap();
    wait_text(&mut c, &id, "hello-installed");
}

#[cfg(unix)]
#[test]
fn remote_install_refuses_a_wrong_version_and_a_non_linux_host() {
    use std::os::unix::fs::PermissionsExt;
    let p = paths("rw");
    let r = FakeRemote::new("wrong", "Linux aarch64");
    let fake = r.root.join("old-berth");
    std::fs::write(&fake, "#!/bin/sh\necho berth 0.0.0-old\n").unwrap();
    std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
    let out = r.install(&p, &r.tarball(&fake));
    assert!(!out.status.success());
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(said.contains("0.0.0-old"), "{said}");
    assert!(!r.installed().exists());
    assert!(r.leftovers().is_empty(), "{:?}", r.leftovers());

    let mac = FakeRemote::new("mac", "Darwin arm64");
    let out = mac.install(&p, &mac.tarball(&fake));
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("只支持 Linux"));
    let _ = std::fs::remove_dir_all(p.run_dir.parent().unwrap());
}

#[cfg(unix)]
fn ok_out(o: std::process::Output) {
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
}

#[cfg(unix)]
fn read(p: &std::path::Path) -> String {
    std::fs::read_to_string(p).unwrap_or_else(|e| panic!("{}: {e}", p.display()))
}

/// 目录里有没有 `.berth-cp-*` 残留。
#[cfg(unix)]
fn staging_left(dir: &std::path::Path) -> Vec<String> {
    std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|n| n.starts_with(".berth-cp-"))
        .collect()
}

#[cfg(unix)]
#[test]
fn cp_uploads_files_and_directories() {
    let p = paths("cu");
    let r = FakeRemote::new("cu", "Linux x86_64");
    let local = r.root.join("local");
    let odd = "a b'c\"$d.txt";
    std::fs::create_dir_all(local.join("dir/sub")).unwrap();
    std::fs::write(local.join(odd), "odd").unwrap();
    std::fs::write(local.join("dir/sub/f"), "nested").unwrap();
    std::fs::write(local.join("two"), "2").unwrap();
    let l = |n: &str| local.join(n).to_str().unwrap().to_string();

    // 文件改名放到远端；路径里有空格、引号、$。
    ok_out(r.berth(&p, &["cp", &l(odd), &format!("dev:~/{odd} copy")]));
    assert_eq!(read(&r.home.join(format!("{odd} copy"))), "odd");
    // 覆盖已有文件。
    std::fs::write(local.join(odd), "odd2").unwrap();
    ok_out(r.berth(&p, &["cp", &l(odd), &format!("dev:{odd} copy")]));
    assert_eq!(read(&r.home.join(format!("{odd} copy"))), "odd2");
    // 多个源放进远端已有的目录（`dev:` = 远端 HOME）。
    ok_out(r.berth(&p, &["cp", &l("dir"), &l("two"), "dev:"]));
    assert_eq!(read(&r.home.join("dir/sub/f")), "nested");
    assert_eq!(read(&r.home.join("two")), "2");
    // 目录整个替换，不合并。
    std::fs::write(r.home.join("dir/stale"), "x").unwrap();
    ok_out(r.berth(&p, &["cp", &l("dir"), "dev:~"]));
    assert!(!r.home.join("dir/stale").exists());
    assert_eq!(read(&r.home.join("dir/sub/f")), "nested");
    assert!(
        staging_left(&r.home).is_empty(),
        "{:?}",
        staging_left(&r.home)
    );

    // 失败：远端没有目标目录；多个源但目标不是目录；两边都是远端；两边都是本机。
    let o = r.berth(&p, &["cp", &l("two"), "dev:nope/x"]);
    assert!(
        String::from_utf8_lossy(&o.stderr).contains("远端没有目录"),
        "{o:?}"
    );
    let o = r.berth(&p, &["cp", &l("two"), &l("dir"), "dev:newname"]);
    assert!(
        String::from_utf8_lossy(&o.stderr).contains("目标要是远端已有的目录"),
        "{o:?}"
    );
    let o = r.berth(&p, &["cp", "dev:two", "dev:three"]);
    assert!(
        String::from_utf8_lossy(&o.stderr).contains("两边都是远端"),
        "{o:?}"
    );
    let o = r.berth(&p, &["cp", &l("two"), &l("three")]);
    assert!(
        String::from_utf8_lossy(&o.stderr).contains("要有一边是远端"),
        "{o:?}"
    );
    assert!(staging_left(&r.home).is_empty());
    let _ = std::fs::remove_dir_all(p.run_dir.parent().unwrap());
}

#[cfg(unix)]
#[test]
fn cp_downloads_files_and_directories() {
    let p = paths("cd");
    let r = FakeRemote::new("cd", "Linux x86_64");
    let local = r.root.join("local");
    std::fs::create_dir_all(&local).unwrap();
    std::fs::create_dir_all(r.home.join("logs/old")).unwrap();
    std::fs::write(r.home.join("logs/old/a.log"), "a").unwrap();
    std::fs::write(r.home.join("-tricky name"), "t").unwrap();
    let l = |n: &str| local.join(n).to_str().unwrap().to_string();

    ok_out(r.berth(&p, &["cp", "dev:-tricky name", &l("renamed")]));
    assert_eq!(read(&local.join("renamed")), "t");
    ok_out(r.berth(&p, &["cp", "dev:~/logs", "dev:-tricky name", &l("")]));
    assert_eq!(read(&local.join("logs/old/a.log")), "a");
    assert_eq!(read(&local.join("-tricky name")), "t");
    // 目录整个替换。
    std::fs::write(local.join("logs/stale"), "x").unwrap();
    ok_out(r.berth(&p, &["cp", "dev:logs", &l("")]));
    assert!(!local.join("logs/stale").exists());

    let o = r.berth(&p, &["cp", "dev:missing", &l("")]);
    assert!(
        String::from_utf8_lossy(&o.stderr).contains("远端没有"),
        "{o:?}"
    );
    assert!(
        staging_left(&local).is_empty(),
        "{:?}",
        staging_left(&local)
    );
    let _ = std::fs::remove_dir_all(p.run_dir.parent().unwrap());
}

#[cfg(unix)]
#[test]
fn forward_runs_ssh_with_a_local_only_tunnel() {
    let p = paths("fw");
    let r = FakeRemote::new("fw", "Linux x86_64");
    ok_out(r.berth(&p, &["forward", "dev", "3000:8080"]));
    let args = read(&r.home.join("ssh-args"));
    let args: Vec<&str> = args.lines().collect();
    let l = args.iter().position(|a| *a == "-L").expect("-L");
    assert_eq!(args[l + 1], "127.0.0.1:8080:localhost:3000");
    assert!(args.contains(&"ExitOnForwardFailure=yes"));
    assert_eq!(args[args.len() - 2..], ["-N", "me@devbox"]);
    let o = r.berth(&p, &["forward", "dev", "0"]);
    assert!(!o.status.success());
    let _ = std::fs::remove_dir_all(p.run_dir.parent().unwrap());
}

/// 终审：会丢数据的几种情况都不动目标。
#[cfg(unix)]
#[test]
fn cp_never_loses_the_target() {
    use std::os::unix::fs::PermissionsExt;
    let p = paths("cl");
    let r = FakeRemote::new("cl", "Linux x86_64");
    let local = r.root.join("local");
    std::fs::create_dir_all(local.join("proj")).unwrap();
    std::fs::write(local.join("proj/a"), "a2").unwrap();
    std::fs::write(local.join("proj/b"), "b2").unwrap();
    std::fs::create_dir_all(r.home.join("proj")).unwrap();
    std::fs::write(r.home.join("proj/a"), "a").unwrap();
    std::fs::write(r.home.join("proj/b"), "b").unwrap();
    let l = |n: &str| local.join(n).to_str().unwrap().to_string();

    // 本机有文件读不了：打包失败，远端的目录原样不动。
    let b = local.join("proj/b");
    std::fs::set_permissions(&b, std::fs::Permissions::from_mode(0o000)).unwrap();
    let o = r.berth(&p, &["cp", &l("proj"), "dev:"]);
    std::fs::set_permissions(&b, std::fs::Permissions::from_mode(0o644)).unwrap();
    assert!(!o.status.success());
    assert_eq!(read(&r.home.join("proj/b")), "b");

    // 文件不替换目录，目录也不替换文件：两个方向都不动。
    std::fs::write(local.join("notes"), "file").unwrap();
    std::fs::create_dir_all(r.home.join("notes")).unwrap();
    std::fs::write(r.home.join("notes/keep"), "k").unwrap();
    let o = r.berth(&p, &["cp", &l("notes"), "dev:"]);
    assert!(
        String::from_utf8_lossy(&o.stderr).contains("是目录"),
        "{o:?}"
    );
    assert_eq!(read(&r.home.join("notes/keep")), "k");
    let o = r.berth(&p, &["cp", "dev:notes", &l("")]);
    assert!(
        String::from_utf8_lossy(&o.stderr).contains("不能用目录替换"),
        "{o:?}"
    );
    assert_eq!(read(&local.join("notes")), "file");

    // 两个源同名、远端路径写成 . 或 ..：拒绝。
    std::fs::create_dir_all(local.join("x")).unwrap();
    std::fs::write(local.join("x/proj"), "dup").unwrap();
    let o = r.berth(&p, &["cp", &l("proj"), &l("x/proj"), "dev:"]);
    assert!(String::from_utf8_lossy(&o.stderr).contains("都叫"), "{o:?}");
    let o = r.berth(&p, &["cp", "dev:proj/..", &l("")]);
    assert!(!o.status.success());

    assert!(
        staging_left(&r.home).is_empty(),
        "{:?}",
        staging_left(&r.home)
    );
    assert!(
        staging_left(&local).is_empty(),
        "{:?}",
        staging_left(&local)
    );
    let _ = std::fs::remove_dir_all(p.run_dir.parent().unwrap());
}

#[cfg(unix)]
#[test]
fn cp_handles_dotfiles_both_ways() {
    let p = paths("cdot");
    let r = FakeRemote::new("cdot", "Linux x86_64");
    let local = r.root.join("local");
    std::fs::create_dir_all(&local).unwrap();
    std::fs::write(local.join(".env"), "e").unwrap();
    std::fs::write(local.join("..odd"), "o").unwrap();
    let l = |n: &str| local.join(n).to_str().unwrap().to_string();
    ok_out(r.berth(&p, &["cp", &l(".env"), &l("..odd"), "dev:"]));
    assert_eq!(read(&r.home.join(".env")), "e");
    assert_eq!(read(&r.home.join("..odd")), "o");
    std::fs::remove_file(local.join(".env")).unwrap();
    ok_out(r.berth(&p, &["cp", "dev:.env", &l("")]));
    assert_eq!(read(&local.join(".env")), "e");
    let _ = std::fs::remove_dir_all(p.run_dir.parent().unwrap());
}

/// 侧栏在后台看着别的机器（ADE F5）：`--no-start` 时那边 daemon 没在跑就报错退出，不替它启动。
#[test]
fn a_watching_proxy_does_not_start_the_daemon() {
    let p = paths("rnostart");
    let o = proxy(&p)
        .arg("--no-start")
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap();
    assert!(!o.status.success(), "{o:?}");
    assert!(
        Client::connect(&p, ClientKind::Cli).is_err(),
        "daemon was started"
    );
}
