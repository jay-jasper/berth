//! 新 worktree 要带过去的本地文件（S3c 规格 5.3 第 4、5 步）：`.worktreeinclude` 与共享目录。
//!
//! 约定（与 Claude Code 等工具一致）：`.worktreeinclude` 放在主 checkout 根目录、gitignore 语法；
//! 一个文件只有**同时**匹配它**并且**被 git 忽略才复制；已跟踪的永不复制；不覆盖已存在的文件。

use berth_i18n::tr;
use std::path::{Component, Path, PathBuf};

use crate::cmd::{Git, GitError, plain, run, run_stdin};

/// 复制预算（规格 5.3）。
pub const INCLUDE_MAX_BYTES: u64 = 2 << 30;
pub const INCLUDE_MAX_ENTRIES: usize = 50_000;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct IncludePlan {
    /// 相对主 checkout 的路径。
    pub files: Vec<PathBuf>,
    pub bytes: u64,
    /// 超出预算，后面的没有列入。
    pub truncated: bool,
}

fn rel_path(raw: &[u8]) -> PathBuf {
    PathBuf::from(String::from_utf8_lossy(raw).into_owned())
}

/// `dir` 里匹配 `list`（gitignore 语法的文件）且被 git 忽略、未被跟踪的文件（相对 `dir`，已排序）。
/// `except`：`clone_dirs`，整个克隆过去的目录不归 `.worktreeinclude` 管（里面碰巧匹配的文件既不复制、也不当成本地改动）。
fn candidates(
    git: &Git,
    list: &Path,
    dir: &Path,
    except: &[String],
) -> Result<Vec<PathBuf>, GitError> {
    if !list.is_file() {
        return Ok(Vec::new());
    }
    // 未跟踪、且匹配这些模式（-i 配 --exclude-from：列出「被这些模式排除」的）。
    let mut c = git.command();
    c.current_dir(plain(dir))
        .args(["-c", "core.fsmonitor=false", "ls-files", "-z", "-o", "-i"])
        .arg(format!("--exclude-from={}", plain(list).display()));
    let found = run(c)?;
    if found.is_empty() {
        return Ok(Vec::new());
    }
    // 再要求被仓库自己的规则忽略。
    let mut c = git.command();
    c.current_dir(plain(dir))
        .args(["check-ignore", "--stdin", "-z", "--no-index"]);
    let ignored = match run_stdin(c, &found) {
        Ok(out) => out,
        // 退出码 1：一个都没被忽略
        Err(GitError::Failed { code: Some(1), .. }) => Vec::new(),
        Err(e) => return Err(e),
    };
    let mut names: Vec<&[u8]> = ignored
        .split(|b| *b == 0)
        .filter(|p| !p.is_empty())
        .collect();
    names.sort();
    let outside = |p: &PathBuf| !except.iter().any(|d| p.starts_with(d));
    Ok(names.into_iter().map(rel_path).filter(outside).collect())
}

/// 匹配 `.worktreeinclude` 且被 git 忽略、未被跟踪的文件；没有 `.worktreeinclude` 时为空。
pub fn include_plan(git: &Git, main: &Path, except: &[String]) -> Result<IncludePlan, GitError> {
    let mut plan = IncludePlan::default();
    for rel in candidates(git, &main.join(".worktreeinclude"), main, except)? {
        let size = std::fs::symlink_metadata(main.join(&rel)).map_or(0, |m| m.len());
        if plan.files.len() >= INCLUDE_MAX_ENTRIES || plan.bytes + size > INCLUDE_MAX_BYTES {
            plan.truncated = true;
            break;
        }
        plan.bytes += size;
        plan.files.push(rel);
    }
    Ok(plan)
}

fn same_content(a: &Path, b: &Path) -> bool {
    let (Ok(ma), Ok(mb)) = (std::fs::metadata(a), std::fs::metadata(b)) else {
        return false;
    };
    ma.len() == mb.len() && matches!((std::fs::read(a), std::fs::read(b)), (Ok(x), Ok(y)) if x == y)
}

