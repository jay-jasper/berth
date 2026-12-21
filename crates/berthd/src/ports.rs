//! 本机正在监听的 TCP 端口与监听它的进程（S6d 规格 5.1）。读不到的进程（别的用户的）跳过。

use std::net::IpAddr;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Listener {
    pub pid: u32,
    pub port: u16,
    pub addr: IpAddr,
}

/// 本机所有正在监听的 TCP socket（同一个进程、端口、地址只出现一次）。
pub fn listeners() -> Vec<Listener> {
    let mut out = platform::listeners();
    out.sort_by_key(|l| (l.pid, l.port, l.addr));
    out.dedup();
    out
}

/// 全部进程。
#[cfg(target_os = "macos")]
pub(crate) use platform::{fds, pids};

#[cfg(target_os = "macos")]
mod platform {
    use super::Listener;
    use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

    // `sys/proc_info.h`：`proc_pidfdinfo(PROC_PIDFDSOCKETINFO)` 写满的是 `struct socket_fdinfo`（792 字节）。
    // libc 没有这个结构；只用到几个字段，按偏移读。偏移由测试（监听一个真的端口）核对。
    const PROC_PIDFDSOCKETINFO: libc::c_int = 3;
    const SOCKET_FDINFO_SIZE: usize = 792;
    /// `socket_info` 在 `socket_fdinfo` 里的起点（前面是 24 字节的 `proc_fileinfo`）。
    const PSI: usize = 24;
    const SOI_KIND: usize = PSI + 232;
    /// `soi_proto` 联合体（TCP 时是 `tcp_sockinfo`，开头是 `in_sockinfo`）。
    const PROTO: usize = PSI + 240;
    const INSI_LPORT: usize = PROTO + 4;
    const INSI_VFLAG: usize = PROTO + 24;
    const INSI_LADDR: usize = PROTO + 48;
    const TCPSI_STATE: usize = PROTO + 80;
    const SOCKINFO_TCP: i32 = 2;
    const TSI_S_LISTEN: i32 = 1;
    const INI_IPV4: u8 = 1;
    const INI_IPV6: u8 = 2;

    fn i32_at(b: &[u8], at: usize) -> i32 {
        i32::from_ne_bytes(b[at..at + 4].try_into().expect("4 bytes"))
    }

    pub fn pids() -> Vec<libc::pid_t> {
        // SAFETY: 空缓冲只问个数。
        let n = unsafe { libc::proc_listallpids(std::ptr::null_mut(), 0) };
        if n <= 0 {
            return Vec::new();
        }
        // 多留一些：两次调用之间可能又起了进程。
        let mut buf = vec![0 as libc::pid_t; n as usize + 64];
        let size = (buf.len() * size_of::<libc::pid_t>()) as libc::c_int;
        // SAFETY: 缓冲区大小如实传入。
        let n = unsafe { libc::proc_listallpids(buf.as_mut_ptr().cast(), size) };
        buf.truncate(n.max(0) as usize);
        buf
    }

    pub fn fds(pid: libc::pid_t) -> Vec<libc::proc_fdinfo> {
        // SAFETY: 空缓冲只问要多大。
        let size =
            unsafe { libc::proc_pidinfo(pid, libc::PROC_PIDLISTFDS, 0, std::ptr::null_mut(), 0) };
        if size <= 0 {
            return Vec::new();
        }
        let n = size as usize / size_of::<libc::proc_fdinfo>() + 16;
        let mut buf: Vec<libc::proc_fdinfo> = Vec::with_capacity(n);
        let bytes = (n * size_of::<libc::proc_fdinfo>()) as libc::c_int;
        // SAFETY: 缓冲区大小如实传入；只读进程信息。
        let got = unsafe {
            libc::proc_pidinfo(
                pid,
                libc::PROC_PIDLISTFDS,
                0,
                buf.as_mut_ptr().cast(),
                bytes,
            )
        };
        if got <= 0 {
            return Vec::new();
        }
        // SAFETY: proc_pidinfo 写了 `got` 字节，都是完整的 proc_fdinfo。
        unsafe { buf.set_len(got as usize / size_of::<libc::proc_fdinfo>()) };
        buf
    }

