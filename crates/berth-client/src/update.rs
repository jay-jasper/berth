//! 查 GitHub 上最新发布的版本（规格 C）：用系统的 `curl`，不下载、不安装。只有用户跑 `berth update`，
//! 或在配置里打开了 `[update] check` 时才联网。

use berth_i18n::tr;
use std::io::{Read, Seek, Write};
use std::path::Path;
use std::process::{Command, Stdio};

const LATEST: &str = "https://api.github.com/repos/jay-jasper/berth/releases/latest";
/// 下载页：自己写死，不用应答里给的地址。
pub const PAGE: &str = "https://github.com/jay-jasper/berth/releases/latest";
pub const CURRENT: &str = env!("CARGO_PKG_VERSION");
const DAY: u64 = 24 * 3600;

/// `v0.2.0` → `[0, 2, 0]`。别的写法（预发布、乱写的）不认。
pub(crate) fn numbers(v: &str) -> Option<[u32; 3]> {
    let mut parts = v.strip_prefix('v').unwrap_or(v).split('.');
    let mut next = || parts.next()?.parse().ok();
    let out = [next()?, next()?, next()?];
    parts.next().is_none().then_some(out)
}

/// `v` 比现在的新：不带 `v` 前缀的版本号。
fn newer(v: &str) -> Option<String> {
    let [a, b, c] = numbers(v)?;
    (Some([a, b, c]) > numbers(CURRENT)).then(|| format!("{a}.{b}.{c}"))
}

/// 应答（正文 + 最后一行状态码）里最新发布的版本；None = 还没有发布过。
fn parse(out: &str) -> Result<Option<String>, String> {
    let (body, status) = out.rsplit_once('\n').unwrap_or(("", out));
    match status.trim() {
        "200" => {}
        "404" => return Ok(None),
        "403" | "429" => return Err(tr!("GitHub 说查得太频繁了，过一小时再试").into()),
        other => return Err(tr!("GitHub 答了 {other}", other = other)),
    }
    let json: serde_json::Value =
        serde_json::from_str(body).map_err(|_| tr!("看不懂 GitHub 的应答"))?;
    let tag = json["tag_name"]
        .as_str()
        .ok_or_else(|| tr!("看不懂 GitHub 的应答"))?;
    // 预发布（`v1.2.0-beta` 之类）不算更新；不是“查失败”。
    Ok(numbers(tag).map(|_| tag.to_string()))
}

fn latest() -> Result<Option<String>, String> {
    let mut cmd = Command::new("curl");
    cmd.args(["-sSL", "--proto", "=https", "--max-time", "15"])
        .args(["--max-filesize", "4000000", "-w", "\n%{http_code}", LATEST])
        .stdin(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // 不闪出一个控制台窗口。
        cmd.creation_flags(0x0800_0000);
    }
    let out = cmd.output().map_err(|e| tr!("跑不了 curl：{e}", e = e))?;
    if !out.status.success() {
        let why = String::from_utf8_lossy(&out.stderr);
        return Err(tr!("连不上 GitHub：{trim}", trim = why.trim()));
    }
    parse(&String::from_utf8_lossy(&out.stdout))
}

/// 现在就查。有新的：版本号。
pub fn check() -> Result<Option<String>, String> {
    Ok(latest()?.as_deref().and_then(newer))
}

/// 每天最多查一次，结果记在 `data_dir/update-check`（查的时间与那时最新的版本）；不到一天就用记着的。
/// `now`：Unix 秒。查不到时不说话，明天再查。
pub fn daily(data_dir: &Path, now: u64) -> Option<String> {
    daily_with(data_dir, now, &latest)
}

