//! Windows 进程创建用到的纯逻辑：环境块与可执行文件解析。全平台编译，便于在本机测试
//! （路径与 PATH 分隔符按宿主平台的 `std::path` / `std::env::split_paths` 规则处理）。

use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::io;
use std::path::{Component, Path, PathBuf};

/// `PATHEXT` 不在 `SpawnSpec.env` 里时使用的扩展名列表（cmd.exe 的缺省值）。
const DEFAULT_PATHEXT: &str = ".COM;.EXE;.BAT;.CMD";

fn utf16(s: &OsStr) -> Vec<u16> {
    #[cfg(windows)]
    {
        std::os::windows::ffi::OsStrExt::encode_wide(s).collect()
    }
    #[cfg(not(windows))]
    {
        s.to_string_lossy().encode_utf16().collect()
    }
}

/// 单个 UTF-16 码元的大写形式（只取一对一的映射），用于不区分大小写的变量名比较与排序。
fn upper(unit: u16) -> u16 {
    let Some(c) = char::from_u32(u32::from(unit)) else {
        return unit;
    };
    let mut mapped = c.to_uppercase();
    match (mapped.next(), mapped.next()) {
        (Some(up), None) => u16::try_from(u32::from(up)).unwrap_or(unit),
        _ => unit,
    }
}

fn sort_key(name: &OsStr) -> Vec<u16> {
    utf16(name).into_iter().map(upper).collect()
}

fn invalid(msg: String) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, msg)
}

/// 把 `env` 编码成 CreateProcessW 的 Unicode 环境块：`NAME=value\0…\0\0`，
/// 按变量名不区分大小写排序；同名（不区分大小写）变量以后出现的为准。
/// `env` 就是根进程的完整环境，这里不合并当前进程的环境。
pub fn environment_block(env: &[(OsString, OsString)]) -> io::Result<Vec<u16>> {
    let mut vars: BTreeMap<Vec<u16>, Vec<u16>> = BTreeMap::new();
    for (name, value) in env {
        let (name_units, value_units) = (utf16(name), utf16(value));
        // Windows 允许变量名以 '=' 开头（例如 `=C:`），其余位置的 '=' 是名与值的分隔符。
        let bad_name = name_units.is_empty()
            || name_units.contains(&0)
            || name_units[1..].contains(&u16::from(b'='));
        if bad_name || value_units.contains(&0) {
            return Err(invalid(format!("invalid environment variable {name:?}")));
        }
        let mut entry = name_units;
        entry.push(u16::from(b'='));
        entry.extend(value_units);
        vars.insert(sort_key(name), entry);
    }
    let mut block = Vec::new();
    for entry in vars.into_values() {
        block.extend(entry);
        block.push(0);
    }
    if block.is_empty() {
        block.push(0);
    }
    block.push(0);
    Ok(block)
}

/// 在 `env` 里按不区分大小写的名字取值；同名时以后出现的为准。
fn env_value<'a>(env: &'a [(OsString, OsString)], name: &str) -> Option<&'a OsStr> {
    let key = sort_key(OsStr::new(name));
    env.iter()
        .rev()
        .find(|(k, _)| sort_key(k) == key)
        .map(|(_, v)| v.as_os_str())
}

fn path_extensions(env: &[(OsString, OsString)]) -> Vec<OsString> {
    let list = match env_value(env, "PATHEXT") {
        Some(v) => v.to_string_lossy().into_owned(),
        None => DEFAULT_PATHEXT.to_owned(),
    };
    list.split(';')
        .filter(|ext| ext.len() > 1 && ext.starts_with('.'))
        .map(OsString::from)
        .collect()
}

/// 把 `argv0` 解析成可执行文件的绝对路径，交给 CreateProcessW 的 `lpApplicationName`。
///
/// - 带目录部分的路径：相对路径相对 `cwd`（即 `SpawnSpec.cwd`）解释；
/// - 只有文件名：只在 `env` 的 `PATH` 所列的绝对目录里找，不找当前进程的可执行文件目录、
///   当前目录或系统目录（CreateProcessW 在 `lpApplicationName` 为空时会这样找）；
/// - 没有扩展名时依次尝试 `env` 的 `PATHEXT`（缺省 `.COM;.EXE;.BAT;.CMD`）。
pub fn resolve_program(
    argv0: &OsStr,
    cwd: &Path,
    env: &[(OsString, OsString)],
) -> io::Result<PathBuf> {
    let name = Path::new(argv0);
    let extensions = if name.extension().is_some() {
        vec![OsString::new()]
    } else {
        path_extensions(env)
    };
    let mut components = name.components();
    let bare = matches!(
        (components.next(), components.next()),
        (Some(Component::Normal(_)), None)
    );
    let bases: Vec<PathBuf> = if bare {
        let path = env_value(env, "PATH").unwrap_or_default();
        std::env::split_paths(path)
            .filter(|dir| dir.is_absolute())
            .map(|dir| dir.join(name))
            .collect()
    } else {
        vec![cwd.join(name)]
    };
    for base in bases {
        for ext in &extensions {
            let mut candidate = base.clone().into_os_string();
            candidate.push(ext);
            let candidate = PathBuf::from(candidate);
            if candidate.is_absolute() && candidate.is_file() {
                return Ok(candidate);
            }
        }
    }
    Err(io::Error::new(
        io::ErrorKind::NotFound,
        format!("program not found: {}", name.display()),
    ))
}