/// `dir` 里这些文件（相对路径）的内容哈希，顺序与 `rels` 相同（`git hash-object`，不做换行转换）。
pub fn hash_files(git: &Git, dir: &Path, rels: &[PathBuf]) -> Result<Vec<String>, GitError> {
    if rels.is_empty() {
        return Ok(Vec::new());
    }
    let mut input = Vec::new();
    for r in rels {
        input.extend_from_slice(r.to_string_lossy().as_bytes());
        input.push(b'\n');
    }
    let mut c = git.command();
    c.current_dir(plain(dir))
        .args(["hash-object", "--no-filters", "--stdin-paths"]);
    let out = run_stdin(c, &input)?;
    Ok(String::from_utf8_lossy(&out)
        .lines()
        .map(str::to_owned)
        .collect())
}

/// worktree `wt` 里、`.worktreeinclude`（主 checkout 的那份）管着的本地文件中，新建之后改过的或
/// 新加的（最多 `limit` 个）。这些文件被 git 忽略，`git worktree remove` 会不声不响地删掉它们——
/// 删除前要让用户知道（S3c 审查 I4）。
///
/// `copied`：新建时复制过来的文件 → 当时的内容哈希（`hash_files`）。有它就和它比（主 checkout 里的
/// 文件之后再变也不算这边改过）；没有（不是 Berth 建的 worktree）就和主 checkout 里现在的内容比。
pub fn changed_local_files(
    git: &Git,
    main: &Path,
    wt: &Path,
    copied: Option<&std::collections::BTreeMap<String, String>>,
    limit: usize,
    except: &[String],
) -> Result<Vec<String>, GitError> {
    let mut rels = candidates(git, &main.join(".worktreeinclude"), wt, except)?;
    rels.truncate(INCLUDE_MAX_ENTRIES);
    let mut out = Vec::new();
    match copied {
        Some(copied) => {
            let hashes = hash_files(git, wt, &rels)?;
            for (rel, hash) in rels.iter().zip(hashes) {
                let name = rel.to_string_lossy().into_owned();
                if copied.get(&name) != Some(&hash) {
                    out.push(name);
                    if out.len() >= limit {
                        break;
                    }
                }
            }
        }
        None => {
            for rel in rels {
                if !same_content(&wt.join(&rel), &main.join(&rel)) {
                    out.push(rel.to_string_lossy().into_owned());
                    if out.len() >= limit {
                        break;
                    }
                }
            }
        }
    }
    Ok(out)
}

/// 照计划复制到 `dst`（新 worktree 的根）；已存在的不覆盖。每复制一个调用一次 `progress(已处理数)`。
/// 返回实际复制了的。
pub fn copy_included(
    main: &Path,
    dst: &Path,
    plan: &IncludePlan,
    progress: &mut dyn FnMut(usize),
) -> std::io::Result<Vec<PathBuf>> {
    let mut copied = Vec::new();
    for (i, rel) in plan.files.iter().enumerate() {
        // 目标 worktree 中途被删掉了：停下，别把目录又建回来。
        if !dst.is_dir() {
            break;
        }
        let from = main.join(rel);
        let to = dst.join(rel);
        if std::fs::symlink_metadata(&to).is_ok() {
            progress(i + 1);
            continue;
        }
        let Ok(meta) = std::fs::symlink_metadata(&from) else {
            progress(i + 1);
            continue;
        };
        if let Some(parent) = to.parent() {
            std::fs::create_dir_all(parent)?;
        }
        if meta.file_type().is_symlink() {
            #[cfg(unix)]
            {
                let target = std::fs::read_link(&from)?;
                std::os::unix::fs::symlink(target, &to)?;
                copied.push(rel.clone());
            }
        } else if meta.is_file() {
            // 先写到旁边的临时文件再改名：复制到一半被打断，不会留下一个残缺的文件让下次以为复制过了。
            let mut tmp = to.clone().into_os_string();
            tmp.push(".berth-copying");
            let tmp = PathBuf::from(tmp);
            // `fs::copy` 也复制权限位
            std::fs::copy(&from, &tmp)?;
            std::fs::rename(&tmp, &to)?;
            copied.push(rel.clone());
        }
        progress(i + 1);
    }
    Ok(copied)
}

