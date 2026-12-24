//! `berth cp`（远端复制与转发规格 3.2）：本机与 `ssh` 配的远端之间复制文件与目录。
//! 数据是 tar 流；远端路径从 stdin 的头几行传过去，不经过命令行（不用转义，也就没有注入）。
//! 两边都先解开到目标旁边的临时目录，再逐个改名到位：中途断了不留半个文件。

use berth_i18n::tr;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use berth_client::config;

use crate::commands::Fail;
use crate::remote::{ssh, ssh_target};

/// 远端收：`$1` 是源的个数，stdin 第一行是目标路径，后面是 tar 流。规则见 `remote::INSTALL`：
/// 没有单引号与反斜杠，每行是完整的命令（发出去时连成一行），变量后面紧跟中文时加花括号。
const UPLOAD: &str = r#"n=$1
fail() { echo "$1" >&2; exit 1; }
IFS= read -r dest || fail "没收到目标路径"
case $dest in "~") dest=$HOME ;; "~/"*) dest="$HOME/${dest#??}" ;; /*) ;; *) dest="$HOME/$dest" ;; esac
case $dest in */) [ -d "$dest" ] || fail "远端没有目录 ${dest}" ;; esac
if [ -d "$dest" ]; then dir=$dest; name=; else dir=$(dirname "$dest"); name=$(basename "$dest"); fi
[ -d "$dir" ] || fail "远端没有目录 ${dir}"
[ -z "$name" ] || [ "$n" = 1 ] || fail "复制多个时目标要是远端已有的目录：${dest}"
tmp=$(mktemp -d "$dir/.berth-cp-XXXXXX") || fail "在 ${dir} 里建不了临时目录"
cleanup() { rm -rf "$tmp"; }
bail() { cleanup; exit 1; }
trap cleanup EXIT
trap bail HUP INT TERM PIPE
mkdir "$tmp/new" "$tmp/old" || fail "建不了临时目录"
tar -xozf - -C "$tmp/new" || fail "解不开传过来的内容"
for f in "$tmp/new"/* "$tmp/new"/.[!.]* "$tmp/new"/..?*; do if [ -e "$f" ] || [ -L "$f" ]; then t="$dir/${name:-$(basename "$f")}"; if [ -d "$t" ] && [ ! -L "$t" ]; then [ -d "$f" ] && [ ! -L "$f" ] || fail "远端的 ${t} 是目录，不能用文件替换"; elif [ -e "$t" ] || [ -L "$t" ]; then [ -d "$f" ] && [ ! -L "$f" ] && fail "远端的 ${t} 不是目录，不能用目录替换"; fi; fi; done
i=0
for f in "$tmp/new"/* "$tmp/new"/.[!.]* "$tmp/new"/..?*; do if [ -e "$f" ] || [ -L "$f" ]; then i=$((i+1)); t="$dir/${name:-$(basename "$f")}"; if [ -e "$t" ] || [ -L "$t" ]; then mv "$t" "$tmp/old/$i" || fail "挪不开 ${t}"; fi; if ! mv "$f" "$t"; then if [ -e "$tmp/old/$i" ] || [ -L "$tmp/old/$i" ]; then mv "$tmp/old/$i" "$t"; fi; fail "放不进 ${t}"; fi; fi; done"#;

/// 远端发：stdin 每行一个源路径，空行结束；stdout 是 tar 流。
// shortcut: 多个源时给 tar 多组 `-C`，busybox 的 tar 只认一组（Alpine 远端一次只能下载一个源）；有人用 Alpine 再改成逐个打包。
const DOWNLOAD: &str = r#"fail() { echo "$1" >&2; exit 1; }
set --
while IFS= read -r p; do [ -n "$p" ] || break; case $p in "~") p=$HOME ;; "~/"*) p="$HOME/${p#??}" ;; /*) ;; *) p="$HOME/$p" ;; esac; [ -e "$p" ] || [ -L "$p" ] || fail "远端没有 ${p}"; set -- "$@" -C "$(dirname "$p")" "./$(basename "$p")"; done
[ $# -gt 0 ] || fail "没有要复制的"
tar -czf - "$@""#;

/// 一个参数：远端的（远端名、ssh 目标、路径）或本机路径。
enum Arg {
    Remote {
        name: String,
        target: String,
        path: String,
    },
    Local(PathBuf),
}

fn classify(arg: &str) -> Result<Arg, Fail> {
    if let Some((name, path)) = arg.split_once(':')
        && !name.is_empty()
        && !name.contains(['/', '\\'])
        && let Some(target) = ssh_target(name, tr!("复制文件"))?
    {
        if path.contains(['\n', '\r']) {
            return Err(Fail::new(tr!("路径里不能有换行")));
        }
        let path = if path.is_empty() { "~" } else { path };
        return Ok(Arg::Remote {
            name: name.to_string(),
            target,
            path: path.to_string(),
        });
    }
    Ok(Arg::Local(PathBuf::from(arg)))
}

pub fn run(args: &[String]) -> Result<(), Fail> {
    let [sources @ .., dest] = args else {
        return Err(Fail::new(tr!("用法：berth cp <源>… <目标>")));
    };
    if sources.is_empty() {
        return Err(Fail::new(tr!("用法：berth cp <源>… <目标>")));
    }
    let sources = sources
        .iter()
        .map(|a| classify(a))
        .collect::<Result<Vec<_>, _>>()?;
    match classify(dest)? {
        Arg::Remote { target, path, .. } => {
            let local = sources
                .into_iter()
                .map(|s| match s {
                    Arg::Local(p) => Ok(p),
                    Arg::Remote { .. } => Err(Fail::new(tr!("两边都是远端：一边要是本机路径"))),
                })
                .collect::<Result<Vec<_>, _>>()?;
            upload(&target, &local, &path)
        }
        Arg::Local(dest) => {
            let mut target = None;
            let mut paths = Vec::new();
            for s in sources {
                match s {
                    Arg::Remote {
                        name,
                        target: t,
                        path,
                    } => {
                        if target.as_ref().is_some_and(|(n, _)| n != &name) {
                            return Err(Fail::new(tr!("源要在同一台远端上")));
                        }
                        target = Some((name, t));
                        paths.push(path);
                    }
                    Arg::Local(_) => {
                        return Err(Fail::new(tr!(
                            "要有一边是远端（<远端名>:<路径>，远端名在配置的 [[remote]] 里）"
                        )));
                    }
                }
            }
            let (_, target) = target.expect("at least one source");
            download(&target, &paths, &dest)
        }
    }
}

fn spawn_error(what: &str) -> impl FnOnce(io::Error) -> Fail + '_ {
    move |e| Fail::new(tr!("跑不了 {what}：{e}", what = what, e = e))
}

fn script(s: &str) -> String {
    s.replace('\n', "; ")
}

fn upload(target: &str, sources: &[PathBuf], dest: &str) -> Result<(), Fail> {
    // 先在本机打包成文件、确认 tar 成功了再发：边打包边发时，tar 报错（有文件读不了）之前远端已经把旧的换掉了。
    let staging = Staging::new(&std::env::temp_dir())?;
    #[cfg(unix)]
    let _interrupts = Interrupts::defer();
    let packed = staging.0.join("upload.tar.gz");
    let mut tar = Command::new("tar");
    // macOS 的 tar 不带 `._*` 的附加属性文件与扩展属性（远端的 GNU tar 认不得，会报警告）。
    tar.env("COPYFILE_DISABLE", "1");
    if cfg!(target_os = "macos") {
        tar.args(["--no-mac-metadata", "--no-xattrs"]);
    }
    tar.arg("-czf").arg(&packed);
    let mut names = std::collections::HashSet::new();
    for s in sources {
        std::fs::symlink_metadata(s)
            .map_err(|e| Fail::new(tr!("{s}：{e}", s = s.display(), e = e)))?;
        let abs = std::path::absolute(s)
            .map_err(|e| Fail::new(tr!("{s}：{e}", s = s.display(), e = e)))?;
        let (Some(parent), Some(name)) = (abs.parent(), abs.file_name()) else {
            return Err(Fail::new(tr!("不能复制 {s}", s = s.display())));
        };
        if !names.insert(name.to_os_string()) {
            return Err(Fail::new(tr!(
                "有两个源都叫 {to_string_lossy}：放到一起会互相覆盖",
                to_string_lossy = name.to_string_lossy()
            )));
        }
        tar.arg("-C").arg(parent).arg(Path::new(".").join(name));
    }
    if !tar.status().map_err(spawn_error("tar"))?.success() {
        return Err(Fail::new(tr!(
            "本机打包失败（见上面 tar 的输出），远端没动"
        )));
    }
    let mut packed = std::fs::File::open(&packed)
        .map_err(|e| Fail::new(tr!("{packed}：{e}", packed = packed.display(), e = e)))?;
    let n = sources.len().to_string();
    let mut child = ssh(&config::ssh_argv(
        target,
        &config::remote_sh(&script(UPLOAD), &[&n]),
    ))
    .stdin(Stdio::piped())
    .stderr(Stdio::piped())
    .spawn()
    .map_err(spawn_error("ssh"))?;
    let mut stdin = child.stdin.take().expect("piped stdin");
    let header = format!("{dest}\n");
    let writer = std::thread::spawn(move || {
        stdin.write_all(header.as_bytes())?;
        io::copy(&mut packed, &mut stdin).map(drop)
    });
    let out = child
        .wait_with_output()
        .map_err(|e| Fail::new(tr!("ssh：{e}", e = e)))?;
    let _ = writer.join();
    if !out.status.success() {
        return Err(Fail::new(tr!(
            "复制失败：{trim}",
            trim = String::from_utf8_lossy(&out.stderr).trim()
        )));
    }
    Ok(())
}

/// 本机这一侧的临时目录：丢弃时删掉。Ctrl-C 时也删：复制期间 `berth` 自己不因 SIGINT 退出
/// （ssh 子进程照样收到、退出），走正常的出错路径，Drop 照常跑。万一还是留下了（被 kill -9），下次复制时清掉一天以前的。
struct Staging(PathBuf);

/// 删掉 `dir` 下一天以前的 `.berth-cp-*`（上次被打断留下的）。
fn sweep(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let day = std::time::Duration::from_secs(86_400);
    for e in entries.flatten() {
        let old = e
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.elapsed().ok())
            .is_some_and(|age| age > day);
        if old && e.file_name().to_string_lossy().starts_with(".berth-cp-") {
            let _ = std::fs::remove_dir_all(e.path());
        }
    }
}

/// 复制期间：Ctrl-C、终止信号不直接杀掉 `berth`（记下来），让清理照常做完；之后照常退出。
#[cfg(unix)]
struct Interrupts;

#[cfg(unix)]
static INTERRUPTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

#[cfg(unix)]
impl Interrupts {
    fn defer() -> Interrupts {
        extern "C" fn on_signal(_: libc::c_int) {
            INTERRUPTED.store(true, std::sync::atomic::Ordering::Relaxed);
        }
        for sig in [libc::SIGINT, libc::SIGTERM, libc::SIGHUP] {
            // SAFETY: sigaction 清零后填写；处理函数只写一个原子变量（async-signal-safe）。
            unsafe {
                let mut action: libc::sigaction = std::mem::zeroed();
                action.sa_sigaction = on_signal as *const () as libc::sighandler_t;
                action.sa_flags = libc::SA_RESTART;
                libc::sigemptyset(&mut action.sa_mask);
                libc::sigaction(sig, &action, std::ptr::null_mut());
            }
        }
        Interrupts
    }

    fn hit() -> bool {
        INTERRUPTED.load(std::sync::atomic::Ordering::Relaxed)
    }
}

impl Staging {
    /// 在 `dir` 下建一个新的 `.berth-cp-<pid>-<随机>`（不复用上次崩溃留下的）。
    fn new(dir: &Path) -> Result<Staging, Fail> {
        sweep(dir);
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.subsec_nanos());
        let path = dir.join(format!(".berth-cp-{}-{nanos:x}", std::process::id()));
        std::fs::create_dir(&path)
            .map_err(|e| Fail::new(tr!("{path}：{e}", path = path.display(), e = e)))?;
        Ok(Staging(path))
    }
}

impl Drop for Staging {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn download(target: &str, paths: &[String], dest: &Path) -> Result<(), Fail> {
    let dest = std::path::absolute(dest)
        .map_err(|e| Fail::new(tr!("{dest}：{e}", dest = dest.display(), e = e)))?;
    let (dir, rename) = if dest.is_dir() {
        (dest.clone(), None)
    } else {
        match (dest.parent(), dest.file_name()) {
            (Some(p), Some(n)) if p.is_dir() => (p.to_path_buf(), Some(n.to_os_string())),
            _ => return Err(Fail::new(tr!("没有目录 {dest}", dest = dest.display()))),
        }
    };
    if rename.is_some() && paths.len() > 1 {
        return Err(Fail::new(tr!(
            "复制多个时目标要是已有的目录：{dest}",
            dest = dest.display()
        )));
    }
    let mut names = std::collections::HashSet::new();
    for p in paths {
        let name = p.trim_end_matches('/').rsplit('/').next().unwrap_or("");
        if name.is_empty() || name == "." || name == ".." {
            return Err(Fail::new(tr!(
                "不能复制远端的 {p}：写出要复制的文件或目录名",
                p = p
            )));
        }
        if !names.insert(name) {
            return Err(Fail::new(tr!(
                "有两个源都叫 {name}：放到一起会互相覆盖",
                name = name
            )));
        }
    }
    let staging = Staging::new(&dir)?;
    // Ctrl-C：ssh、tar 照样被打断退出，`berth` 自己走完下面的出错路径，临时目录照常删掉。
    #[cfg(unix)]
    let _interrupts = Interrupts::defer();
    let (new, old) = (staging.0.join("new"), staging.0.join("old"));
    std::fs::create_dir(&new)
        .and_then(|()| std::fs::create_dir(&old))
        .map_err(|e| Fail::new(tr!("{v}：{e}", v = staging.0.display(), e = e)))?;

    let mut child = ssh(&config::ssh_argv(
        target,
        &config::remote_sh(&script(DOWNLOAD), &[]),
    ))
    .stdin(Stdio::piped())
    .stdout(Stdio::piped())
    .stderr(Stdio::piped())
    .spawn()
    .map_err(spawn_error("ssh"))?;
    let mut list = String::new();
    for p in paths {
        list.push_str(p);
        list.push('\n');
    }
    list.push('\n');
    let mut stdin = child.stdin.take().expect("piped stdin");
    let writer = std::thread::spawn(move || stdin.write_all(list.as_bytes()));
    // 边解包边收 stderr：远端的警告多过管道缓冲时，不收会两边互相等着。
    let mut stderr = child.stderr.take().expect("piped stderr");
    let said = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = io::Read::read_to_end(&mut stderr, &mut buf);
        buf
    });
    let unpacked = Command::new("tar")
        .arg("-xozf")
        .arg("-")
        .arg("-C")
        .arg(&new)
        .stdin(child.stdout.take().expect("piped stdout"))
        .status()
        .map_err(spawn_error("tar"))?;
    let status = child
        .wait()
        .map_err(|e| Fail::new(tr!("ssh：{e}", e = e)))?;
    let _ = writer.join();
    let said = said.join().unwrap_or_default();
    #[cfg(unix)]
    if Interrupts::hit() {
        return Err(Fail::new(tr!("被打断了，没有复制")));
    }
    if !status.success() {
        return Err(Fail::new(tr!(
            "复制失败：{trim}",
            trim = String::from_utf8_lossy(&said).trim()
        )));
    }
    if !unpacked.success() {
        return Err(Fail::new(tr!("本机解包失败（见上面 tar 的输出）")));
    }
    let entries = std::fs::read_dir(&new)
        .and_then(|d| d.collect::<Result<Vec<_>, _>>())
        .map_err(|e| Fail::new(tr!("{new}：{e}", new = new.display(), e = e)))?;
    let target_of =
        |e: &std::fs::DirEntry| dir.join(rename.clone().unwrap_or_else(|| e.file_name()));
    // 先全部查一遍再动：文件与目录不互相替换（和 cp 一样），免得把整个目录换成一个文件。
    for e in &entries {
        let to = target_of(e);
        let (Ok(have), Ok(got)) = (std::fs::symlink_metadata(&to), e.file_type()) else {
            continue;
        };
        if have.is_dir() != got.is_dir() {
            return Err(Fail::new(tr!(
                "{to} 已经是{v}，不能用{v2}替换",
                to = to.display(),
                v = if have.is_dir() {
                    tr!("目录")
                } else {
                    tr!("文件")
                },
                v2 = if got.is_dir() {
                    tr!("目录")
                } else {
                    tr!("文件")
                }
            )));
        }
    }
    for (i, e) in entries.iter().enumerate() {
        let to = target_of(e);
        let aside = old.join(i.to_string());
        let had = std::fs::symlink_metadata(&to).is_ok();
        if had {
            std::fs::rename(&to, &aside).map_err(|err| {
                Fail::new(tr!("挪不开 {to}：{err}", to = to.display(), err = err))
            })?;
        }
        if let Err(err) = std::fs::rename(e.path(), &to) {
            if had {
                let _ = std::fs::rename(&aside, &to);
            }
            return Err(Fail::new(tr!(
                "放不进 {to}：{err}",
                to = to.display(),
                err = err
            )));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_leftovers_are_swept_and_fresh_ones_kept() {
        let dir = std::env::temp_dir().join(format!("berth-cp-sweep-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let old = dir.join(".berth-cp-1-aa");
        let fresh = dir.join(".berth-cp-2-bb");
        let other = dir.join("keep-me");
        for d in [&old, &fresh, &other] {
            std::fs::create_dir(d).unwrap();
        }
        let two_days_ago =
            std::time::SystemTime::now() - std::time::Duration::from_secs(2 * 86_400);
        for d in [&old, &other] {
            std::fs::File::open(d)
                .unwrap()
                .set_modified(two_days_ago)
                .unwrap();
        }
        sweep(&dir);
        assert!(!old.exists() && fresh.exists() && other.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_scripts_survive_the_remote_shell() {
        for s in [UPLOAD, DOWNLOAD] {
            assert!(!s.contains(['\'', '\\']));
        }
    }
}