    fn socket(pid: libc::pid_t, fd: i32) -> Option<(u16, IpAddr)> {
        // u64 对齐：结构里有 8 字节的字段。
        let mut buf = [0u64; SOCKET_FDINFO_SIZE / 8];
        // SAFETY: 缓冲区大小如实传入；只读进程信息。
        let n = unsafe {
            libc::proc_pidfdinfo(
                pid,
                fd,
                PROC_PIDFDSOCKETINFO,
                buf.as_mut_ptr().cast(),
                SOCKET_FDINFO_SIZE as libc::c_int,
            )
        };
        if n as usize != SOCKET_FDINFO_SIZE {
            return None;
        }
        // SAFETY: 读 u64 数组的字节表示。
        let b: &[u8] =
            unsafe { std::slice::from_raw_parts(buf.as_ptr().cast(), SOCKET_FDINFO_SIZE) };
        if i32_at(b, SOI_KIND) != SOCKINFO_TCP || i32_at(b, TCPSI_STATE) != TSI_S_LISTEN {
            return None;
        }
        // 端口按网络字节序存在一个 int 的低 16 位里。
        let port = u16::from_be(i32_at(b, INSI_LPORT) as u16);
        let addr = match b[INSI_VFLAG] {
            v if v & INI_IPV6 != 0 => {
                let raw: [u8; 16] = b[INSI_LADDR..INSI_LADDR + 16].try_into().ok()?;
                IpAddr::V6(Ipv6Addr::from(raw))
            }
            v if v & INI_IPV4 != 0 => {
                let raw: [u8; 4] = b[INSI_LADDR + 12..INSI_LADDR + 16].try_into().ok()?;
                IpAddr::V4(Ipv4Addr::from(raw))
            }
            _ => return None,
        };
        Some((port, addr))
    }

    pub fn listeners() -> Vec<Listener> {
        let mut out = Vec::new();
        for pid in pids().into_iter().filter(|p| *p > 0) {
            for fd in fds(pid) {
                if fd.proc_fdtype as libc::c_int != libc::PROX_FDTYPE_SOCKET {
                    continue;
                }
                if let Some((port, addr)) = socket(pid, fd.proc_fd) {
                    out.push(Listener {
                        pid: pid as u32,
                        port,
                        addr,
                    });
                }
            }
        }
        out
    }
}

#[cfg(target_os = "linux")]
mod platform {
    use super::Listener;
    use std::collections::HashMap;
    use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

    /// `/proc/net/tcp{,6}` 里状态是 LISTEN（`0A`）的：inode → (端口, 地址)。
    fn table(path: &str, v6: bool, out: &mut HashMap<u64, (u16, IpAddr)>) {
        let Ok(text) = std::fs::read_to_string(path) else {
            return;
        };
        for line in text.lines().skip(1) {
            let f: Vec<&str> = line.split_whitespace().collect();
            if f.len() < 10 || f[3] != "0A" {
                continue;
            }
            let Some((addr, port)) = f[1].split_once(':') else {
                continue;
            };
            let (Ok(port), Ok(inode)) = (u16::from_str_radix(port, 16), f[9].parse::<u64>()) else {
                continue;
            };
            if let Some(addr) = parse_addr(addr, v6) {
                out.insert(inode, (port, addr));
            }
        }
    }

    /// 内核按 32 位一组、本机字节序写成十六进制。
    pub(super) fn parse_addr(hex: &str, v6: bool) -> Option<IpAddr> {
        let words: Vec<u32> = (0..hex.len() / 8)
            .map(|i| u32::from_str_radix(&hex[i * 8..i * 8 + 8], 16))
            .collect::<Result<_, _>>()
            .ok()?;
        let bytes: Vec<u8> = words.iter().flat_map(|w| w.to_ne_bytes()).collect();
        match (v6, bytes.len()) {
            (false, 4) => Some(IpAddr::V4(Ipv4Addr::new(
                bytes[0], bytes[1], bytes[2], bytes[3],
            ))),
            (true, 16) => {
                let raw: [u8; 16] = bytes.try_into().ok()?;
                Some(IpAddr::V6(Ipv6Addr::from(raw)))
            }
            _ => None,
        }
    }

    pub fn listeners() -> Vec<Listener> {
        let mut inodes = HashMap::new();
        table("/proc/net/tcp", false, &mut inodes);
        table("/proc/net/tcp6", true, &mut inodes);
        if inodes.is_empty() {
            return Vec::new();
        }
        let mut out = Vec::new();
        let Ok(dir) = std::fs::read_dir("/proc") else {
            return out;
        };
        for entry in dir.flatten() {
            let Some(pid) = entry
                .file_name()
                .to_str()
                .and_then(|s| s.parse::<u32>().ok())
            else {
                continue;
            };
            let Ok(fds) = std::fs::read_dir(entry.path().join("fd")) else {
                continue;
            };
            for fd in fds.flatten() {
                let Ok(link) = std::fs::read_link(fd.path()) else {
                    continue;
                };
                let link = link.to_string_lossy();
                let Some(inode) = link
                    .strip_prefix("socket:[")
                    .and_then(|s| s.strip_suffix(']'))
                    .and_then(|s| s.parse::<u64>().ok())
                else {
                    continue;
                };
                if let Some((port, addr)) = inodes.get(&inode) {
                    out.push(Listener {
                        pid,
                        port: *port,
                        addr: *addr,
                    });
                }
            }
        }
        out
    }
}

