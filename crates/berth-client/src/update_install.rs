//! 换上下载好的新版本、新版本起不来时换回旧的（C1）。
//!
//! macOS：新的 `.app` 解开到 `updates/new`，（有开发者证书时）核对签名与现在的是同一个团队；
//! 应用退出后，一个等它退出的小脚本把旧的挪到 `updates/previous`、新的放上、重新打开。
//! Windows：`msiexec /i … /passive`。Linux：AppImage 换文件；deb / rpm 让用户用包管理器。
//! 换上之后记 `updates/pending`：新版本启动后 30 秒内又起了两次（前两次都没报平安）就换回旧的。

use std::path::{Path, PathBuf};

use crate::update_manifest::Asset;

/// 换的结果：调用方要退出（换的事交给了别的进程），或者要用户自己动手。
#[derive(Debug, PartialEq, Eq)]
pub enum Installed {
    QuitNow,
    Manual(String),
}

/// 换上之后的记录（一行一项）：`from 版本`、`to 版本`、`previous 旧的放在哪`、`target 应该在哪`、
/// 若干 `launch 秒数`（新版本每次启动记一笔，活过 30 秒删掉整个记录）。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Pending {
    pub from: String,
    pub to: String,
    pub previous: PathBuf,
    pub target: PathBuf,
    pub launches: Vec<u64>,
}

fn pending_file(data_dir: &Path) -> PathBuf {
    data_dir.join("updates").join("pending")
}

impl Pending {
    pub fn load(data_dir: &Path) -> Option<Pending> {
        let text = std::fs::read_to_string(pending_file(data_dir)).ok()?;
        let mut p = Pending::default();
        for line in text.lines() {
            match line.split_once(' ') {
                Some(("from", v)) => p.from = v.to_string(),
                Some(("to", v)) => p.to = v.to_string(),
                Some(("previous", v)) => p.previous = PathBuf::from(v),
                Some(("target", v)) => p.target = PathBuf::from(v),
                Some(("launch", v)) => p.launches.extend(v.parse::<u64>().ok()),
                _ => {}
            }
        }
        Some(p)
    }

    pub fn save(&self, data_dir: &Path) -> std::io::Result<()> {
        let mut text = format!(
            "from {}\nto {}\nprevious {}\ntarget {}\n",
            self.from,
            self.to,
            self.previous.display(),
            self.target.display()
        );
        for l in &self.launches {
            text.push_str(&format!("launch {l}\n"));
        }
        let file = pending_file(data_dir);
        if let Some(d) = file.parent() {
            std::fs::create_dir_all(d)?;
        }
        std::fs::write(file, text)
    }
}

/// 启动时看一眼：
#[derive(Debug, PartialEq, Eq)]
pub enum OnStart {
    /// 没有换过、或已经报过平安。
    Nothing,
    /// 新版本起来了：活过 30 秒后调 [`healthy`]。
    Watching,
    /// 换上的新版本已经连着起不来两次：换回旧的（调 [`roll_back`]，然后退出）。
    RollBack(Pending),
    /// 换没换成（还是旧版本在跑）：记录删了，告诉用户。
    NotInstalled(String),
}

/// 应用启动时调：`current` 是正在跑的版本，`now` 是 Unix 秒。
pub fn on_start(data_dir: &Path, current: &str, now: u64) -> OnStart {
    let Some(mut p) = Pending::load(data_dir) else {
        return OnStart::Nothing;
    };
    if p.to != current {
        let _ = std::fs::remove_file(pending_file(data_dir));
        return OnStart::NotInstalled(p.to);
    }
    // 前两次启动都没活过 30 秒（没报平安）、就在最近，并且这期间留下了崩溃记录：算起不来。
    // 只是很快退出（用户点了退出）没有崩溃记录，不算。
    let recent: Vec<u64> = p
        .launches
        .iter()
        .copied()
        .filter(|t| now.saturating_sub(*t) < 600)
        .collect();
    if recent.len() >= 2 && p.previous.exists() && crashed_since(data_dir, recent[0]) {
        // 换回去之后不再给这个版本（不然换回去、又更新、又起不来，一直转）。
        let _ = std::fs::write(data_dir.join("updates").join("skip"), &p.to);
        return OnStart::RollBack(p);
    }
    p.launches.push(now);
    let _ = p.save(data_dir);
    OnStart::Watching
}