/// 把主 checkout 里的目录 `dir` 链接到新 worktree 的同一位置（规格 5.3 第 5 步）。
/// 只接受已存在、被 git 忽略的目录；目标已存在时不动它。
pub fn link_shared(git: &Git, main: &Path, dst: &Path, dir: &str) -> Result<(), String> {
    let (src, to) = ends(git, main, dst, dir)?;
    link_dir(&src, &to).map_err(|e| tr!("{dir}：{e}", dir = dir, e = e))
}

/// `shared_dirs`、`clone_dirs` 的一项（仓库里的人写的）：主 checkout 里的源目录、新 worktree 里的目标。
/// 两头都不许经过符号链接（提交进去的 `x -> ../..` 能把读、写都带出仓库），源要被 git 忽略
///（没被忽略的会变成新 worktree 里能提交上去的未跟踪文件），目标还不存在、它所在的 worktree 还在。
fn ends(git: &Git, main: &Path, dst: &Path, dir: &str) -> Result<(PathBuf, PathBuf), String> {
    let p = Path::new(dir);
    let plain_rel = !dir.is_empty() && p.components().all(|c| matches!(c, Component::Normal(_)));
    if !plain_rel {
        return Err(tr!("{dir}：只接受仓库里的相对路径", dir = dir));
    }
    // 每一级都看：不跟着符号链接走。
    let real_dirs = |root: &Path, upto: usize| {
        let parts: Vec<_> = p.components().collect();
        (1..=upto.min(parts.len())).all(|n| {
            let at = root.join(parts[..n].iter().collect::<PathBuf>());
            std::fs::symlink_metadata(&at).is_ok_and(|m| m.is_dir())
        })
    };
    let depth = p.components().count();
    if !real_dirs(main, depth) {
        return Err(tr!(
            "{dir}：主 checkout 里没有这个目录（或者路径上有符号链接）",
            dir = dir
        ));
    }
    let mut c = git.command();
    c.current_dir(plain(main))
        .args(["check-ignore", "-q", "--no-index", dir]);
    if run(c).is_err() {
        return Err(tr!("{dir}：没有被 git 忽略，不处理", dir = dir));
    }
    // worktree 中途被删掉了：别把目录又建回来。
    if !std::fs::symlink_metadata(dst).is_ok_and(|m| m.is_dir()) {
        return Err(tr!("{dir}：新 worktree 已经不在了", dir = dir));
    }
    let to = dst.join(dir);
    if std::fs::symlink_metadata(&to).is_ok() {
        return Err(tr!("{dir}：新 worktree 里已经有了", dir = dir));
    }
    // 目标那一侧已有的各级也不能是符号链接；缺的建出来。
    let parts: Vec<_> = p.components().collect();
    for n in 1..depth {
        let at = dst.join(parts[..n].iter().collect::<PathBuf>());
        match std::fs::symlink_metadata(&at) {
            Ok(m) if m.is_dir() => {}
            Ok(_) => return Err(tr!("{dir}：新 worktree 里的路径上有符号链接", dir = dir)),
            Err(_) => std::fs::create_dir(&at).map_err(|e| tr!("{dir}：{e}", dir = dir, e = e))?,
        }
    }
    Ok((main.join(dir), to))
}

/// 把主 checkout 里的 `dir`（`clone_dirs`）写时复制到新 worktree：不占空间、几乎不花时间。
/// 文件系统不支持就跳过（Err 是给用户看的原因），绝不退化成普通复制——几 GB 的 `node_modules` 实打实复制一遍，
/// 比重新安装还慢。
pub fn clone_dir(git: &Git, main: &Path, dst: &Path, dir: &str) -> Result<(), String> {
    let (src, to) = ends(git, main, dst, dir)?;
    let skipped = |why: &str| {
        tr!(
            "{dir} 没有克隆（{why}），在 setup 里写安装命令",
            dir = dir,
            why = why
        )
    };
    match cow::clone_tree(&src, &to) {
        Ok(()) => Ok(()),
        Err(cow::Error::Unsupported) => Err(skipped(tr!("这个文件系统不支持写时复制"))),
        Err(cow::Error::Io(e)) => Err(skipped(&e.to_string())),
    }
}