#[cfg(windows)]
mod platform {
    use super::Listener;
    use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
    use windows_sys::Win32::NetworkManagement::IpHelper::{
        GetExtendedTcpTable, MIB_TCP6ROW_OWNER_PID, MIB_TCPROW_OWNER_PID,
        TCP_TABLE_OWNER_PID_LISTENER,
    };

    const AF_INET: u32 = 2;
    const AF_INET6: u32 = 23;

    /// 一张表的原始字节（开头 4 字节是行数，后面是行）。
    fn raw(family: u32) -> Option<Vec<u32>> {
        let mut size = 0u32;
        for _ in 0..4 {
            let mut buf = vec![0u32; (size as usize).div_ceil(4).max(1)];
            // SAFETY: 缓冲区大小如实传入；不够时返回需要的大小。
            let r = unsafe {
                GetExtendedTcpTable(
                    buf.as_mut_ptr().cast(),
                    &mut size,
                    0,
                    family,
                    TCP_TABLE_OWNER_PID_LISTENER,
                    0,
                )
            };
            // ERROR_INSUFFICIENT_BUFFER：按新的大小再来（两次之间表可能又变大了）。
            match r {
                0 => return Some(buf),
                122 => continue,
                _ => return None,
            }
        }
        None
    }

    /// `T` 是一行的结构；第一项（`dwNumEntries`）之后紧跟着行。
    fn rows<T: Copy>(buf: &[u32]) -> Vec<T> {
        let n = buf[0] as usize;
        let start = buf.as_ptr().cast::<u8>().wrapping_add(4).cast::<T>();
        let cap = (buf.len() * 4 - 4) / size_of::<T>();
        // SAFETY: 行在缓冲区里（个数不超过缓冲区放得下的）；按值读，不要求对齐。
        (0..n.min(cap))
            .map(|i| unsafe { start.add(i).read_unaligned() })
            .collect()
    }

    /// 端口按网络字节序存在低 16 位。
    fn port(p: u32) -> u16 {
        u16::from_be(p as u16)
    }

    pub fn listeners() -> Vec<Listener> {
        let mut out = Vec::new();
        if let Some(buf) = raw(AF_INET) {
            for r in rows::<MIB_TCPROW_OWNER_PID>(&buf) {
                out.push(Listener {
                    pid: r.dwOwningPid,
                    port: port(r.dwLocalPort),
                    addr: IpAddr::V4(Ipv4Addr::from(r.dwLocalAddr.to_ne_bytes())),
                });
            }
        }
        if let Some(buf) = raw(AF_INET6) {
            for r in rows::<MIB_TCP6ROW_OWNER_PID>(&buf) {
                out.push(Listener {
                    pid: r.dwOwningPid,
                    port: port(r.dwLocalPort),
                    addr: IpAddr::V6(Ipv6Addr::from(r.ucLocalAddr)),
                });
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_listening_socket_of_ours_is_found() {
        let v4 = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = v4.local_addr().unwrap().port();
        let me = std::process::id();
        let found = listeners();
        assert!(
            found.iter().any(|l| l.pid == me
                && l.port == port
                && l.addr == "127.0.0.1".parse::<IpAddr>().unwrap()),
            "{port} not in {found:?}"
        );
        // IPv6 有的机器关了：能绑上才查。
        if let Ok(v6) = std::net::TcpListener::bind("[::1]:0") {
            let port = v6.local_addr().unwrap().port();
            let found = listeners();
            assert!(
                found
                    .iter()
                    .any(|l| l.pid == me && l.port == port && l.addr.is_ipv6()),
                "[::1]:{port} not in {found:?}"
            );
        }
        // 连上去的那一头不是监听的。
        let client = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
        let theirs = client.local_addr().unwrap().port();
        assert!(!listeners().iter().any(|l| l.pid == me && l.port == theirs));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn proc_net_addresses_parse() {
        // 127.0.0.1 在小端机器上写作 0100007F。
        let lo = platform::parse_addr(
            &format!("{:08X}", u32::from_ne_bytes([127, 0, 0, 1])),
            false,
        );
        assert_eq!(lo, Some("127.0.0.1".parse().unwrap()));
        assert_eq!(platform::parse_addr("zz", false), None);
    }
}
