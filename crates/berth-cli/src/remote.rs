//! `berth remote install`（远端自动安装规格）：把同版本的 Linux 远端包经 SSH 装到远端的
//! `~/.local/share/berth/bin/<版本>/`。连远端时优先用这份（`config::proxy_command`）。

use berth_i18n::tr;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use berth_client::config::{self, REMOTE_BIN_DIR, RemoteVia, VERSION};

use crate::commands::Fail;

/// 远端跑的安装脚本：`$1` 是版本，包从 stdin 来。不能有单引号与反斜杠（见 `config::remote_sh`）；
/// 每行都是完整的命令，发出去时用 `; ` 连成一行（csh 系的登录 shell 不认单引号里的换行）。
/// 临时目录在退出、断线、中断时都删掉；旧版本先挪开，新的放不进去时挪回来。
/// 变量后面紧跟中文时要加花括号：有的 sh 会把多字节字符当成变量名的一部分。
const INSTALL: &str = r#"v=$1
root="$HOME/LOCAL_BIN"
mkdir -p "$root" || exit 1
tmp=$(mktemp -d "$root/.install-XXXXXX") || exit 1
cleanup() { rm -rf "$tmp"; }
bail() { cleanup; exit 1; }
trap cleanup EXIT
trap bail HUP INT TERM
fail() { echo "$1" >&2; exit 1; }
tar -xzf - -C "$tmp" || fail "解不开远端包"
set -- "$tmp"/berth-*/berth
[ -x "$1" ] || fail "远端包里没有 berth"
new=$(dirname "$1")
got=$("$new/berth" --version 2>&1) || fail "远端包里的 berth 在这台机器上跑不起来：${got}"
[ "$got" = "berth $v" ] || fail "远端包的版本是 ${got}，要的是 berth ${v}"
if [ -e "$root/$v" ]; then mv "$root/$v" "$tmp/old" || fail "挪不开旧的 ${root}/${v}"; fi
if ! mv "$new" "$root/$v"; then [ -e "$tmp/old" ] && mv "$tmp/old" "$root/$v"; fail "放不进 ${root}/${v}"; fi
echo "BERTH-INSTALLED $root/$v""#;

/// 配置里叫 `name` 的远端的 ssh 目标。没有这个远端时 Ok(None)；`command` 配的远端报错（`what`：要做的事）。
pub fn ssh_target(name: &str, what: &str) -> Result<Option<String>, Fail> {
    let path = config::default_path().ok_or_else(|| Fail::new(tr!("找不到配置文件的位置")))?;
    let (cfg, _) = config::load(&path);
    let cfg = cfg.ok_or_else(|| Fail::new(tr!("读不了配置 {path}", path = path.display())))?;
    let Some(remote) = cfg.remotes.into_iter().find(|r| r.name == name) else {
        return Ok(None);
    };
    match remote.via {
        RemoteVia::Ssh(target) => Ok(Some(target)),
        RemoteVia::Command(_) => Err(Fail::new(tr!(
            "{name} 用的是 command，不知道怎么经它{what}：只支持 ssh 配的远端",
            name = name,
            what = what
        ))),
    }
}

/// 连配置里叫 `name` 的远端上的 daemon（ssh 或 command 都行；F5）。
pub fn connect(
    name: &str,
    kind: term_proto::msg::ClientKind,
) -> Result<berth_client::client::Client, Fail> {
    let path = config::default_path().ok_or_else(|| Fail::new(tr!("找不到配置文件的位置")))?;
    let cfg = config::load(&path)
        .0
        .ok_or_else(|| Fail::new(tr!("读不了配置 {path}", path = path.display())))?;
    let remote = cfg
        .remotes
        .into_iter()
        .find(|r| r.name == name)
        .ok_or_else(|| Fail::new(tr!("配置里没有叫 {name} 的远端（[[remote]]）", name = name)))?;
    let argv = remote.argv();
    let mut cmd = Command::new(&argv[0]);
    cmd.args(&argv[1..]);
    berth_client::client::Client::connect_command(
        cmd,
        kind,
        None,
        std::time::Duration::from_secs(20),
    )
    .map_err(|e| Fail::unreachable(e.to_string()))
}

fn require_ssh(name: &str, what: &str) -> Result<String, Fail> {
    ssh_target(name, what)?
        .ok_or_else(|| Fail::new(tr!("配置里没有叫 {name} 的远端（[[remote]]）", name = name)))
}

/// 跑一条 ssh（argv 来自 `config`），stdin、stdout、stderr 由调用方设。
pub fn ssh(argv: &[String]) -> Command {
    let mut c = Command::new(&argv[0]);
    c.args(&argv[1..]);
    c
}

/// `berth forward <name> <远端端口>[:<本机端口>]`：前台跑 `ssh -N -L`，Ctrl-C 结束。
pub fn forward(name: &str, spec: &str) -> Result<(), Fail> {
    let target = require_ssh(name, tr!("转发端口"))?;
    let port = |s: &str| {
        s.parse::<u16>()
            .ok()
            .filter(|p| *p != 0)
            .ok_or_else(|| Fail::new(tr!("端口要写成 1–65535 的数：{s}", s = s)))
    };
    let (remote, local) = match spec.split_once(':') {
        Some((r, l)) => (port(r)?, port(l)?),
        None => (port(spec)?, port(spec)?),
    };
    eprintln!(
        "{}",
        tr!(
            "把 {name} 上的 localhost:{remote} 转到本机 127.0.0.1:{local}（Ctrl-C 结束）",
            name = name,
            remote = remote,
            local = local
        )
    );
    let status = ssh(&config::forward_argv(&target, remote, local, None))
        .status()
        .map_err(|e| Fail::new(tr!("跑不了 ssh：{e}", e = e)))?;
    if status.success() {
        Ok(())
    } else {
        Err(Fail::new(tr!(
            "转发结束了（ssh {status}）",
            status = status
        )))
    }
}