/// 应用的崩溃记录（panic 时写的）在 `since`（Unix 秒）之后写过。
fn crashed_since(data_dir: &Path, since: u64) -> bool {
    let log = crate::crash::logs_dir(data_dir).join("crash-berth-app.log");
    std::fs::metadata(log)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .is_some_and(|t| t.as_secs() >= since)
}

/// 这个版本在这台机器上起不来、换回去过：不再提供。
pub fn skipped(data_dir: &Path, version: &str) -> bool {
    std::fs::read_to_string(data_dir.join("updates").join("skip"))
        .is_ok_and(|v| v.trim() == version)
}

/// 新版本活过了 30 秒：删掉记录（旧的留在 `updates/previous`，下次更新时覆盖）。
pub fn healthy(data_dir: &Path) {
    let _ = std::fs::remove_file(pending_file(data_dir));
}

/// 这个应用的 `.app`（macOS，从可执行文件往上找）；不是从 .app 里跑的：None。
pub fn current_bundle() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?.canonicalize().ok()?;
    exe.ancestors()
        .find(|p| p.extension().is_some_and(|e| e == "app"))
        .map(Path::to_path_buf)
}

/// 换上新版本。`pkg`：下好、校验过的包；`version`：它的版本。
pub fn install(
    pkg: &Path,
    asset: &Asset,
    data_dir: &Path,
    version: &str,
) -> Result<Installed, String> {
    let updates = data_dir.join("updates");
    std::fs::create_dir_all(&updates).map_err(|e| e.to_string())?;
    // 下好之后可能放了很久：换之前再核对一遍。
    crate::update_manifest::check_file(pkg, asset.size, &asset.sha256)?;
    match asset.kind.as_str() {
        "app-tar" if cfg!(target_os = "macos") => {
            let old = current_bundle().ok_or("not running from a .app bundle")?;
            // 换不了的位置（从下载目录直接打开的被系统挪到只读的地方、装在没有写权限的目录）：
            // 先说，不要退出了才发现换不上。
            if old.to_string_lossy().contains("/AppTranslocation/") {
                return Err("move Berth to the Applications folder first, then update".into());
            }
            writable(old.parent().ok_or("no parent folder")?)?;
            let new_dir = updates.join("new");
            let _ = std::fs::remove_dir_all(&new_dir);
            std::fs::create_dir_all(&new_dir).map_err(|e| e.to_string())?;
            run("tar", &["-xzf", &s(pkg), "-C", &s(&new_dir)])?;
            let new = find_app(&new_dir).ok_or("the package has no .app")?;
            same_signer(&old, &new)?;
            let previous = updates.join("previous.app");
            swap_after_exit(&old, &new, &previous, data_dir, version, true)?;
            Ok(Installed::QuitNow)
        }
        "msi" if cfg!(windows) => {
            // 记一笔：装没装上，下次启动时看得出来（没有旧版本可换回）。
            Pending {
                from: crate::update::CURRENT.to_string(),
                to: version.to_string(),
                ..Default::default()
            }
            .save(data_dir)
            .map_err(|e| e.to_string())?;
            let mut cmd = std::process::Command::new("msiexec");
            cmd.args(["/i", &s(pkg), "/passive", "/norestart"]);
            cmd.spawn().map_err(|e| e.to_string())?;
            Ok(Installed::QuitNow)
        }
        "appimage" if cfg!(target_os = "linux") => {
            let target = std::env::var_os("APPIMAGE")
                .map(PathBuf::from)
                .ok_or("not running from an AppImage")?;
            writable(target.parent().ok_or("no parent folder")?)?;
            let previous = updates.join("previous.AppImage");
            let staged = PathBuf::from(format!("{}.new", target.display()));
            std::fs::copy(pkg, &staged).map_err(|e| e.to_string())?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&staged, std::fs::Permissions::from_mode(0o755))
                    .map_err(|e| e.to_string())?;
            }
            swap_after_exit(&target, &staged, &previous, data_dir, version, false)?;
            Ok(Installed::QuitNow)
        }
        "deb" => Ok(Installed::Manual(format!("sudo apt install '{}'", s(pkg)))),
        "rpm" => Ok(Installed::Manual(format!("sudo dnf install '{}'", s(pkg)))),
        other => Err(format!("cannot install a {other:?} package here")),
    }
}

