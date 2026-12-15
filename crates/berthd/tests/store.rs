use berthd::state::{DurablePane, Persist};
use berthd::store::Store;

fn pane(id: &str, t: u64) -> DurablePane {
    DurablePane {
        id: id.into(),
        holder: format!("h-{id}"),
        argv: vec!["sh".into(), "-c".into(), "echo a b".into()],
        cwd: "/tmp/x y".into(),
        created_unix_ms: t,
        closed_until_ms: 0,
    }
}

#[test]
fn save_load_delete_survive_reopen() {
    let dir = std::env::temp_dir().join(format!("berthd-store-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let db = dir.join("t.sqlite3");
    {
        let mut s = Store::open(&db).unwrap();
        s.apply(&Persist::Save(pane("b", 2))).unwrap();
        s.apply(&Persist::Save(pane("a", 1))).unwrap();
        s.apply(&Persist::Save(DurablePane {
            cwd: "/new".into(),
            ..pane("b", 2)
        }))
        .unwrap();
        s.apply(&Persist::None).unwrap();
    }
    let mut s = Store::open(&db).unwrap();
    let all = s.load().unwrap();
    assert_eq!(
        all,
        vec![
            pane("a", 1),
            DurablePane {
                cwd: "/new".into(),
                ..pane("b", 2)
            }
        ]
    );
    s.apply(&Persist::Delete("a".into())).unwrap();
    assert_eq!(s.load().unwrap().len(), 1);
}

#[test]
fn newer_schema_is_refused() {
    let dir = std::env::temp_dir().join(format!("berthd-store-new-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let db = dir.join("t.sqlite3");
    drop(Store::open(&db).unwrap());
    let c = rusqlite::Connection::open(&db).unwrap();
    c.execute(
        "UPDATE meta SET value = '99' WHERE key = 'schema_version'",
        [],
    )
    .unwrap();
    drop(c);
    assert!(Store::open(&db).is_err());
}

#[test]
fn a_closed_pane_keeps_its_deadline_until_it_is_saved_again() {
    let dir = std::env::temp_dir().join(format!("bcl{}", std::process::id()));
    let _ = std::fs::remove_file(&dir);
    let mut s = Store::open(&dir).unwrap();
    s.apply(&Persist::Save(pane("a", 1))).unwrap();
    s.apply(&Persist::Close("a".into(), 99)).unwrap();
    drop(s);
    let mut s = Store::open(&dir).unwrap();
    assert_eq!(s.load().unwrap()[0].closed_until_ms, 99);
    s.apply(&Persist::Save(pane("a", 1))).unwrap();
    assert_eq!(s.load().unwrap()[0].closed_until_ms, 0);
    let _ = std::fs::remove_file(&dir);
}
