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
            "while [ $# -gt 1 ]; do case $1 in -o) shift 2 ;; -*) shift ;; *) shift; break ;; esac; done\nexec /bin/sh -c \"$*\"",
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
        std::fs::create_dir_all(&p.data_dir).unwrap();
        std::fs::write(
            p.data_dir.join("config.toml"),
            "[[remote]]\nname = \"dev\"\nssh = \"me@devbox\"\n",
        )
        .unwrap();
        Command::new(env!("CARGO_BIN_EXE_berth"))
            .args(["remote", "install", "dev", "--from"])
            .arg(from)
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
