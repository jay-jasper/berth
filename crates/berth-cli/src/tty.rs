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