pub fn install(name: &str, from: Option<PathBuf>) -> Result<(), Fail> {
    let target = &require_ssh(name, tr!("传文件"))?;

    let out = ssh(&config::ssh_argv(target, "uname -sm"))
        .stdin(Stdio::null())
        .output()
        .map_err(|e| Fail::new(tr!("跑不了 ssh：{e}", e = e)))?;
    if !out.status.success() {
        return Err(Fail::new(tr!(
            "连不上 {name}：{trim}",
            name = name,
            trim = String::from_utf8_lossy(&out.stderr).trim()
        )));
    }
    let arch = arch_of(&String::from_utf8_lossy(&out.stdout))?;

    let tarball = match from {
        Some(p) => p,
        None => bundled(arch)?,
    };
    let file = std::fs::read(&tarball).map_err(|e| {
        Fail::new(tr!(
            "读不了 {tarball}：{e}",
            tarball = tarball.display(),
            e = e
        ))
    })?;

    let script = INSTALL
        .replace("LOCAL_BIN", REMOTE_BIN_DIR)
        .replace('\n', "; ");
    let mut child = ssh(&config::ssh_argv(
        target,
        &config::remote_sh(&script, &[VERSION]),
    ))
    .stdin(Stdio::piped())
    .stdout(Stdio::piped())
    .stderr(Stdio::piped())
    .spawn()
    .map_err(|e| Fail::new(tr!("跑不了 ssh：{e}", e = e)))?;
    let mut stdin = child.stdin.take().expect("piped stdin");
    // 另起线程写：远端先报错退出时不卡在写上。
    let writer = std::thread::spawn(move || {
        let _ = stdin.write_all(&file);
    });
    let out = child
        .wait_with_output()
        .map_err(|e| Fail::new(tr!("ssh：{e}", e = e)))?;
    let _ = writer.join();
    if !out.status.success() {
        return Err(Fail::new(tr!(
            "装到 {name} 失败：{trim}",
            name = name,
            trim = String::from_utf8_lossy(&out.stderr).trim()
        )));
    }
    // 远端 shell 的启动文件可能先往输出里写了别的：只认脚本最后打的那行。
    let stdout = String::from_utf8_lossy(&out.stdout);
    let at = stdout
        .lines()
        .rev()
        .find_map(|l| l.strip_prefix("BERTH-INSTALLED "))
        .unwrap_or("");
    println!("{}", tr!("已装到 {name}:{at}", name = name, at = at));
    Ok(())
}

/// `uname -sm` 的输出对应的远端包架构。
fn arch_of(uname: &str) -> Result<&'static str, Fail> {
    // 远端 shell 的启动文件可能先往输出里写了别的：看最后一行。
    let last = uname
        .lines()
        .rev()
        .find(|l| !l.trim().is_empty())
        .unwrap_or("");
    match last.split_whitespace().collect::<Vec<_>>()[..] {
        ["Linux", "x86_64"] => Ok("x86_64"),
        ["Linux", "aarch64" | "arm64"] => Ok("aarch64"),
        _ => Err(Fail::new(tr!(
            "只支持 Linux（x86_64、aarch64）远端，这台是 {trim}",
            trim = uname.trim()
        ))),
    }
}

/// app 里带的远端包：`Berth.app/Contents/MacOS/berth` 旁边的 `../Resources/remote/`。
fn bundled(arch: &str) -> Result<PathBuf, Fail> {
    let name = format!("berth-{VERSION}-{arch}-linux.tar.gz");
    // 解开符号链接：README 让用户把 app 里的 berth 链到 ~/.local/bin。
    let exe = std::env::current_exe()
        .and_then(|e| e.canonicalize())
        .map_err(|e| Fail::new(tr!("找不到自己：{e}", e = e)))?;
    let dir = exe.parent().unwrap_or(Path::new("."));
    let path = dir.join("../Resources/remote").join(&name);
    if path.is_file() {
        return Ok(path);
    }
    Err(Fail::new(tr!(
        "这个 Berth 没带 {name}（开发构建）：用 --from 指定远端包",
        name = name
    )))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arch_follows_uname() {
        assert_eq!(arch_of("Linux x86_64\n").ok(), Some("x86_64"));
        assert_eq!(arch_of("Linux aarch64").ok(), Some("aarch64"));
        assert_eq!(arch_of("Linux arm64").ok(), Some("aarch64"));
        assert!(arch_of("Darwin arm64").is_err());
        assert!(arch_of("").is_err());
        assert_eq!(arch_of("welcome!\nLinux x86_64\n").ok(), Some("x86_64"));
    }

    #[test]
    fn the_install_script_survives_the_remote_shell() {
        assert!(!INSTALL.contains(['\'', '\\']));
    }
}
