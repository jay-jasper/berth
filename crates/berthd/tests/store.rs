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
    // 按关掉的先后；两张表里都有的（降级又升级过）以开着的为准。
    s.apply(&Persist::Save(pane("b", 2))).unwrap();
    s.apply(&Persist::Close("b".into(), 50)).unwrap();
    s.apply(&Persist::Close("a".into(), 40)).unwrap();
    let ids = |s: &Store| -> Vec<(String, u64)> {
        let all = s.load().unwrap().into_iter();
        all.map(|p| (p.id, p.closed_until_ms)).collect()
    };
    assert_eq!(ids(&s), [("b".into(), 50), ("a".into(), 40)]);
    s.apply(&Persist::CloseNow("a".into())).unwrap();
    assert_eq!(ids(&s)[1].1, 1);
    let old = rusqlite::Connection::open(&dir).unwrap();
    old.execute("INSERT INTO panes VALUES ('b', 'h', '', '/', 2)", [])
        .unwrap();
    assert_eq!(ids(&s), [("b".into(), 0), ("a".into(), 1)]);
    s.apply(&Persist::Delete("a".into())).unwrap();
    assert_eq!(ids(&s).len(), 1);
    let _ = std::fs::remove_file(&dir);
}

#[test]
fn resume_details_follow_their_pane() {
    let dir = std::env::temp_dir().join(format!("bex{}", std::process::id()));
    let _ = std::fs::remove_file(&dir);
    let mut s = Store::open(&dir).unwrap();
    s.apply(&Persist::Save(pane("a", 1))).unwrap();
    s.set_dir("a", "/src/app").unwrap();
    s.set_session("a", "claude", "abc-123").unwrap();
    s.set_dir("a", "/src/app/sub").unwrap();
    drop(s);
    let mut s = Store::open(&dir).unwrap();
    let e = &s.extras().unwrap()["a"];
    assert_eq!(
        (e.dir.as_str(), e.agent.as_str(), e.session.as_str()),
        ("/src/app/sub", "claude", "abc-123")
    );
    s.set_session("a", "", "").unwrap();
    assert_eq!(s.extras().unwrap()["a"].agent, "");
    s.apply(&Persist::Delete("a".into())).unwrap();
    assert!(s.extras().unwrap().is_empty());
    let _ = std::fs::remove_file(&dir);
}

/// 数据库只给自己读写（里面有命令行、目录）：新建的、已有的都是 0600。
#[cfg(unix)]
#[test]
fn the_database_is_private() {
    use std::os::unix::fs::PermissionsExt;
    let dir = std::env::temp_dir().join(format!("berth-store-perm-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let db = dir.join("berthd.sqlite3");
    std::fs::write(&db, "").unwrap();
    std::fs::set_permissions(&db, std::fs::Permissions::from_mode(0o644)).unwrap();
    let _ = std::fs::remove_file(&db);
    let _s = berthd::store::Store::open(&db).unwrap();
    let mode = std::fs::metadata(&db).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600, "{mode:o}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// 存进数据库的命令行去敏：令牌不落盘。
#[test]
fn saved_command_lines_are_redacted() {
    let dir = std::env::temp_dir().join(format!("berth-store-redact-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let db = dir.join("berthd.sqlite3");
    let mut s = berthd::store::Store::open(&db).unwrap();
    let pane = berthd::state::DurablePane {
        id: "p1".into(),
        holder: "h".into(),
        argv: vec!["tool".into(), "--token=abc123".into()],
        cwd: "/".into(),
        created_unix_ms: 1,
        closed_until_ms: 0,
    };
    s.apply(&berthd::state::Persist::Save(pane)).unwrap();
    drop(s);
    let raw = std::fs::read(&db).unwrap();
    let wal = std::fs::read(dir.join("berthd.sqlite3-wal")).unwrap_or_default();
    let has = |b: &[u8]| b.windows(6).any(|w| w == b"abc123");
    assert!(!has(&raw) && !has(&wal), "token reached the disk");
    let _ = std::fs::remove_dir_all(&dir);
}

/// 早先的库（版本 1：worktrees 没有 no_setup、pane_extra 少几列、还有 layouts 表）：新代码打开后升到当前版本，数据都在。
#[test]
fn an_old_database_is_migrated_step_by_step() {
    let dir = std::env::temp_dir().join(format!("berth-store-migrate-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let db = dir.join("berthd.sqlite3");
    {
        let c = rusqlite::Connection::open(&db).unwrap();
        c.execute_batch(
            "CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
             INSERT INTO meta VALUES ('schema_version', '1');
             CREATE TABLE panes (id TEXT PRIMARY KEY, holder TEXT NOT NULL, argv TEXT NOT NULL, cwd TEXT NOT NULL, created_unix_ms INTEGER NOT NULL);
             INSERT INTO panes VALUES ('p1', 'h1', 'zsh', '/home', 5);
             CREATE TABLE pane_extra (id TEXT PRIMARY KEY, agent TEXT NOT NULL DEFAULT '', session TEXT NOT NULL DEFAULT '');
             CREATE TABLE layouts (id INTEGER PRIMARY KEY CHECK (id = 1), data BLOB NOT NULL);
             INSERT INTO layouts VALUES (1, x'00');
             CREATE TABLE worktrees (repo TEXT NOT NULL, path TEXT NOT NULL, status TEXT NOT NULL, comment TEXT NOT NULL,
                 by_berth INTEGER NOT NULL, created_ms INTEGER NOT NULL, stage TEXT NOT NULL, PRIMARY KEY (repo, path));
             INSERT INTO worktrees VALUES ('/r', '/r/w', 'todo', '', 1, 7, 'ready');",
        )
        .unwrap();
    }
    let s = berthd::store::Store::open(&db).unwrap();
    assert_eq!(s.load().unwrap().len(), 1, "panes kept");
    drop(s);
    let c = rusqlite::Connection::open(&db).unwrap();
    let version: String = c
        .query_row(
            "SELECT value FROM meta WHERE key = 'schema_version'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(version, berthd::store::SCHEMA_VERSION.to_string());
    let has = |table: &str, col: &str| {
        c.prepare(&format!(
            "SELECT 1 FROM pragma_table_info('{table}') WHERE name = '{col}'"
        ))
        .unwrap()
        .exists([])
        .unwrap()
    };
    assert!(
        has("worktrees", "no_setup") && has("pane_extra", "resting") && has("pane_extra", "title")
    );
    let layouts: bool = c
        .prepare("SELECT 1 FROM sqlite_master WHERE name = 'layouts'")
        .unwrap()
        .exists([])
        .unwrap();
    assert!(!layouts, "old layouts table dropped");
    let wt: i64 = c
        .query_row("SELECT created_ms FROM worktrees", [], |r| r.get(0))
        .unwrap();
    assert_eq!(wt, 7);
    let _ = std::fs::remove_dir_all(&dir);
}

/// 换了进程的 pane：存储里「程序自己退出过」撤掉，重启后照样当作可恢复（C4）。
#[test]
fn the_exited_mark_can_be_cleared() {
    let dir = std::env::temp_dir().join(format!("berth-store-exited-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let s = berthd::store::Store::open(&dir.join("berthd.sqlite3")).unwrap();
    s.set_exited("p1", true).unwrap();
    assert!(s.extras().unwrap()["p1"].exited);
    s.set_exited("p1", false).unwrap();
    assert!(!s.extras().unwrap()["p1"].exited);
    let _ = std::fs::remove_dir_all(&dir);
}
