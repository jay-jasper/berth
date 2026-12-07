//! 启动规格 `SpawnSpec`，以及它经持有进程的标准输入传递时的二进制编码。
//!
//! 规格不走命令行参数：命令行对本机其他用户可见（`ps`），长度有限，在 Windows 上还要经过引用规则。
//! 编码（整数一律小端；`str` = `len: u32` 后跟 `len` 个字节——Unix 上是 `OsStr` 的原始字节，
//! Windows 上是 UTF-16LE 码元）：
//!
//! - `format: u16`（= `SPEC_FORMAT_VERSION`）、`cols: u16`、`rows: u16`、`cwd: str`
//! - `argc: u32`，后跟 `argc` 个 `str`
//! - `envc: u32`，后跟 `envc` 组 `key: str`、`value: str`

use std::ffi::{OsStr, OsString};
use std::path::PathBuf;

/// 规格编码的格式版本。
pub const SPEC_FORMAT_VERSION: u16 = 1;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SpawnSpec {
    pub argv: Vec<OsString>,
    pub cwd: PathBuf,
    /// 根进程的**完整**环境：PTY 后端先清空环境再设置这些变量，不会混入持有进程自己的环境。
    /// （Unix 后端只在这里没有 `TERM` 时补一个 `TERM=xterm-256color`。）
    pub env: Vec<(OsString, OsString)>,
    pub cols: u16,
    pub rows: u16,
}

impl SpawnSpec {
    /// 当前进程的环境，供想要「继承我的环境」的调用方填进 `env`。
    pub fn current_env() -> Vec<(OsString, OsString)> {
        std::env::vars_os().collect()
    }
}

#[cfg(unix)]
fn os_bytes(s: &OsStr) -> Vec<u8> {
    use std::os::unix::ffi::OsStrExt;
    s.as_bytes().to_vec()
}

#[cfg(unix)]
fn os_from_bytes(b: &[u8]) -> Result<OsString, String> {
    use std::os::unix::ffi::OsStringExt;
    Ok(OsString::from_vec(b.to_vec()))
}

#[cfg(windows)]
fn os_bytes(s: &OsStr) -> Vec<u8> {
    use std::os::windows::ffi::OsStrExt;
    s.encode_wide().flat_map(u16::to_le_bytes).collect()
}

#[cfg(windows)]
fn os_from_bytes(b: &[u8]) -> Result<OsString, String> {
    use std::os::windows::ffi::OsStringExt;
    let (pairs, rest) = b.as_chunks::<2>();
    if !rest.is_empty() {
        return Err("odd number of bytes in a UTF-16 string".into());
    }
    let units: Vec<u16> = pairs.iter().map(|pair| u16::from_le_bytes(*pair)).collect();
    Ok(OsString::from_wide(&units))
}

fn put_str(out: &mut Vec<u8>, s: &OsStr) {
    let b = os_bytes(s);
    out.extend_from_slice(&(b.len() as u32).to_le_bytes());
    out.extend_from_slice(&b);
}

pub fn encode_spec(spec: &SpawnSpec) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&SPEC_FORMAT_VERSION.to_le_bytes());
    out.extend_from_slice(&spec.cols.to_le_bytes());
    out.extend_from_slice(&spec.rows.to_le_bytes());
    put_str(&mut out, spec.cwd.as_os_str());
    out.extend_from_slice(&(spec.argv.len() as u32).to_le_bytes());
    for a in &spec.argv {
        put_str(&mut out, a);
    }
    out.extend_from_slice(&(spec.env.len() as u32).to_le_bytes());
    for (k, v) in &spec.env {
        put_str(&mut out, k);
        put_str(&mut out, v);
    }
    out
}

struct Reader<'a> {
    rest: &'a [u8],
}

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], String> {
        if self.rest.len() < n {
            return Err("truncated spawn spec".into());
        }
        let (head, rest) = self.rest.split_at(n);
        self.rest = rest;
        Ok(head)
    }

    fn u16(&mut self) -> Result<u16, String> {
        let b = self.take(2)?;
        Ok(u16::from_le_bytes([b[0], b[1]]))
    }

    fn u32(&mut self) -> Result<u32, String> {
        let b = self.take(4)?;
        Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    fn str(&mut self) -> Result<OsString, String> {
        let n = self.u32()? as usize;
        os_from_bytes(self.take(n)?)
    }
}

pub fn decode_spec(bytes: &[u8]) -> Result<SpawnSpec, String> {
    let mut r = Reader { rest: bytes };
    let format = r.u16()?;
    if format != SPEC_FORMAT_VERSION {
        return Err(format!(
            "unsupported spawn spec format {format} (expected {SPEC_FORMAT_VERSION})"
        ));
    }
    let (cols, rows) = (r.u16()?, r.u16()?);
    let cwd = PathBuf::from(r.str()?);
    let mut argv = Vec::new();
    for _ in 0..r.u32()? {
        argv.push(r.str()?);
    }
    let mut env = Vec::new();
    for _ in 0..r.u32()? {
        env.push((r.str()?, r.str()?));
    }
    if !r.rest.is_empty() {
        return Err(format!("{} trailing bytes after spawn spec", r.rest.len()));
    }
    if argv.is_empty() {
        return Err("spawn spec has no command".into());
    }
    Ok(SpawnSpec {
        argv,
        cwd,
        env,
        cols,
        rows,
    })
}
