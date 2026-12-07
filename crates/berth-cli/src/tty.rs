//! 用户终端的尺寸（attach 的 raw 模式在 Task 4 加入）。

/// 当前终端的 (cols, rows)；标准输出不是终端时为 None。
pub fn size() -> Option<(u16, u16)> {
    #[cfg(unix)]
    {
        let ws = rustix::termios::tcgetwinsize(rustix::stdio::stdout()).ok()?;
        (ws.ws_col > 0 && ws.ws_row > 0).then_some((ws.ws_col, ws.ws_row))
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::Console::{
            CONSOLE_SCREEN_BUFFER_INFO, GetConsoleScreenBufferInfo, GetStdHandle, STD_OUTPUT_HANDLE,
        };
        // SAFETY: 只读查询；结构体是纯数据。
        unsafe {
            let h = GetStdHandle(STD_OUTPUT_HANDLE);
            let mut info: CONSOLE_SCREEN_BUFFER_INFO = std::mem::zeroed();
            if GetConsoleScreenBufferInfo(h, &mut info) == 0 {
                return None;
            }
            let w = info.srWindow;
            let cols = u16::try_from(w.Right - w.Left + 1).ok()?;
            let rows = u16::try_from(w.Bottom - w.Top + 1).ok()?;
            (cols > 0 && rows > 0).then_some((cols, rows))
        }
    }
}

/// raw 模式：丢弃时恢复；panic 与终止信号（Unix）也恢复。
pub struct RawMode(());

#[cfg(unix)]
mod raw {
    use std::io;
    use std::sync::OnceLock;
    use std::sync::atomic::{AtomicI32, Ordering};

    use rustix::termios::{OptionalActions, Termios, tcgetattr, tcsetattr};

    static ORIGINAL: OnceLock<Termios> = OnceLock::new();
    /// 收到的终止信号（0 = 没有）。
    pub static PENDING: AtomicI32 = AtomicI32::new(0);

    pub fn restore() {
        if let Some(o) = ORIGINAL.get() {
            let _ = tcsetattr(rustix::stdio::stdin(), OptionalActions::Now, o);
        }
    }

    extern "C" fn on_signal(sig: libc::c_int) {
        PENDING.store(sig, Ordering::Relaxed);
    }

    pub fn enter() -> io::Result<()> {
        let original = tcgetattr(rustix::stdio::stdin())?;
        let _ = ORIGINAL.set(original.clone());
        let mut raw = original;
        raw.make_raw();
        tcsetattr(rustix::stdio::stdin(), OptionalActions::Now, &raw)?;
        for sig in [libc::SIGINT, libc::SIGTERM, libc::SIGHUP] {
            // SAFETY: sigaction 清零后填写；处理函数只写一个原子变量（async-signal-safe）。
            // SA_RESTART 让被打断的 read / write 自动重启。
            unsafe {
                let mut action: libc::sigaction = std::mem::zeroed();
                action.sa_sigaction = on_signal as *const () as libc::sighandler_t;
                action.sa_flags = libc::SA_RESTART;
                libc::sigemptyset(&mut action.sa_mask);
                libc::sigaction(sig, &action, std::ptr::null_mut());
            }
        }
        Ok(())
    }
}

#[cfg(windows)]
mod raw {
    use std::io;
    use std::sync::Mutex;

    use windows_sys::Win32::System::Console::{
        CONSOLE_MODE, ENABLE_ECHO_INPUT, ENABLE_LINE_INPUT, ENABLE_PROCESSED_INPUT,
        ENABLE_VIRTUAL_TERMINAL_INPUT, ENABLE_VIRTUAL_TERMINAL_PROCESSING, GetConsoleMode,
        GetStdHandle, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, SetConsoleMode,
    };

    static ORIGINAL: Mutex<Option<(CONSOLE_MODE, CONSOLE_MODE)>> = Mutex::new(None);

    pub fn restore() {
        if let Some((input, output)) = *ORIGINAL.lock().unwrap_or_else(|e| e.into_inner()) {
            // SAFETY: 标准句柄；恢复进入前的模式。
            unsafe {
                SetConsoleMode(GetStdHandle(STD_INPUT_HANDLE), input);
                SetConsoleMode(GetStdHandle(STD_OUTPUT_HANDLE), output);
            }
        }
    }

    pub fn enter() -> io::Result<()> {
        // SAFETY: 标准句柄；读写控制台模式。
        unsafe {
            let hin = GetStdHandle(STD_INPUT_HANDLE);
            let hout = GetStdHandle(STD_OUTPUT_HANDLE);
            let (mut input, mut output) = (0, 0);
            if GetConsoleMode(hin, &mut input) == 0 || GetConsoleMode(hout, &mut output) == 0 {
                return Err(io::Error::last_os_error());
            }
            *ORIGINAL.lock().unwrap_or_else(|e| e.into_inner()) = Some((input, output));
            let raw_in = (input
                & !(ENABLE_LINE_INPUT | ENABLE_ECHO_INPUT | ENABLE_PROCESSED_INPUT))
                | ENABLE_VIRTUAL_TERMINAL_INPUT;
            if SetConsoleMode(hin, raw_in) == 0
                || SetConsoleMode(hout, output | ENABLE_VIRTUAL_TERMINAL_PROCESSING) == 0
            {
                let e = io::Error::last_os_error();
                restore();
                return Err(e);
            }
        }
        Ok(())
    }
}

impl RawMode {
    pub fn enter() -> std::io::Result<RawMode> {
        raw::enter()?;
        let default_hook = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            raw::restore();
            default_hook(info);
        }));
        Ok(RawMode(()))
    }

    /// 收到终止信号（Unix）；Windows 恒为 false。
    pub fn signalled() -> bool {
        #[cfg(unix)]
        {
            raw::PENDING.load(std::sync::atomic::Ordering::Relaxed) != 0
        }
        #[cfg(windows)]
        {
            false
        }
    }
}

impl Drop for RawMode {
    fn drop(&mut self) {
        raw::restore();
    }
}
