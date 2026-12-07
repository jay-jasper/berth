//! ConPTY 的宿主进程（随包的 OpenConsole.exe，或系统的 conhost.exe）随 pane 结束
//!（S1 规格第 7 节第 3 项）。单独一个测试可执行文件：同一进程里并行的其他测试也会以本进程为
//! 父进程创建宿主，混在一起就分不清是谁的。
#![cfg(windows)]

use berth_pty::pty::Pty;
use berth_pty::spawn::SpawnSpec;
use std::ffi::OsString;
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE, WAIT_OBJECT_0};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::Threading::{
    OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject,
};

/// 父进程是本进程的 ConPTY 宿主：`(pid, 程序名)`。
fn console_hosts() -> Vec<(u32, String)> {
    let me = std::process::id();
    let mut found = Vec::new();
    // SAFETY: 快照句柄用完即关；结构体的 dwSize 按要求设置。
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        assert_ne!(snap, INVALID_HANDLE_VALUE);
        let mut e: PROCESSENTRY32W = std::mem::zeroed();
        e.dwSize = size_of::<PROCESSENTRY32W>() as u32;
        let mut ok = Process32FirstW(snap, &mut e);
        while ok != 0 {
            let len = e
                .szExeFile
                .iter()
                .position(|c| *c == 0)
                .unwrap_or(e.szExeFile.len());
            let name = String::from_utf16_lossy(&e.szExeFile[..len]);
            let lower = name.to_ascii_lowercase();
            if e.th32ParentProcessID == me && (lower == "openconsole.exe" || lower == "conhost.exe")
            {
                found.push((e.th32ProcessID, name));
            }
            ok = Process32NextW(snap, &mut e);
        }
        CloseHandle(snap);
    }
    found
}

/// 等进程退出，最长 `timeout`；打不开（已经不在）也算退出。
fn exited_within(pid: u32, timeout: Duration) -> bool {
    // SAFETY: 只要 SYNCHRONIZE 权限，句柄用完即关。
    unsafe {
        let h = OpenProcess(PROCESS_SYNCHRONIZE, 0, pid);
        if h.is_null() {
            return true;
        }
        let r = WaitForSingleObject(h, timeout.as_millis() as u32);
        CloseHandle(h);
        r == WAIT_OBJECT_0
    }
}

#[test]
fn console_host_exits_with_the_pane() {
    let before = console_hosts();
    let spec = SpawnSpec {
        argv: ["cmd.exe", "/c", "ping -n 60 127.0.0.1 >NUL"]
            .iter()
            .map(OsString::from)
            .collect(),
        cwd: std::env::temp_dir(),
        env: std::env::vars_os().collect(),
        cols: 80,
        rows: 24,
    };
    let pty = Pty::spawn(&spec).unwrap();
    // 宿主进程由 CreatePseudoConsole 启动：等它出现。
    let deadline = Instant::now() + Duration::from_secs(10);
    let hosts = loop {
        let now: Vec<_> = console_hosts()
            .into_iter()
            .filter(|h| !before.contains(h))
            .collect();
        if !now.is_empty() || Instant::now() >= deadline {
            break now;
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    eprintln!("console hosts of this pane: {hosts:?}");
    assert!(!hosts.is_empty(), "no console host found for the pane");
    pty.kill_tree(Duration::from_secs(3)).unwrap();
    for (pid, name) in hosts {
        assert!(
            exited_within(pid, Duration::from_secs(5)),
            "{name} ({pid}) outlived the pane"
        );
    }
}
