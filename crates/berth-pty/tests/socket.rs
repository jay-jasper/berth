use berth_pty::socket::{default_socket, validate_id};

#[test]
fn socket_ids_are_restricted_to_a_safe_alphabet() {
    for good in ["a", "pane-1_B", &"x".repeat(64)] {
        assert!(validate_id(good).is_ok(), "{good:?}");
    }
    for bad in [
        "",
        "../escape",
        "a/b",
        "a.b",
        "a b",
        "面板",
        &"x".repeat(65),
    ] {
        let err = validate_id(bad).unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::InvalidInput, "{bad:?}");
        assert!(default_socket(bad).is_err(), "{bad:?}");
    }
}

#[test]
fn default_socket_is_derived_from_the_id() {
    let socket = default_socket("pane-7").unwrap();
    if cfg!(unix) {
        assert!(socket.ends_with("/pane-7.sock"), "{socket}");
    } else {
        assert_eq!(socket, "berth-pty-pane-7");
    }
}

#[cfg(unix)]
mod unix {
    use berth_pty::socket::{default_dir, socket_in, to_name};
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    use std::path::PathBuf;

    /// 测试专用的临时目录，结束时删除。
    struct Scratch(PathBuf);

    impl Scratch {
        fn new(tag: &str) -> Scratch {
            let dir = std::env::temp_dir()
                .join(format!("berth-socket-test-{}-{tag}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir(&dir).unwrap();
            Scratch(dir)
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn socket_directory_is_created_private() {
        let scratch = Scratch::new("create");
        let dir = scratch.0.join("d");
        let socket = socket_in(&dir, "pane").unwrap();
        assert_eq!(socket, dir.join("pane.sock").to_str().unwrap());
        assert_eq!(std::fs::metadata(&dir).unwrap().mode() & 0o777, 0o700);
        // 已经存在的私有目录可以接着用。
        assert!(socket_in(&dir, "other").is_ok());
    }

    #[test]
    fn default_directory_is_private_and_ours() {
        default_socket_dir_exists();
        let meta = std::fs::symlink_metadata(default_dir()).unwrap();
        assert!(meta.file_type().is_dir());
        assert_eq!(meta.mode() & 0o077, 0);
        assert_eq!(meta.uid(), rustix::process::getuid().as_raw());
    }

    fn default_socket_dir_exists() {
        berth_pty::socket::default_socket("probe").unwrap();
    }

    #[test]
    fn directory_open_to_others_is_refused_not_fixed() {
        let scratch = Scratch::new("open");
        let dir = scratch.0.join("d");
        std::fs::create_dir(&dir).unwrap();
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        let err = socket_in(&dir, "pane").unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::PermissionDenied, "{err}");
        assert_eq!(
            std::fs::metadata(&dir).unwrap().mode() & 0o777,
            0o755,
            "permissions were changed"
        );
    }

    #[test]
    fn symlink_in_place_of_the_directory_is_refused() {
        let scratch = Scratch::new("link");
        let target = scratch.0.join("target");
        std::fs::create_dir(&target).unwrap();
        std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o755)).unwrap();
        let link = scratch.0.join("d");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        let err = socket_in(&link, "pane").unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::PermissionDenied, "{err}");
        assert!(err.to_string().contains("not a directory"), "{err}");
        assert_eq!(
            std::fs::metadata(&target).unwrap().mode() & 0o777,
            0o755,
            "the link target was changed"
        );

        // 指向一个本来就私有的目录也不行：链接本身可以被换掉。
        std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o700)).unwrap();
        assert!(socket_in(&link, "pane").is_err());
    }

    #[test]
    fn overlong_socket_path_is_a_clear_error() {
        let scratch = Scratch::new("long");
        let dir = scratch.0.join("d".repeat(120));
        let err = socket_in(&dir, "pane").unwrap_err();
        assert!(err.to_string().contains("limit on this platform"), "{err}");
        let err = to_name(&format!("/tmp/{}.sock", "x".repeat(200))).unwrap_err();
        assert!(err.to_string().contains("limit on this platform"), "{err}");
    }
}

#[cfg(unix)]
#[test]
fn same_user_peer_is_accepted() {
    use interprocess::local_socket::traits::{Listener as _, Stream as _, StreamCommon as _};
    // 一对本进程内的 local socket：对端就是自己。
    let dir = std::env::temp_dir().join(format!("bp-peer-{}", std::process::id()));
    let sock = berth_pty::socket::socket_in(&dir, "peer").unwrap();
    let _ = std::fs::remove_file(&sock);
    let listener = interprocess::local_socket::ListenerOptions::new()
        .name(berth_pty::socket::to_name(&sock).unwrap())
        .create_sync()
        .unwrap();
    let client =
        interprocess::local_socket::Stream::connect(berth_pty::socket::to_name(&sock).unwrap())
            .unwrap();
    let server = listener.accept().unwrap();
    assert!(berth_pty::socket::peer_uid_ok(server.peer_creds()));
    drop(client);
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[test]
fn peer_check_errors_are_rejections() {
    let err = Err(std::io::Error::other("no creds"));
    assert!(!berth_pty::socket::peer_uid_ok(err));
}

#[cfg(windows)]
#[test]
fn pipe_sddl_grants_only_the_current_user() {
    let sid = berth_pty::socket::current_user_sid().unwrap();
    assert!(sid.starts_with("S-1-"), "{sid}");
    assert_eq!(
        berth_pty::socket::pipe_sddl().unwrap(),
        format!("D:P(A;;GA;;;{sid})")
    );
}

#[cfg(windows)]
#[test]
fn secured_pipe_still_accepts_the_owner() {
    use interprocess::local_socket::traits::{Listener as _, Stream as _};
    use interprocess::os::windows::local_socket::ListenerOptionsExt;
    let name = format!("berth-pty-dacl-{}", std::process::id());
    let listener = interprocess::local_socket::ListenerOptions::new()
        .name(berth_pty::socket::to_name(&name).unwrap())
        .security_descriptor(berth_pty::socket::pipe_security().unwrap())
        .create_sync()
        .unwrap();
    let _client =
        interprocess::local_socket::Stream::connect(berth_pty::socket::to_name(&name).unwrap())
            .unwrap();
    let _server = listener.accept().unwrap();
}
