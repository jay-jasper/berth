//! 测试留下的临时目录：每个测试进程启动时清一次以前的（只给测试用）。

use std::path::Path;
use std::time::{Duration, SystemTime};

/// 各个测试在系统临时目录里用的前缀，后面紧跟进程号。
const PREFIXES: &[&str] = &[
    "ba",
    "bbrw",
    "bc",
    "bchat",
    "bcl",
    "bd",
    "bdiff",
    "belicit",
    "bex",
    "bfeed",
    "bgit",
    "bhand",
    "bissue",
    "blevels",
    "blevelswt",
    "bm",
    "bpr",
    "brev",
    "brs",
    "brun",
    "brvw",
    "bs",
    "bsh",
    "bshim",
    "bshimt",
    "bsk",
    "bsl",
    "btask",
    "btries",
    "bturn",
    "bup",
    "bwt",
];

/// 名字是「前缀 + 进程号……」：测试自己的目录。
pub fn ours(name: &str) -> bool {
    let letters = name.chars().take_while(|c| c.is_ascii_lowercase()).count();
    PREFIXES.contains(&&name[..letters])
        && name[letters..].starts_with(|c: char| c.is_ascii_digit())
}

/// 删掉以前的测试留下的、一小时没动过的目录（正在跑的测试的目录是新的，不碰）。每个进程只扫一次。
#[doc(hidden)]
pub fn sweep_old() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| sweep_in(&std::env::temp_dir(), Duration::from_secs(3600)));
}

fn sweep_in(dir: &Path, age: Duration) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    let before = SystemTime::now() - age;
    for e in rd.flatten() {
        let old = e
            .metadata()
            .and_then(|m| m.modified())
            .is_ok_and(|t| t < before);
        if old && ours(&e.file_name().to_string_lossy()) {
            let _ = std::fs::remove_dir_all(e.path());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_test_dirs_match() {
        for yes in ["bc123abc", "bgit42-0-x", "bturn9-1-y", "bshimt77z"] {
            assert!(ours(yes), "{yes}");
        }
        for no in [
            "bash123",
            "bc",
            "bcx12",
            "deskpal-test-1",
            "berth-tabs-1",
            "TemporaryDirectory.x",
            "b1",
        ] {
            assert!(!ours(no), "{no}");
        }
    }

    #[test]
    fn old_test_dirs_go_and_others_stay() {
        let root = std::env::temp_dir().join(format!("berth-sweep-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for d in ["bc1old", "keepme1"] {
            std::fs::create_dir_all(root.join(d).join("inner")).unwrap();
        }
        sweep_in(&root, Duration::ZERO);
        assert!(!root.join("bc1old").exists());
        assert!(root.join("keepme1").exists());
        std::fs::remove_dir_all(&root).unwrap();
    }
}
