use berth_pty::cmdline::build_command_line;
use berth_pty::spawn::{SPEC_FORMAT_VERSION, SpawnSpec, decode_spec, encode_spec};
use std::ffi::OsString;
use std::path::PathBuf;

fn os(v: &[&str]) -> Vec<OsString> {
    v.iter().map(OsString::from).collect()
}

fn spec() -> SpawnSpec {
    SpawnSpec {
        argv: os(&["/bin/zsh", "-l", "--", "x", "", "--socket"]),
        cwd: PathBuf::from("/tmp/work dir"),
        env: vec![
            (OsString::from("A"), OsString::from("1=2=3")),
            (OsString::from("EMPTY"), OsString::new()),
            (OsString::from("MULTI"), OsString::from("line1\nline2")),
            (OsString::from("路径"), OsString::from("值")),
        ],
        cols: 100,
        rows: 30,
    }
}

#[test]
fn spec_roundtrips_through_the_binary_encoding() {
    let spec = spec();
    assert_eq!(decode_spec(&encode_spec(&spec)).unwrap(), spec);
}

#[cfg(unix)]
#[test]
fn spec_roundtrip_is_lossless_for_non_utf8() {
    use std::os::unix::ffi::OsStringExt;
    let raw = |b: &[u8]| OsString::from_vec(b.to_vec());
    let spec = SpawnSpec {
        argv: vec![raw(b"/bin/echo"), raw(b"caf\xe9"), raw(b"\xff\xfe")],
        cwd: PathBuf::from(raw(b"/tmp/d\xe9j\xe0")),
        env: vec![(raw(b"K\xe9Y"), raw(b"v\xe0l=\xff"))],
        cols: 1,
        rows: 1,
    };
    assert_eq!(decode_spec(&encode_spec(&spec)).unwrap(), spec);
}

#[test]
fn spec_encoding_starts_with_the_format_version_and_size() {
    let bytes = encode_spec(&spec());
    assert_eq!(&bytes[..6], &[SPEC_FORMAT_VERSION as u8, 0, 100, 0, 30, 0]);
}

#[test]
fn damaged_spec_is_rejected() {
    let good = encode_spec(&spec());

    let err = decode_spec(&good[..good.len() - 1]).unwrap_err();
    assert!(err.contains("truncated"), "{err}");

    let mut trailing = good.clone();
    trailing.push(0);
    let err = decode_spec(&trailing).unwrap_err();
    assert!(err.contains("trailing"), "{err}");

    let mut other_format = good.clone();
    other_format[0] = 0xee;
    let err = decode_spec(&other_format).unwrap_err();
    assert!(err.contains("format"), "{err}");

    assert!(decode_spec(&[]).is_err());
}

#[test]
fn spec_without_a_command_is_rejected() {
    let mut s = spec();
    s.argv.clear();
    let err = decode_spec(&encode_spec(&s)).unwrap_err();
    assert!(err.contains("command"), "{err}");
}

#[test]
fn current_env_is_the_process_environment() {
    let env = SpawnSpec::current_env();
    assert_eq!(env, std::env::vars_os().collect::<Vec<_>>());
    assert!(!env.is_empty());
}

fn line(argv: &[&str]) -> String {
    String::from_utf16(&build_command_line(&os(argv))).unwrap()
}

/// `cmd … /C <一行>`：那一行原样放在一对引号里（cmd 自己按它的规矩解析，`/S` 只去掉这一对），
/// 不按 MSVC 的规矩把里面的引号转成 `\"`（那样传给程序的值会带着字面的引号、被空格拆开）。
#[test]
fn a_cmd_payload_is_passed_raw() {
    assert_eq!(
        line(&[
            "cmd",
            "/D",
            "/V:OFF",
            "/S",
            "/C",
            r#"cargo test -p "a b" "x""#
        ]),
        r#"cmd /D /V:OFF /S /C "cargo test -p "a b" "x"""#
    );
    assert_eq!(
        line(&[r"C:\Windows\System32\CMD.EXE", "/c", "echo hi"]),
        r#"C:\Windows\System32\CMD.EXE /c "echo hi""#
    );
    // 别的程序照旧。
    assert_eq!(line(&["git", "/C", r#"a "b""#]), r#"git /C "a \"b\"""#);
}

#[test]
fn windows_command_line_quoting() {
    assert_eq!(
        line(&["cmd.exe", "/c", "echo hi"]),
        r#"cmd.exe /c "echo hi""#
    );
    assert_eq!(line(&["a", ""]), r#"a """#);
    assert_eq!(line(&[r#"say "x""#]), r#""say \"x\"""#);
    assert_eq!(line(&[r"C:\dir with space\"]), r#""C:\dir with space\\""#);
    assert_eq!(
        line(&["tab\there", r"plain\path"]),
        "\"tab\there\" plain\\path"
    );
    assert_eq!(
        build_command_line(&os(&["a"])).last(),
        Some(&(b'a' as u16)),
        "no trailing NUL"
    );
}