mod cow {
    use std::path::Path;

    pub enum Error {
        /// 不支持写时复制（跨卷、ext4、Windows）：什么都没留下。
        Unsupported,
        Io(std::io::Error),
    }

    impl From<std::io::Error> for Error {
        fn from(e: std::io::Error) -> Error {
            Error::Io(e)
        }
    }

    /// macOS：`clonefile` 一次克隆整个目录。
    #[cfg(target_os = "macos")]
    pub fn clone_tree(src: &Path, to: &Path) -> Result<(), Error> {
        use std::ffi::CString;
        use std::os::unix::ffi::OsStrExt;
        let c = |p: &Path| CString::new(p.as_os_str().as_bytes()).map_err(std::io::Error::other);
        let (from, dest) = (c(src)?, c(to)?);
        // SAFETY: 两个都是以 NUL 结尾的路径；`CLONE_NOFOLLOW` = 1：符号链接克隆它自己。
        if unsafe { libc::clonefile(from.as_ptr(), dest.as_ptr(), 1) } == 0 {
            return Ok(());
        }
        let e = std::io::Error::last_os_error();
        match e.raw_os_error() {
            Some(libc::EXDEV | libc::ENOTSUP) => Err(Error::Unsupported),
            _ => Err(Error::Io(e)),
        }
    }

    /// Linux：逐个文件 `FICLONE`（btrfs、XFS、bcachefs）。第一个文件就不行（ext4）时什么都不留。
    #[cfg(target_os = "linux")]
    pub fn clone_tree(src: &Path, to: &Path) -> Result<(), Error> {
        // 先克隆到旁边，全做完再改名：中途 daemon 没了，不会留下半个目录让下次以为克隆过了。
        let mut staging = to.as_os_str().to_owned();
        staging.push(".berth-cloning");
        let staging = std::path::PathBuf::from(staging);
        // 上次没做完留下的（名字是我们起的）。
        let _ = std::fs::remove_dir_all(&staging);
        std::fs::create_dir(&staging)?;
        let mut tried = false;
        let done =
            walk(src, &staging, &mut tried).and_then(|()| Ok(std::fs::rename(&staging, to)?));
        if done.is_err() {
            let _ = std::fs::remove_dir_all(&staging);
        }
        done
    }

    #[cfg(target_os = "linux")]
    fn walk(src: &Path, to: &Path, tried: &mut bool) -> Result<(), Error> {
        use std::os::fd::AsRawFd;
        /// `_IOW(0x94, 9, int)`
        const FICLONE: libc::c_ulong = 0x4004_9409;
        for entry in std::fs::read_dir(src)? {
            let entry = entry?;
            let (from, dest) = (entry.path(), to.join(entry.file_name()));
            let kind = entry.file_type()?;
            if kind.is_dir() {
                std::fs::create_dir(&dest)?;
                walk(&from, &dest, tried)?;
            } else if kind.is_symlink() {
                std::os::unix::fs::symlink(std::fs::read_link(&from)?, &dest)?;
            } else if kind.is_file() {
                let input = std::fs::File::open(&from)?;
                let output = std::fs::File::create(&dest)?;
                // SAFETY: 两个都是打开着的文件描述符。
                let rc =
                    unsafe { libc::ioctl(output.as_raw_fd(), FICLONE as _, input.as_raw_fd()) };
                if rc != 0 {
                    let e = std::io::Error::last_os_error();
                    let unsupported = matches!(
                        e.raw_os_error(),
                        Some(libc::EOPNOTSUPP | libc::EXDEV | libc::EINVAL | libc::ENOTTY)
                    );
                    return Err(match unsupported && !*tried {
                        true => Error::Unsupported,
                        false => Error::Io(e),
                    });
                }
                *tried = true;
                output.set_permissions(input.metadata()?.permissions())?;
            }
        }
        Ok(())
    }

