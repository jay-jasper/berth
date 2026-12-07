//! 按 MSVC 运行时的规则把 argv 拼成 Windows 命令行（CreateProcessW 用）。全平台编译，便于测试。
//! 返回 UTF-16 码元，不带结尾的 NUL；Windows 上对任意 `OsString` 无损。

use std::ffi::{OsStr, OsString};

const SPACE: u16 = b' ' as u16;
const TAB: u16 = b'\t' as u16;
const QUOTE: u16 = b'"' as u16;
const BACKSLASH: u16 = b'\\' as u16;

pub fn build_command_line(argv: &[OsString]) -> Vec<u16> {
    let mut out = Vec::new();
    for (i, a) in argv.iter().enumerate() {
        if i > 0 {
            out.push(SPACE);
        }
        quote_arg(&wide(a), &mut out);
    }
    out
}

#[cfg(windows)]
fn wide(s: &OsStr) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    s.encode_wide().collect()
}

/// Unix 上这个模块只为测试而编译，有损转换即可。
#[cfg(not(windows))]
fn wide(s: &OsStr) -> Vec<u16> {
    s.to_string_lossy().encode_utf16().collect()
}

fn quote_arg(arg: &[u16], out: &mut Vec<u16>) {
    if !arg.is_empty() && !arg.iter().any(|c| [SPACE, TAB, QUOTE].contains(c)) {
        out.extend_from_slice(arg);
        return;
    }
    out.push(QUOTE);
    let mut backslashes = 0usize;
    for &c in arg {
        match c {
            BACKSLASH => backslashes += 1,
            QUOTE => {
                out.extend(std::iter::repeat_n(BACKSLASH, backslashes * 2 + 1));
                out.push(QUOTE);
                backslashes = 0;
            }
            _ => {
                out.extend(std::iter::repeat_n(BACKSLASH, backslashes));
                out.push(c);
                backslashes = 0;
            }
        }
    }
    out.extend(std::iter::repeat_n(BACKSLASH, backslashes * 2));
    out.push(QUOTE);
}