/// 锁上，直到 `file` 关掉。别处正要起子进程时，锁会跟着文件描述符多留一瞬间：稍等一下。
fn lock(file: &std::fs::File) -> bool {
    (0..10).any(|i| {
        if i > 0 {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        file.try_lock().is_ok()
    })
}

fn daily_with(
    data_dir: &Path,
    now: u64,
    latest: &dyn Fn() -> Result<Option<String>, String>,
) -> Option<String> {
    let mut options = std::fs::File::options();
    options.read(true).write(true).create(true).truncate(false);
    let file = options.open(data_dir.join("update-check")).ok()?;
    // (查的时间, 那时最新的版本)
    let read = || {
        let mut text = String::new();
        let _ = (&file).rewind();
        let _ = (&file).take(200).read_to_string(&mut text);
        let (at, version) = text.split_once(' ').unwrap_or(("", ""));
        (at.parse().unwrap_or(0u64), version.trim().to_string())
    };
    let write = |version: &str| -> std::io::Result<()> {
        file.set_len(0)?;
        (&file).rewind()?;
        (&file).write_all(format!("{now} {version}").as_bytes())
    };
    // 时间在将来的（改过系统时间）不算数。
    let due = |at: u64| at > now || now - at >= DAY;
    let (at, mut version) = read();
    // 几个窗口程序一起开：只让一个去问，别的用记着的。拿到锁再看一眼：可能刚有人问过。
    if due(at) && lock(&file) {
        let (at, known) = read();
        version = known;
        if due(at) {
            // 先记下再查：记不下（盘满、没有权限）就不查，免得每小时都去问。
            write(&version).ok()?;
            if let Ok(v) = latest() {
                version = v.unwrap_or_default();
                let _ = write(&version);
            }
        }
    }
    newer(&version)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_are_compared_as_numbers() {
        assert_eq!(numbers("v0.10.2"), Some([0, 10, 2]));
        for bad in ["", "v1", "1.2", "1.2.3.4", "1.2.3-beta", "v1.x.0", "latest"] {
            assert_eq!(numbers(bad), None, "{bad}");
        }
        assert_eq!(newer("v999.0.10").as_deref(), Some("999.0.10"));
        assert!(newer(CURRENT).is_none() && newer("v0.0.1").is_none());
        assert!(numbers("0.10.0") > numbers("0.9.9"));
    }

    #[test]
    fn replies_are_read_strictly() {
        let ok = |s: &str| parse(s).unwrap();
        assert_eq!(
            ok("{\"tag_name\":\"v9.0.0\"}\n200").as_deref(),
            Some("v9.0.0")
        );
        assert_eq!(ok("{\"message\":\"Not Found\"}\n404"), None);
        assert_eq!(ok("{\"tag_name\":\"v9.0.0-beta.1\"}\n200"), None);
        for bad in [
            "",
            "{}\n200",
            "<html>\n200",
            "x\n500",
            "{}\n403",
        ] {
            assert!(parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn it_asks_at_most_once_a_day() {
        let dir = std::env::temp_dir().join(format!("upd-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let _ = std::fs::remove_file(dir.join("update-check"));
        let asked = std::cell::Cell::new(0);
        let answer = |v: Result<Option<&str>, &str>| {
            let v = v.map(|v| v.map(String::from)).map_err(String::from);
            let asked = &asked;
            move || {
                asked.set(asked.get() + 1);
                v.clone()
            }
        };
        let t = 1_000_000;
        let new = answer(Ok(Some("v999.0.0")));
        assert_eq!(daily_with(&dir, t, &new).as_deref(), Some("999.0.0"));
        assert_eq!(daily_with(&dir, t + 3600, &new).as_deref(), Some("999.0.0"));
        assert_eq!(asked.get(), 1);
        // 查不到：接着说上次知道的，今天不再问。
        let down = answer(Err("down"));
        assert_eq!(daily_with(&dir, t + DAY, &down).as_deref(), Some("999.0.0"));
        assert!(daily_with(&dir, t + DAY + 1, &down).is_some() && asked.get() == 2);
        // 系统时间往回调过：重新问。
        assert_eq!(daily_with(&dir, 5, &answer(Ok(None))), None);
        assert_eq!(asked.get(), 3);
        // 另一个窗口程序正在问。
        let busy = std::fs::File::open(dir.join("update-check")).unwrap();
        busy.lock().unwrap();
        assert!(daily_with(&dir, t, &new).is_none() && asked.get() == 3);
        drop(busy);
        // 记不下就不问。
        let gone = dir.join("nope");
        assert!(daily_with(&gone, t, &new).is_none() && asked.get() == 3);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
