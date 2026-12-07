//! 持有进程的本地套接字：Unix 为私有目录下的 UDS 文件，Windows 为 Named Pipe。
//! 对端身份校验（Unix）与 Named Pipe DACL（Windows）：docs/03 第 6 节、S1 规格第 7 节。

use interprocess::local_socket::Name;
#[cfg(unix)]
use interprocess::local_socket::{GenericFilePath, ToFsName};
#[cfg(windows)]
use interprocess::local_socket::{GenericNamespaced, ToNsName};
use std::io;
#[cfg(unix)]
use std::path::{Path, PathBuf};

/// 对端是否与本进程同一用户：接受连接之后、读任何帧之前调用（macOS 取 `getpeereid`，
/// Linux 取 `SO_PEERCRED`）。取不到凭据、取不到 uid、uid 不同都算不通过。
#[cfg(unix)]
pub fn peer_uid_ok(creds: io::Result<interprocess::local_socket::PeerCreds>) -> bool {
    let me = rustix::process::geteuid().as_raw();
    match creds {
        Ok(c) => c.euid() == Some(me),
        Err(_) => false,
    }
}

/// 当前进程用户的 SID 字符串（`S-1-5-21-…`）。
#[cfg(windows)]
pub fn current_user_sid() -> io::Result<String> {
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, LocalFree};
    use windows_sys::Win32::Security::Authorization::ConvertSidToStringSidW;
    use windows_sys::Win32::Security::{GetTokenInformation, TOKEN_QUERY, TOKEN_USER, TokenUser};
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    // SAFETY: 句柄与缓冲区都由本函数持有并在返回前释放；长度如实传入。
    unsafe {
        let mut token: HANDLE = std::ptr::null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return Err(io::Error::last_os_error());
        }
        let mut len = 0u32;
        GetTokenInformation(token, TokenUser, std::ptr::null_mut(), 0, &mut len);
        // u64 对齐的缓冲区：TOKEN_USER 里有指针。
        let mut buf = vec![0u64; (len as usize).div_ceil(8)];
        let ok = GetTokenInformation(token, TokenUser, buf.as_mut_ptr().cast(), len, &mut len);
        let err = io::Error::last_os_error();
        CloseHandle(token);
        if ok == 0 {
            return Err(err);
        }
        let user = &*(buf.as_ptr() as *const TOKEN_USER);
        let mut wide: *mut u16 = std::ptr::null_mut();
        if ConvertSidToStringSidW(user.User.Sid, &mut wide) == 0 {
            return Err(io::Error::last_os_error());
        }
        let n = (0..).take_while(|&i| *wide.add(i) != 0).count();
        let sid = String::from_utf16_lossy(std::slice::from_raw_parts(wide, n));
        LocalFree(wide.cast());
        Ok(sid)
    }
}

/// 管道的安全描述符（SDDL）：受保护的 DACL，只给当前用户完全访问；
/// 管理员、SYSTEM 与其他用户都没有条目（S1 规格第 7 节第 1 项）。
#[cfg(windows)]
pub fn pipe_sddl() -> io::Result<String> {
    Ok(format!("D:P(A;;GA;;;{})", current_user_sid()?))
}

/// [`pipe_sddl`] 对应的安全描述符，给 `ListenerOptionsExt::security_descriptor`。
/// 取不到时返回错误：调用方不能退回默认描述符（所有人可连）。
#[cfg(windows)]
pub fn pipe_security()
-> io::Result<interprocess::os::windows::security_descriptor::SecurityDescriptor> {
    let sddl =
        widestring::U16CString::from_str(pipe_sddl()?).map_err(|e| invalid(e.to_string()))?;
    interprocess::os::windows::security_descriptor::SecurityDescriptor::deserialize(&sddl)
}

fn invalid(msg: String) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, msg)
}