/// 换回旧版本（[`OnStart::RollBack`]）：退出后把 `previous` 放回 `target`，坏的新版本挪到 `updates/broken`。
pub fn roll_back(p: &Pending, data_dir: &Path) -> Result<(), String> {
    let broken = data_dir
        .join("updates")
        .join(match cfg!(target_os = "macos") {
            true => "broken.app",
            false => "broken",
        });
    let _ = std::fs::remove_file(pending_file(data_dir));
    spawn_swap(&p.target, &p.previous, &broken, cfg!(target_os = "macos"))
}

/// 能在这个目录里建、删文件（换应用要挪动它里面的东西）。
fn writable(dir: &Path) -> Result<(), String> {
    let probe = dir.join(format!(".berth-update-{}", std::process::id()));
    std::fs::write(&probe, b"")
        .and_then(|()| std::fs::remove_file(&probe))
        .map_err(|e| {
            format!(
                "{} is not writable ({e}): update by hand from the download page",
                dir.display()
            )
        })
}

fn s(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

fn run(prog: &str, args: &[&str]) -> Result<String, String> {
    let out = std::process::Command::new(prog)
        .args(args)
        .output()
        .map_err(|e| format!("{prog}: {e}"))?;
    match out.status.success() {
        true => Ok(String::from_utf8_lossy(&out.stdout).into_owned()
            + &String::from_utf8_lossy(&out.stderr)),
        false => Err(format!(
            "{prog}: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        )),
    }
}

fn find_app(dir: &Path) -> Option<PathBuf> {
    std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .find(|p| p.extension().is_some_and(|e| e == "app") && p.is_dir())
}

/// 新的 `.app` 签名完好；现在的有开发团队的话，新的得是同一个团队。
fn same_signer(old: &Path, new: &Path) -> Result<(), String> {
    run("codesign", &["--verify", "--deep", "--strict", &s(new)])
        .map_err(|e| format!("the new app's signature is not valid: {e}"))?;
    let team = |app: &Path| -> Option<String> {
        let info = run("codesign", &["-dv", &s(app)]).ok()?;
        info.lines()
            .find_map(|l| l.strip_prefix("TeamIdentifier="))
            .map(str::to_string)
            .filter(|t| t != "not set")
    };
    match (team(old), team(new)) {
        (Some(a), b) if Some(&a) != b.as_ref() => {
            Err("the new app is signed by someone else".into())
        }
        _ => Ok(()),
    }
}

/// 记下 pending，起一个等本进程退出再换的脚本。
fn swap_after_exit(
    target: &Path,
    new: &Path,
    previous: &Path,
    data_dir: &Path,
    version: &str,
    reopen_app: bool,
) -> Result<(), String> {
    Pending {
        from: crate::update::CURRENT.to_string(),
        to: version.to_string(),
        previous: previous.to_path_buf(),
        target: target.to_path_buf(),
        launches: Vec::new(),
    }
    .save(data_dir)
    .map_err(|e| e.to_string())?;
    spawn_swap(target, new, previous, reopen_app)
}

/// 等本进程退出：`target` 挪到 `aside`，`new` 放到 `target`，打开它；中途失败把 `aside` 放回去。
#[cfg_attr(not(unix), allow(dead_code))]
pub(crate) const SWAP_SCRIPT: &str = r#"
pid=$1; target=$2; new=$3; aside=$4; reopen=$5
while kill -0 "$pid" 2>/dev/null; do sleep 0.2; done
reopen_it() { if [ "$reopen" = app ]; then open "$target"; elif [ "$reopen" = exe ]; then "$target" >/dev/null 2>&1 & fi; }
rm -rf "$aside"
# 哪一步失败都把原来的打开（用户不会一退出就没了应用）。
if mv "$target" "$aside"; then
  if ! mv "$new" "$target"; then mv "$aside" "$target"; reopen_it; exit 1; fi
else
  reopen_it; exit 1
fi
reopen_it
"#;

#[cfg(unix)]
fn spawn_swap(target: &Path, new: &Path, aside: &Path, reopen_app: bool) -> Result<(), String> {
    use std::os::unix::process::CommandExt;
    let pid = std::process::id().to_string();
    let reopen = if reopen_app { "app" } else { "exe" };
    std::process::Command::new("/bin/sh")
        .args([
            "-c",
            SWAP_SCRIPT,
            "berth-update",
            &pid,
            &s(target),
            &s(new),
            &s(aside),
            reopen,
        ])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        // 自己一个进程组：应用退出时不被一起带走。
        .process_group(0)
        .spawn()
        .map(drop)
        .map_err(|e| e.to_string())
}

#[cfg(not(unix))]
fn spawn_swap(_: &Path, _: &Path, _: &Path, _: bool) -> Result<(), String> {
    Err("rolling back is not supported on this platform".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("berth-inst-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn two_quick_crashes_roll_back() {
        let d = dir("roll");
        let previous = d.join("previous.app");
        std::fs::create_dir_all(&previous).unwrap();
        Pending {
            from: "1.0.0".into(),
            to: "1.1.0".into(),
            previous: previous.clone(),
            target: d.join("Berth.app"),
            launches: Vec::new(),
        }
        .save(&d)
        .unwrap();
        assert_eq!(on_start(&d, "1.1.0", 1000), OnStart::Watching);
        assert_eq!(on_start(&d, "1.1.0", 1010), OnStart::Watching);
        // 只是很快退出了两次（没有崩溃记录）：不换回去。
        assert_eq!(on_start(&d, "1.1.0", 1020), OnStart::Watching);
        // 有崩溃记录（比这几次启动都晚）：换回去，并记住不再给这个版本。
        let logs = d.join("logs");
        std::fs::create_dir_all(&logs).unwrap();
        std::fs::write(logs.join("crash-berth-app.log"), "panic").unwrap();
        let p = match on_start(&d, "1.1.0", 1030) {
            OnStart::RollBack(p) => p,
            other => panic!("{other:?}"),
        };
        assert!(skipped(&d, "1.1.0") && !skipped(&d, "1.2.0"));
        let _ = p;
        // 报了平安的：不再看。
        healthy(&d);
        assert_eq!(on_start(&d, "1.1.0", 1030), OnStart::Nothing);
    }

    #[test]
    fn an_update_that_did_not_take_is_reported() {
        let d = dir("not");
        Pending {
            to: "1.1.0".into(),
            ..Default::default()
        }
        .save(&d)
        .unwrap();
        assert_eq!(
            on_start(&d, "1.0.0", 5),
            OnStart::NotInstalled("1.1.0".into())
        );
        assert_eq!(on_start(&d, "1.0.0", 6), OnStart::Nothing);
    }

    /// 换文件的脚本：等进程退出、换上、失败时放回去。
    #[cfg(unix)]
    #[test]
    fn the_swap_script_replaces_after_exit_and_restores_on_failure() {
        let d = dir("swap");
        let (target, new, aside) = (d.join("app"), d.join("new"), d.join("aside"));
        std::fs::write(&target, "old").unwrap();
        std::fs::write(&new, "new").unwrap();
        let mut waiter = std::process::Command::new("sleep")
            .arg("0.5")
            .spawn()
            .unwrap();
        let pid = waiter.id().to_string();
        // 收掉它（不然成了僵尸，`kill -0` 一直说它还在）。
        std::thread::spawn(move || waiter.wait());
        let st = std::process::Command::new("/bin/sh")
            .args([
                "-c",
                SWAP_SCRIPT,
                "t",
                &pid,
                &s(&target),
                &s(&new),
                &s(&aside),
                "none",
            ])
            .status()
            .unwrap();
        assert!(st.success());
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "new");
        assert_eq!(std::fs::read_to_string(&aside).unwrap(), "old");
        // 新的不在：放回旧的、失败。
        let st = std::process::Command::new("/bin/sh")
            .args([
                "-c",
                SWAP_SCRIPT,
                "t",
                "999999",
                &s(&target),
                &s(&d.join("missing")),
                &s(&aside),
                "none",
            ])
            .status()
            .unwrap();
        assert!(!st.success());
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "new");
    }
}
