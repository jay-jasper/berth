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
    let update = std::env::var_os("BERTH_UPDATE_CORPUS").is_some();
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
