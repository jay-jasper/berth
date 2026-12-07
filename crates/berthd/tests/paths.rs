use berthd::holder_exe::install;
use berthd::ids::{new_instance_id, new_pane_id};
use berthd::paths::Paths;

fn temp(name: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("berthd-test-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    d
}

#[test]
fn ids_are_short_and_distinct() {
    let a = new_pane_id();
    let b = new_pane_id();
    assert_eq!(a.len(), 8);
    assert!(
        a.chars()
            .all(|c| "0123456789abcdefghjkmnpqrstvwxyz".contains(c)),
        "{a}"
    );
    assert_ne!(a, b);
    assert_eq!(new_instance_id().len(), 16);
}

#[test]
fn holder_ids_carry_the_run_dir_tag() {
    let p = Paths {
        run_dir: temp("run-a"),
        data_dir: temp("data-a"),
    };
    let q = Paths {
        run_dir: temp("run-b"),
        data_dir: temp("data-a"),
    };
    assert_eq!(p.tag().len(), 8);
    assert_ne!(p.tag(), q.tag());
    assert_eq!(
        p.holder_id("abc12345"),
        format!("berthd-{}-abc12345", p.tag())
    );
}

#[test]
fn install_copies_once_per_content() {
    let data = temp("data-install");
    let src_dir = temp("src");
    std::fs::create_dir_all(&src_dir).unwrap();
    let src = src_dir.join("berth-pty");
    std::fs::write(&src, b"v1").unwrap();
    let a = install(&src, &data).unwrap();
    assert!(a.starts_with(data.join("holders")));
    assert_eq!(std::fs::read(&a).unwrap(), b"v1");
    assert_eq!(install(&src, &data).unwrap(), a);
    std::fs::write(&src, b"v2").unwrap();
    let b = install(&src, &data).unwrap();
    assert_ne!(
        a, b,
        "new content goes to a new directory; the old copy stays for old panes"
    );
    assert_eq!(std::fs::read(&a).unwrap(), b"v1");
}