/// 把套接字名字（Unix：文件路径；Windows：管道名）转成 interprocess 的 `Name`。
pub fn to_name(socket: &str) -> io::Result<Name<'_>> {
    #[cfg(unix)]
    {
        check_path_len(socket)?;
        socket.to_fs_name::<GenericFilePath>()
    }
    #[cfg(windows)]
    {
        socket.to_ns_name::<GenericNamespaced>()
    }
}

/// 套接字 id 只能由 1–64 个 `[A-Za-z0-9_-]` 组成：它会成为文件名或管道名的一部分。
pub fn validate_id(id: &str) -> io::Result<()> {
    let ok = (1..=64).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-');
    if ok {
        Ok(())
    } else {
        Err(invalid(format!(
            "invalid socket id {id:?}: expected 1-64 characters of [A-Za-z0-9_-]"
        )))
    }
}

/// id 对应的默认套接字：Unix 为 `<私有目录>/<id>.sock`，Windows 为管道名 `berth-pty-<id>`。
pub fn default_socket(id: &str) -> io::Result<String> {
    #[cfg(unix)]
    {
        socket_in(&default_dir(), id)
    }
    #[cfg(windows)]
    {
        validate_id(id)?;
        Ok(format!("berth-pty-{id}"))
    }
}

/// 默认的套接字目录：Linux 上 `$XDG_RUNTIME_DIR` 指向一个存在的目录时用 `$XDG_RUNTIME_DIR/berth`，
/// 否则（以及 macOS 上）是 `<临时目录>/berth-<uid>`。
#[cfg(unix)]
pub fn default_dir() -> PathBuf {
    if cfg!(target_os = "linux")
        && let Some(runtime) = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from)
        && runtime.is_absolute()
        && runtime.is_dir()
    {
        return runtime.join("berth");
    }
    let uid = rustix::process::getuid().as_raw();
    std::env::temp_dir().join(format!("berth-{uid}"))
}

/// `dir` 下 id 对应的套接字路径。`dir` 不存在时以 0700 创建；已存在时必须是一个属于当前用户、
/// 组和其他人都没有任何权限的真实目录（不是符号链接），否则拒绝。
#[cfg(unix)]
pub fn socket_in(dir: &Path, id: &str) -> io::Result<String> {
    validate_id(id)?;
    ensure_private_dir(dir)?;
    let path = dir
        .join(format!("{id}.sock"))
        .into_os_string()
        .into_string()
        .map_err(|p| invalid(format!("socket path {p:?} is not valid UTF-8")))?;
    check_path_len(&path)?;
    Ok(path)
}

#[cfg(unix)]
fn ensure_private_dir(dir: &Path) -> io::Result<()> {
    use std::os::unix::fs::{DirBuilderExt, MetadataExt};
    match std::fs::DirBuilder::new().mode(0o700).create(dir) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(e),
    }
    let refuse = |why: &str| {
        let msg = format!("refusing to use socket directory {}: {why}", dir.display());
        Err(io::Error::new(io::ErrorKind::PermissionDenied, msg))
    };
    // symlink_metadata 不跟随符号链接：别人预先放在这里的链接会被当场认出来。
    let meta = std::fs::symlink_metadata(dir)?;
    if !meta.file_type().is_dir() {
        return refuse("it is not a directory (a symlink or a file is in its place)");
    }
    if meta.uid() != rustix::process::getuid().as_raw() {
        return refuse("it is owned by another user");
    }
    if meta.mode() & 0o077 != 0 {
        return refuse("it is accessible to group or others (expected mode 0700)");
    }
    Ok(())
}

/// UDS 路径要放进 `sockaddr_un.sun_path`（macOS 104 字节、Linux 108 字节，含结尾的 NUL）。
#[cfg(unix)]
fn check_path_len(path: &str) -> io::Result<()> {
    let capacity =
        size_of::<libc::sockaddr_un>() - std::mem::offset_of!(libc::sockaddr_un, sun_path);
    if path.len() >= capacity {
        return Err(invalid(format!(
            "socket path is {} bytes, the limit on this platform is {}: {path}",
            path.len(),
            capacity - 1
        )));
    }
    Ok(())
}
