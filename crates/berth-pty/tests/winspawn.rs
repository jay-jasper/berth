use berth_pty::pty::winspawn::{environment_block, resolve_program};
use std::ffi::{OsStr, OsString};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

fn env(pairs: &[(&str, &str)]) -> Vec<(OsString, OsString)> {
    pairs
        .iter()
        .map(|(k, v)| (OsString::from(k), OsString::from(v)))
        .collect()
}

/// 把环境块拆回字符串列表，并检查它以两个 NUL 结尾。
fn entries(block: &[u16]) -> Vec<String> {
    assert!(block.ends_with(&[0, 0]), "{block:?}");
    block[..block.len() - 1]
        .split(|&u| u == 0)
        .filter(|entry| !entry.is_empty())
        .map(|entry| String::from_utf16(entry).unwrap())
        .collect()
}

/// 每个测试一个临时目录，结束时删除。
struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> TempDir {
        let dir = std::env::temp_dir().join(format!("berth-winspawn-{}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        TempDir(dir)
    }

    fn file(&self, rel: &str) -> PathBuf {
        let path = self.0.join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, b"").unwrap();
        path
    }

    fn dir(&self, rel: &str) -> PathBuf {
        let path = self.0.join(rel);
        std::fs::create_dir_all(&path).unwrap();
        path
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn path_env(dirs: &[&Path]) -> Vec<(OsString, OsString)> {
    vec![(OsString::from("PATH"), std::env::join_paths(dirs).unwrap())]
}

#[test]
fn environment_block_is_sorted_ignoring_case_and_double_nul_terminated() {
    let block = environment_block(&env(&[("b", "2"), ("C", "3"), ("A", "1=x")])).unwrap();
    assert_eq!(entries(&block), ["A=1=x", "b=2", "C=3"]);
    let expected: Vec<u16> = "A=1=x\0b=2\0C=3\0\0".encode_utf16().collect();
    assert_eq!(block, expected);
}

#[test]
fn empty_environment_block_is_two_nuls() {
    assert_eq!(environment_block(&[]).unwrap(), [0, 0]);
}

#[test]
fn later_duplicate_wins_ignoring_case() {
    let block = environment_block(&env(&[("Path", "old"), ("X", "1"), ("PATH", "new")])).unwrap();
    assert_eq!(entries(&block), ["PATH=new", "X=1"]);
}

#[test]
fn drive_current_directory_variables_are_kept() {
    let block = environment_block(&env(&[("=C:", r"C:\work"), ("A", "1")])).unwrap();
    assert_eq!(entries(&block), [r"=C:=C:\work", "A=1"]);
}

#[test]
fn malformed_variables_are_rejected() {
    for (name, value) in [("", "1"), ("A=B", "1"), ("A\0B", "1"), ("A", "1\u{0}2")] {
        let err = environment_block(&env(&[(name, value)])).unwrap_err();
        assert_eq!(err.kind(), ErrorKind::InvalidInput, "{name:?}={value:?}");
    }
}

#[test]
fn bare_name_is_found_in_spec_path() {
    let tmp = TempDir::new("path");
    let (first, second) = (tmp.dir("first"), tmp.dir("second"));
    let tool = tmp.file("second/tool.exe");
    let found = resolve_program(
        OsStr::new("tool.exe"),
        &first,
        &path_env(&[Path::new("relative-dir"), &first, &second]),
    )
    .unwrap();
    assert_eq!(found, tool);
}

#[test]
fn bare_name_is_never_taken_from_cwd() {
    let tmp = TempDir::new("cwd");
    let (cwd, other) = (tmp.dir("cwd"), tmp.dir("other"));
    tmp.file("cwd/tool.exe");
    for env in [path_env(&[&other]), Vec::new()] {
        let err = resolve_program(OsStr::new("tool.exe"), &cwd, &env).unwrap_err();
        assert_eq!(err.kind(), ErrorKind::NotFound);
    }
}

#[test]
fn name_without_extension_tries_pathext() {
    let tmp = TempDir::new("pathext");
    let bin = tmp.dir("bin");
    let exe = tmp.file("bin/alpha.EXE");
    let cmd = tmp.file("bin/beta.CMD");
    let mut env = path_env(&[&bin]);
    // 没有 PATHEXT 时用缺省列表 .COM;.EXE;.BAT;.CMD。
    assert_eq!(
        resolve_program(OsStr::new("alpha"), &bin, &env).unwrap(),
        exe
    );
    env.push((OsString::from("PathExt"), OsString::from(".CMD")));
    assert_eq!(
        resolve_program(OsStr::new("beta"), &bin, &env).unwrap(),
        cmd
    );
    let err = resolve_program(OsStr::new("alpha"), &bin, &env).unwrap_err();
    assert_eq!(err.kind(), ErrorKind::NotFound);
}

#[test]
fn explicit_path_is_relative_to_spec_cwd() {
    let tmp = TempDir::new("explicit");
    let cwd = tmp.dir("work");
    let tool = tmp.file("work/bin/tool.exe");
    let found = resolve_program(OsStr::new("bin/tool.exe"), &cwd, &[]).unwrap();
    assert_eq!(found, cwd.join("bin/tool.exe"));
    // 绝对路径原样使用，与 cwd 无关。
    let elsewhere = tmp.dir("elsewhere");
    assert_eq!(
        resolve_program(tool.as_os_str(), &elsewhere, &[]).unwrap(),
        tool
    );
    let err = resolve_program(OsStr::new("bin/missing.exe"), &cwd, &[]).unwrap_err();
    assert_eq!(err.kind(), ErrorKind::NotFound);
    // cwd 不是绝对路径时不猜：解析结果必须是绝对路径。
    let err = resolve_program(OsStr::new("bin/tool.exe"), Path::new("work"), &[]).unwrap_err();
    assert_eq!(err.kind(), ErrorKind::NotFound);
}