    /// Windows：逐个文件块克隆（ReFS、Dev Drive）。NTFS 上第一个文件就不行：什么都不留。待 Windows 实机验收。
    #[cfg(windows)]
    pub fn clone_tree(src: &Path, to: &Path) -> Result<(), Error> {
        let mut staging = to.as_os_str().to_owned();
        staging.push(".berth-cloning");
        let staging = std::path::PathBuf::from(staging);
        let _ = std::fs::remove_dir_all(&staging);
        std::fs::create_dir(&staging)?;
        let mut tried = false;
        let done =
            walk(src, &staging, &mut tried).and_then(|()| Ok(std::fs::rename(&staging, to)?));
        if done.is_err() {
            let _ = std::fs::remove_dir_all(&staging);
        }
        done
    }

    #[cfg(windows)]
    fn walk(src: &Path, to: &Path, tried: &mut bool) -> Result<(), Error> {
        for entry in std::fs::read_dir(src)? {
            let entry = entry?;
            let (from, dest) = (entry.path(), to.join(entry.file_name()));
            let kind = entry.file_type()?;
            if kind.is_dir() {
                std::fs::create_dir(&dest)?;
                walk(&from, &dest, tried)?;
            } else if kind.is_file() {
                if super::refs::clone_file(&from, &dest).is_err() {
                    // 第一个文件就不行（NTFS、跨卷、哪里对不上）：当不支持，什么都不留；
                    // 已经克隆成了一些、个别文件不行：这一个照普通的复制。
                    if !*tried {
                        return Err(Error::Unsupported);
                    }
                    let _ = std::fs::remove_file(&dest);
                    std::fs::copy(&from, &dest)?;
                }
                *tried = true;
            } else {
                // 符号链接：建它要特权，克隆不了就当不支持（交给调用方用别的办法）。
                return Err(if *tried {
                    Error::Io(std::io::Error::other("symlink in a cloned tree"))
                } else {
                    Error::Unsupported
                });
            }
        }
        Ok(())
    }

    #[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
    pub fn clone_tree(_src: &Path, _to: &Path) -> Result<(), Error> {
        Err(Error::Unsupported)
    }
}

#[cfg(unix)]
fn link_dir(src: &Path, to: &Path) -> std::io::Result<()> {
    std::os::unix::fs::symlink(src, to)
}

#[cfg(windows)]
fn link_dir(src: &Path, to: &Path) -> std::io::Result<()> {
    // 先试 junction（不需要特权），再试目录符号链接（需要开发者模式或管理员）。
    let ok = std::process::Command::new("cmd")
        .args(["/C", "mklink", "/J"])
        .arg(to)
        .arg(src)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|s| s.success());
    if ok {
        return Ok(());
    }
    std::os::windows::fs::symlink_dir(src, to)
}

#[cfg(not(any(unix, windows)))]
fn link_dir(_src: &Path, _to: &Path) -> std::io::Result<()> {
    Err(std::io::Error::other(tr!("这个平台不支持链接")))
}

/// ReFS 的块克隆（`FSCTL_DUPLICATE_EXTENTS_TO_FILE`）。
#[cfg(windows)]
mod refs {
    use std::os::windows::io::AsRawHandle;
    use std::path::Path;
    use windows_sys::Win32::Foundation::HANDLE;
    use windows_sys::Win32::Storage::FileSystem::GetVolumeInformationByHandleW;
    use windows_sys::Win32::System::IO::DeviceIoControl;

    const FSCTL_DUPLICATE_EXTENTS_TO_FILE: u32 = 0x0009_8344;
    const FSCTL_GET_INTEGRITY_INFORMATION: u32 = 0x0009_027C;
    const FSCTL_SET_INTEGRITY_INFORMATION: u32 = 0x0009_C280;
    const FSCTL_SET_SPARSE: u32 = 0x0009_00C4;
    const FILE_ATTRIBUTE_SPARSE_FILE: u32 = 0x0200;
    const FILE_SUPPORTS_BLOCK_REFCOUNTING: u32 = 0x0800_0000;
    /// 一次最多克隆这么多（要小于 4 GiB、是簇的整数倍）。
    const CHUNK: u64 = 1 << 30;

    #[repr(C)]
    struct Duplicate {
        file: HANDLE,
        source_offset: i64,
        target_offset: i64,
        byte_count: i64,
    }

