//! 回放语料（S4a 规格 6.1）：`corpus/` 下每一段录制回放进 term-core，与同名的 `.snap` 逐字比对。
//! 内核的行为变了：看差异对不对，对的话 `BERTH_UPDATE_CORPUS=1 cargo test -p berth-rec --test corpus`
//! 重写期望快照，并在提交里说明为什么变。

use std::path::{Path, PathBuf};

use berth_rec::replay::{replay, size_of};
use berth_rec::snapshot::to_text;

fn corpus() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../corpus")
}

fn recordings() -> Vec<PathBuf> {
    let mut out = Vec::new();
    for app in std::fs::read_dir(corpus()).unwrap().flatten() {
        if !app.path().is_dir() {
            continue;
        }
        for f in std::fs::read_dir(app.path()).unwrap().flatten() {
            if f.path().extension().is_some_and(|e| e == "berthrec") {
                out.push(f.path());
            }
        }
    }
    out.sort();
    out
}

fn snapshot_of(path: &Path) -> String {
    let file = std::fs::File::open(path).unwrap();
    let (head, records) = berth_rec::read_all(std::io::BufReader::new(file))
        .unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    to_text(&replay(size_of(&head), &records))
}

/// 第一处不同的行（给人看的定位）。
fn first_difference(want: &str, got: &str) -> String {
    for (i, (a, b)) in want.lines().zip(got.lines()).enumerate() {
        if a != b {
            return format!("line {}:\n  want: {a}\n  got:  {b}", i + 1);
        }
    }
    format!(
        "line counts differ: want {}, got {}",
        want.lines().count(),
        got.lines().count()
    )
}

#[test]
fn every_recording_replays_to_its_snapshot() {
    let update = std::env::var("BERTH_UPDATE_CORPUS").is_ok_and(|v| v == "1");
    let mut failed = Vec::new();
    for rec in recordings() {
        let got = snapshot_of(&rec);
        let snap = rec.with_extension("snap");
        if update {
            std::fs::write(&snap, &got).unwrap();
            continue;
        }
        // Windows 的检出可能把换行换成 CRLF。
        let want = std::fs::read_to_string(&snap)
            .unwrap_or_default()
            .replace("\r\n", "\n");
        if want != got {
            failed.push(format!(
                "{}: {}",
                rec.strip_prefix(corpus()).unwrap_or(&rec).display(),
                first_difference(&want, &got)
            ));
        }
    }
    assert!(
        failed.is_empty(),
        "{} recording(s) no longer match their snapshot:\n{}",
        failed.len(),
        failed.join("\n")
    );
}

#[test]
fn every_snapshot_has_its_recording() {
    // 录制删了、改了名，期望快照不能留在那里装作还有人在比。
    for app in std::fs::read_dir(corpus()).unwrap().flatten() {
        if !app.path().is_dir() || app.file_name() == "scripts" {
            continue;
        }
        for f in std::fs::read_dir(app.path()).unwrap().flatten() {
            let path = f.path();
            if path.extension().is_some_and(|e| e == "snap") {
                assert!(
                    path.with_extension("berthrec").exists(),
                    "{} has no recording",
                    path.display()
                );
            }
        }
    }
}

#[test]
fn raw_recordings_are_checked_between_phases() {
    // 原始转义的脚本分阶段跑、阶段之间出检查点：只在结尾看一眼的话，中间的屏幕
    //（备用屏里画的东西、开着的模式）就没有人比。
    for rec in recordings() {
        if rec.parent().and_then(|d| d.file_name()) != Some("raw".as_ref()) {
            continue;
        }
        let text = snapshot_of(&rec);
        let n = text
            .lines()
            .filter(|l| l.starts_with("# checkpoint "))
            .count();
        assert!(n >= 3, "{}: only {n} checkpoint(s)", rec.display());
    }
}

#[test]
fn the_corpus_has_the_agreed_size() {
    let all = recordings();
    let count = |app: &str| {
        all.iter()
            .filter(|p| {
                p.parent()
                    .and_then(|d| d.file_name())
                    .is_some_and(|d| d == app)
            })
            .count()
    };
    assert!(count("nvim") >= 20, "nvim: {}", count("nvim"));
    assert!(count("vim") >= 20, "vim: {}", count("vim"));
    assert!(count("less") >= 5);
    assert!(count("git") >= 5);
    assert!(count("raw") >= 10);
}

#[test]
fn recordings_carry_no_private_environment() {
    // 录制头里的环境变量只能是公开的那几个，值是录制脚本固定的。
    for rec in recordings() {
        let file = std::fs::File::open(&rec).unwrap();
        let (head, _) = berth_rec::read_all(std::io::BufReader::new(file)).unwrap();
        let env = head["env"].as_object().unwrap();
        for (k, v) in env {
            assert!(
                berth_rec::HEADER_ENV.contains(&k.as_str()),
                "{}: {k}",
                rec.display()
            );
            assert!(
                matches!(v.as_str(), Some("xterm-256color" | "en_US.UTF-8")),
                "{}: {k}={v}",
                rec.display()
            );
        }
        assert_eq!(head["version"], "scripted", "{}", rec.display());
    }
}

#[test]
fn recordings_show_no_local_paths() {
    // 仓库是公开的：录制的正文（程序的输出与发给它的输入）里不能有本机的路径。
    // 用户名、主机名这里查不了（测试不知道是谁录的）——那一步在 corpus/README.md 的自查里。
    const MARKS: &[&str] = &[
        "/Users/",
        "/home/",
        "/private/",
        "/var/folders/",
        "/tmp/berth-corpus",
        "C:\\Users",
    ];
    let has = |hay: &[u8], needle: &[u8]| hay.windows(needle.len()).any(|w| w == needle);
    for rec in recordings() {
        let file = std::fs::File::open(&rec).unwrap();
        let (_, records) = berth_rec::read_all(std::io::BufReader::new(file)).unwrap();
        // 一条路径可能跨两条记录：把同一方向的字节接起来再找。
        let mut streams: [Vec<u8>; 2] = [Vec::new(), Vec::new()];
        for r in &records {
            if r.dir == berth_rec::DIR_OUTPUT {
                streams[0].extend_from_slice(&r.bytes);
            } else if r.dir == berth_rec::DIR_INPUT {
                streams[1].extend_from_slice(&r.bytes);
            }
        }
        for mark in MARKS {
            for stream in &streams {
                assert!(
                    !has(stream, mark.as_bytes()),
                    "{}: contains {mark}",
                    rec.display()
                );
            }
        }
    }
}
