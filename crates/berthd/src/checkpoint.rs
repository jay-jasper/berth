//! 检查点（规格 J）：每个 pane 的终端状态（`term_core::attach::checkpoint` 写出的字节）与它对应持有进程输出的
//! 第几个字节。daemon 重启后先喂检查点、再只要之后的字节，画面与滚动历史和重启前一样——不再只靠持有进程那
//! 4 MiB 的环形缓冲。存在 `data_dir/checkpoints/<pane>`（0700 / 0600）：里面有屏幕内容，和滚动历史一样只在本机。

use std::io::Write;
use std::path::{Path, PathBuf};

const MAGIC: &[u8] = b"BERTHCK1\n";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Checkpoint {
    /// 持有进程输出的第几个字节之前的都已经在里面了。
    pub offset: u64,
    pub cols: u16,
    pub rows: u16,
    /// 有书签的行（从历史里最旧的一行数起）。
    pub bookmarks: Vec<u64>,
    pub bytes: Vec<u8>,
}

fn dir(data_dir: &Path) -> PathBuf {
    data_dir.join("checkpoints")
}

fn file(data_dir: &Path, pane: &str) -> PathBuf {
    dir(data_dir).join(pane)
}

/// 先写到旁边再改名：写到一半没了的不会被当成好的。`ck.bytes` 之后再由 `rest` 接着写（边生成边写，
/// 不在内存里拼出几 MB 的一整块）。
pub fn save(
    data_dir: &Path,
    pane: &str,
    ck: &Checkpoint,
    rest: &mut dyn FnMut(&mut dyn Write) -> std::io::Result<()>,
) -> std::io::Result<()> {
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    let mut open = std::fs::OpenOptions::new();
    open.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
        builder.mode(0o700);
        open.mode(0o600);
    }
    builder.create(dir(data_dir))?;
    let path = file(data_dir, pane);
    // 临时文件各用各的（写不完、进程没了时留下的不会被下一次接着写）。
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp = dir(data_dir).join(format!("{pane}.{n}.tmp"));
    let marks: Vec<String> = ck.bookmarks.iter().map(u64::to_string).collect();
    let head = format!(
        "{} {} {} {}\n",
        ck.offset,
        ck.cols,
        ck.rows,
        marks.join(",")
    );
    let written = (|| {
        let mut f = std::io::BufWriter::with_capacity(64 * 1024, open.open(&tmp)?);
        f.write_all(MAGIC)?;
        f.write_all(head.as_bytes())?;
        f.write_all(&ck.bytes)?;
        rest(&mut f)?;
        // 不 fsync：断电时最多是读不出来，退回只重放缓冲。
        f.flush()
    })();
    match written.and_then(|()| std::fs::rename(&tmp, path)) {
        Ok(()) => Ok(()),
        Err(e) => {
            let _ = std::fs::remove_file(&tmp);
            Err(e)
        }
    }
}

pub fn save_logged(
    data_dir: &Path,
    pane: &str,
    ck: &Checkpoint,
    rest: &mut dyn FnMut(&mut dyn Write) -> std::io::Result<()>,
) {
    if let Err(e) = save(data_dir, pane, ck, rest) {
        log::warn!("pane {pane}: checkpoint: {e}");
    }
}

/// 读不出、格式不对：没有（照旧从持有进程的缓冲重放）。
pub fn load(data_dir: &Path, pane: &str) -> Option<Checkpoint> {
    let data = std::fs::read(file(data_dir, pane)).ok()?;
    let rest = data.strip_prefix(MAGIC)?;
    let end = rest.iter().position(|b| *b == b'\n')?;
    let head = std::str::from_utf8(&rest[..end]).ok()?;
    let mut parts = head.split(' ');
    let offset = parts.next()?.parse().ok()?;
    let cols = parts.next()?.parse().ok().filter(|c| *c > 0)?;
    let rows = parts.next()?.parse().ok().filter(|r| *r > 0)?;
    let marks = parts.next().unwrap_or("");
    let bookmarks = match marks {
        "" => Vec::new(),
        m => m
            .split(',')
            .map(str::parse)
            .collect::<Result<_, _>>()
            .ok()?,
    };
    Some(Checkpoint {
        offset,
        cols,
        rows,
        bookmarks,
        bytes: rest[end + 1..].to_vec(),
    })
}

pub fn remove(data_dir: &Path, pane: &str) {
    let _ = std::fs::remove_file(file(data_dir, pane));
}

/// 启动时：没有 pane 了的（关掉时正好有一次在写）删掉。
pub fn retain(data_dir: &Path, keep: impl Fn(&str) -> bool) {
    let Ok(list) = std::fs::read_dir(dir(data_dir)) else {
        return;
    };
    for entry in list.flatten() {
        let name = entry.file_name();
        if !name.to_str().is_some_and(&keep) {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_checkpoint_round_trips_and_bad_files_are_ignored() {
        let data = std::env::temp_dir().join(format!("ck-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&data);
        let ck = Checkpoint {
            offset: 12345,
            cols: 80,
            rows: 24,
            bookmarks: vec![3, 9],
            bytes: b"\x1b[1mhi\n\x00".to_vec(),
        };
        save(&data, "p1", &ck, &mut |_| Ok(())).unwrap();
        assert_eq!(load(&data, "p1"), Some(ck));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = |p: &Path| p.metadata().unwrap().permissions().mode() & 0o777;
            assert_eq!(mode(&file(&data, "p1")), 0o600);
            assert_eq!(mode(&dir(&data)), 0o700);
        }
        for bad in [
            &b""[..],
            b"BERTHCK1\n",
            b"BERTHCK1\nx 1 1 \n",
            b"BERTHCK1\n1 0 1 \n",
        ] {
            std::fs::write(file(&data, "p1"), bad).unwrap();
            assert_eq!(load(&data, "p1"), None);
        }
        remove(&data, "p1");
        assert!(load(&data, "p1").is_none());
        let _ = std::fs::remove_dir_all(&data);
    }
}