    #[repr(C)]
    #[derive(Default)]
    struct Integrity {
        checksum_algorithm: u16,
        reserved: u16,
        flags: u32,
        checksum_chunk_size: u32,
        cluster_size: u32,
    }

    pub fn clone_file(from: &Path, to: &Path) -> std::io::Result<()> {
        let input = std::fs::File::open(from)?;
        let h = input.as_raw_handle() as HANDLE;
        let mut flags = 0u32;
        // SAFETY: 句柄有效；不要的输出给空指针、长度 0。
        let ok = unsafe {
            GetVolumeInformationByHandleW(
                h,
                std::ptr::null_mut(),
                0,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                &mut flags,
                std::ptr::null_mut(),
                0,
            )
        };
        if ok == 0 || flags & FILE_SUPPORTS_BLOCK_REFCOUNTING == 0 {
            return Err(std::io::ErrorKind::Unsupported.into());
        }
        let len = input.metadata()?.len();
        let output = std::fs::File::create(to)?;
        if len > 0 {
            let mut info = Integrity::default();
            let mut got = 0u32;
            // SAFETY: 输出缓冲与长度描述同一个结构体。
            let ok = unsafe {
                DeviceIoControl(
                    h,
                    FSCTL_GET_INTEGRITY_INFORMATION,
                    std::ptr::null(),
                    0,
                    &mut info as *mut _ as *mut core::ffi::c_void,
                    size_of::<Integrity>() as u32,
                    &mut got,
                    std::ptr::null_mut(),
                )
            };
            if ok == 0 {
                return Err(std::io::Error::last_os_error());
            }
            let cluster = u64::from(info.cluster_size.max(4096));
            let out = output.as_raw_handle() as HANDLE;
            // 目标要与源一样：稀疏文件、完整性流的设置（不一样时块克隆会失败）。
            use std::os::windows::fs::MetadataExt;
            if input.metadata()?.file_attributes() & FILE_ATTRIBUTE_SPARSE_FILE != 0 {
                // SAFETY: 没有输入输出缓冲；句柄有效。
                let ok = unsafe {
                    DeviceIoControl(
                        out,
                        FSCTL_SET_SPARSE,
                        std::ptr::null(),
                        0,
                        std::ptr::null_mut(),
                        0,
                        &mut got,
                        std::ptr::null_mut(),
                    )
                };
                if ok == 0 {
                    return Err(std::io::Error::last_os_error());
                }
            }
            let set = [u32::from(info.checksum_algorithm), info.flags];
            // SAFETY: 输入缓冲是 FSCTL_SET_INTEGRITY_INFORMATION_BUFFER 的样子（算法 u16 + 保留 u16、标志 u32）。
            let ok = unsafe {
                DeviceIoControl(
                    out,
                    FSCTL_SET_INTEGRITY_INFORMATION,
                    set.as_ptr() as *const core::ffi::c_void,
                    8,
                    std::ptr::null_mut(),
                    0,
                    &mut got,
                    std::ptr::null_mut(),
                )
            };
            if ok == 0 {
                return Err(std::io::Error::last_os_error());
            }
            output.set_len(len)?;
            // 最后一段按簇向上取整（目标已经设好长度，超出文件尾的部分不算）。
            let total = len.div_ceil(cluster) * cluster;
            let mut at = 0u64;
            while at < total {
                let n = (total - at).min(CHUNK);
                let d = Duplicate {
                    file: h,
                    source_offset: at as i64,
                    target_offset: at as i64,
                    byte_count: n as i64,
                };
                // SAFETY: 输入缓冲与长度描述同一个结构体；两个句柄都有效。
                let ok = unsafe {
                    DeviceIoControl(
                        output.as_raw_handle() as HANDLE,
                        FSCTL_DUPLICATE_EXTENTS_TO_FILE,
                        &d as *const _ as *const core::ffi::c_void,
                        size_of::<Duplicate>() as u32,
                        std::ptr::null_mut(),
                        0,
                        &mut got,
                        std::ptr::null_mut(),
                    )
                };
                if ok == 0 {
                    return Err(std::io::Error::last_os_error());
                }
                at += n;
            }
        }
        output.set_permissions(input.metadata()?.permissions())?;
        Ok(())
    }
}
