use std::path::PathBuf;

use berth_session::locate::holder_exe_in;

fn exe_name() -> &'static str {
    if cfg!(windows) {
        "berth-pty.exe"
    } else {
        "berth-pty"
    }
}

#[test]
fn env_var_wins() {
    let dir = tempdir();
    let exe = dir.join("custom-holder");
    std::fs::write(&exe, b"").unwrap();
    assert_eq!(
        holder_exe_in(&dir.join("app"), Some(exe.as_os_str())).unwrap(),
        exe
    );
}

#[test]
fn sibling_and_parent_of_current_exe_are_searched() {
    let dir = tempdir();
    let deps = dir.join("deps");
    std::fs::create_dir_all(&deps).unwrap();
    std::fs::write(dir.join(exe_name()), b"").unwrap();
    assert_eq!(
        holder_exe_in(&deps.join("test-bin"), None).unwrap(),
        dir.join(exe_name())
    );
    std::fs::write(deps.join(exe_name()), b"").unwrap();
    assert_eq!(
        holder_exe_in(&deps.join("test-bin"), None).unwrap(),
        deps.join(exe_name())
    );
}

#[test]
fn missing_holder_exe_is_reported() {
    let dir = tempdir();
    let err = holder_exe_in(&dir.join("app"), None).unwrap_err();
    assert!(err.contains("cargo build -p berth-pty"), "{err}");
}

fn tempdir() -> PathBuf {
    let d = std::env::temp_dir().join(format!(
        "berth-locate-{}-{}",
        std::process::id(),
        rand_suffix()
    ));
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn rand_suffix() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos()
}
