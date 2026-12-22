//! Compose 框附上的图片：存在 `data_dir/attached/`（0700，文件 0600），名字由我们起，一周后删掉。

use berth_i18n::tr;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

const KEEP: Duration = Duration::from_secs(7 * 24 * 3600);
const PREFIX: &str = "img-";

/// 存下一张图片，返回它的绝对路径。`Err` 是给用户看的话。
pub fn put(data_dir: &Path, data: &[u8]) -> Result<PathBuf, String> {
    let ext = term_proto::image::check(data)?;
    let save = || -> io::Result<PathBuf> {
        let dir = std::path::absolute(data_dir.join("attached"))?;
        let mut builder = std::fs::DirBuilder::new();
        builder.recursive(true);
        let mut open = std::fs::OpenOptions::new();
        open.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
            builder.mode(0o700);
            open.mode(0o600);
        }
        builder.create(&dir)?;
        let path = dir.join(format!(
            "{PREFIX}{}.{ext}",
            berth_client::ids::new_pane_id()
        ));
        let written = open.open(&path)?.write_all(data);
        // 写了一半（盘满了）的不留下。
        if written.is_err() {
            let _ = std::fs::remove_file(&path);
        }
        written.map(|()| path)
    };
    save().map_err(|e| tr!("存不下这张图片：{e}", e = e))
}

/// 删掉一周前的。只碰自己起的名字、只删普通文件（不跟着符号链接走）。
pub fn purge(data_dir: &Path, now: SystemTime) {
    let Ok(dir) = std::fs::read_dir(data_dir.join("attached")) else {
        return;
    };
    for e in dir.flatten() {
        let ours = e.file_name().to_string_lossy().starts_with(PREFIX);
        let old = e.metadata().is_ok_and(|m| {
            let age = m.modified().ok().and_then(|t| now.duration_since(t).ok());
            m.is_file() && age.is_some_and(|a| a > KEEP)
        });
        if ours
            && old
            && let Err(e) = std::fs::remove_file(e.path())
        {
            log::warn!("attached image: {e}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn images_are_stored_privately_and_removed_after_a_week() {
        let data = std::env::temp_dir().join(format!("att-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&data);
        std::fs::create_dir_all(&data).unwrap();
        let png = b"\x89PNG\r\n\x1a\nrest";
        let (a, b) = (put(&data, png).unwrap(), put(&data, png).unwrap());
        assert!(a != b && a.is_absolute() && a.extension().unwrap() == "png");
        assert_eq!(std::fs::read(&a).unwrap(), png);
        assert!(put(&data, b"#!/bin/sh").is_err());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = |p: &Path| p.metadata().unwrap().permissions().mode() & 0o777;
            assert_eq!((mode(&a), mode(a.parent().unwrap())), (0o600, 0o700));
        }
        let other = a.with_file_name("mine.png");
        std::fs::write(&other, "x").unwrap();
        let now = SystemTime::now();
        purge(&data, now + KEEP / 2);
        assert!(a.exists());
        purge(&data, now + KEEP * 2);
        assert!(!a.exists() && !b.exists() && other.exists());
        let _ = std::fs::remove_dir_all(&data);
    }
}
