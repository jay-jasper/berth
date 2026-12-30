//! 持久层：只有 pane 的持久字段（ADR-0008）。SQLite 自身用 WAL 写入模式；不保存补丁历史。

use std::path::Path;

use rusqlite::{Connection, OptionalExtension, params};

use crate::state::{DurablePane, Persist};

/// 数据库结构的版本。能重复执行的改动（加表、加列、去掉不用的表）放在 `current_schema` 里，每次打开都跑，
/// 不用加版本号（旧版本的 berthd 照样打得开）；不能重复执行的（改列的意思、搬数据）才加一，
/// 在 `migrate` 里加一步。
pub const SCHEMA_VERSION: i64 = 1;

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("sqlite: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error(
        "the database was written by a newer Berth (schema {0}; this berthd knows up to {SCHEMA_VERSION}): \
         upgrade Berth, or set BERTH_DATA_DIR to another directory to start fresh"
    )]
    Newer(i64),
    #[error("corrupt database: {0}")]
    Corrupt(String),
}

/// 恢复要用的（S6c）。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Extra {
    pub dir: String,
    pub agent: String,
    pub session: String,
    /// 程序自己退出过（不是机器重启弄没的）。
    pub exited: bool,
    pub title: String,
    /// 正在让它休眠、进程还没退干净：daemon 这时重启，接着把它停完，会话留着。
    pub resting: bool,
}

impl Extra {
    /// 接回会话要打的那一行；没有能接回的：没有。
    pub(crate) fn resume_line(&self) -> Option<String> {
        if !crate::daemon::valid_session(&self.session) {
            return None;
        }
        match self.agent.as_str() {
            "claude" => Some(format!("claude --resume {}", self.session)),
            "codex" => Some(format!("codex resume {}", self.session)),
            _ => None,
        }
    }
}

pub struct Store {
    conn: Connection,
}

impl Store {
    pub fn open(path: &Path) -> Result<Store, StoreError> {
        let conn = Connection::open(path)?;
        // 只给自己读写（里面有命令行、目录）。SQLite 建 -wal / -shm 时照主文件的权限，所以收紧主文件就够了；
        // 已有的 -wal / -shm 也收紧。
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let private = std::fs::Permissions::from_mode(0o600);
            for ext in ["", "-wal", "-shm"] {
                let file = std::path::PathBuf::from(format!("{}{ext}", path.display()));
                // 改不了（只读的盘、别人的文件）不拦着打开：记一笔。
                if file.exists()
                    && let Err(e) = std::fs::set_permissions(&file, private.clone())
                {
                    log::warn!("{}: {e}", file.display());
                }
            }
        }
        conn.pragma_update(None, "journal_mode", "WAL")?;
        // WAL 下 NORMAL 不会损坏数据库，断电最多丢最后几次提交；FULL 每次提交都刷盘，又在 daemon 线程上。
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);",
        )?;
        let version: Option<String> = conn
            .query_row(
                "SELECT value FROM meta WHERE key = 'schema_version'",
                [],
                |r| r.get(0),
            )
            .optional()?;
        current_schema(&conn)?;
        match version {
            None => {
                conn.execute(
                    "INSERT INTO meta (key, value) VALUES ('schema_version', ?1)",
                    params![SCHEMA_VERSION.to_string()],
                )?;
            }
            Some(v) => {
                let v: i64 = v
                    .parse()
                    .map_err(|_| StoreError::Corrupt(format!("schema_version {v:?}")))?;
                if v > SCHEMA_VERSION {
                    return Err(StoreError::Newer(v));
                }
                migrate(&conn, v)?;
            }
        }
        Ok(Store { conn })
    }

    pub fn apply(&mut self, p: &Persist) -> Result<(), StoreError> {
        match p {
            Persist::None => {}
            Persist::Save(d) => {
                self.conn.execute(
                    "INSERT INTO panes (id, holder, argv, cwd, created_unix_ms)
                     VALUES (?1, ?2, ?3, ?4, ?5)
                     ON CONFLICT(id) DO UPDATE SET
                       holder = excluded.holder, argv = excluded.argv,
                       cwd = excluded.cwd, created_unix_ms = excluded.created_unix_ms",
                    params![
                        d.id,
                        d.holder,
                        // 存盘的这份去敏（令牌、密码换成 ‹redacted›）：恢复只用程序名与会话号。
                        crate::redact::argv(&d.argv).join("\0"),
                        d.cwd,
                        d.created_unix_ms as i64
                    ],
                )?;
                self.conn
                    .execute("DELETE FROM closed_panes WHERE id = ?1", params![d.id])?;
            }
            // 关掉、等着恢复的挪到另一张表（S5d）：旧版本看不到它，当作没记录过的持有进程收养回来；
            // 之后再升级，两张表里都有的以 `panes` 为准，不会按老的到期时刻结束用户正在用的。
            Persist::Close(id, until_ms) => {
                let tx = self.conn.transaction()?;
                tx.execute(
                    "INSERT OR REPLACE INTO closed_panes
                     SELECT id, holder, argv, cwd, created_unix_ms, ?2,
                            (SELECT COALESCE(MAX(seq), 0) + 1 FROM closed_panes)
                     FROM panes WHERE id = ?1",
                    params![id, i64::try_from(*until_ms).unwrap_or(i64::MAX)],
                )?;
                tx.execute("DELETE FROM panes WHERE id = ?1", params![id])?;
                tx.commit()?;
            }
            Persist::CloseNow(id) => {
                self.conn.execute(
                    "UPDATE closed_panes SET until_ms = 1 WHERE id = ?1",
                    params![id],
                )?;
            }
            Persist::Delete(id) => {
                self.conn
                    .execute("DELETE FROM pane_extra WHERE id = ?1", params![id])?;
                self.conn
                    .execute("DELETE FROM panes WHERE id = ?1", params![id])?;
                self.conn
                    .execute("DELETE FROM closed_panes WHERE id = ?1", params![id])?;
            }
        }
        Ok(())
    }

    /// 开着的按创建的先后，然后是关掉、等着恢复的，按关掉的先后。
    pub fn load(&self) -> Result<Vec<DurablePane>, StoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT id, holder, argv, cwd, created_unix_ms, 0, 0 AS closed, created_unix_ms AS ord
             FROM panes
             UNION ALL
             SELECT id, holder, argv, cwd, created_unix_ms, until_ms, 1, seq
             FROM closed_panes WHERE id NOT IN (SELECT id FROM panes)
             ORDER BY closed, ord, id",
        )?;
        let rows = stmt.query_map([], |r| {
            let argv: String = r.get(2)?;
            Ok(DurablePane {
                id: r.get(0)?,
                holder: r.get(1)?,
                argv: if argv.is_empty() {
                    Vec::new()
                } else {
                    argv.split('\0').map(str::to_owned).collect()
                },
                cwd: r.get(3)?,
                created_unix_ms: r.get::<_, i64>(4)? as u64,
                closed_until_ms: r.get::<_, i64>(5)? as u64,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    // ---- 恢复要用的（S6c）：最后的目录、agent 的会话。

    pub fn set_dir(&self, id: &str, dir: &str) -> Result<(), StoreError> {
        self.conn.execute(
            "INSERT INTO pane_extra (id, dir) VALUES (?1, ?2)
             ON CONFLICT(id) DO UPDATE SET dir = excluded.dir",
            params![id, dir],
        )?;
        Ok(())
    }

    /// `agent` 空 = 会话结束了，忘掉它。
    pub fn set_session(&self, id: &str, agent: &str, session: &str) -> Result<(), StoreError> {
        self.conn.execute(
            "INSERT INTO pane_extra (id, agent, session) VALUES (?1, ?2, ?3)
             ON CONFLICT(id) DO UPDATE SET agent = excluded.agent, session = excluded.session",
            params![id, agent, session],
        )?;
        Ok(())
    }

    /// pane 里的程序退出了：它不是「进程不在了、可以恢复」的那种。换了进程时撤掉（`false`）。
    pub fn set_exited(&self, id: &str, exited: bool) -> Result<(), StoreError> {
        self.conn.execute(
            "INSERT INTO pane_extra (id, exited) VALUES (?1, ?2)
             ON CONFLICT(id) DO UPDATE SET exited = excluded.exited",
            params![id, i64::from(exited)],
        )?;
        Ok(())
    }

    pub fn set_resting(&self, id: &str, resting: bool) -> Result<(), StoreError> {
        self.conn.execute(
            "INSERT INTO pane_extra (id, resting) VALUES (?1, ?2)
             ON CONFLICT(id) DO UPDATE SET resting = excluded.resting",
            params![id, i64::from(resting)],
        )?;
        Ok(())
    }

    pub fn set_title(&self, id: &str, title: &str) -> Result<(), StoreError> {
        self.conn.execute(
            "INSERT INTO pane_extra (id, title) VALUES (?1, ?2)
             ON CONFLICT(id) DO UPDATE SET title = excluded.title",
            params![id, title],
        )?;
        Ok(())
    }

    /// 恢复出来的新 pane 接着用旧的那份（还没退出）。
    pub fn copy_extra(&self, from: &str, to: &str) -> Result<(), StoreError> {
        self.conn.execute(
            "INSERT OR REPLACE INTO pane_extra (id, dir, agent, session, exited, title)
             SELECT ?2, dir, agent, session, 0, title FROM pane_extra WHERE id = ?1",
            params![from, to],
        )?;
        Ok(())
    }

    /// pane id → (最后的目录, agent, 会话)。
    pub fn extras(&self) -> Result<std::collections::HashMap<String, Extra>, StoreError> {
        let mut stmt = self
            .conn
            .prepare("SELECT id, dir, agent, session, exited, title, resting FROM pane_extra")?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get(0)?,
                Extra {
                    dir: r.get(1)?,
                    agent: r.get(2)?,
                    session: r.get(3)?,
                    exited: r.get::<_, i64>(4)? != 0,
                    title: r.get(5)?,
                    resting: r.get::<_, i64>(6)? != 0,
                },
            ))
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// 工作区与标签（整份；`State::take_workspaces_blob`）。
    pub fn save_workspaces(&self, data: &[u8]) -> Result<(), StoreError> {
        self.conn.execute(
            "INSERT OR REPLACE INTO workspaces (id, data) VALUES (1, ?1)",
            params![data],
        )?;
        Ok(())
    }

    pub fn workspaces(&self) -> Result<Vec<u8>, StoreError> {
        let row = self
            .conn
            .query_row("SELECT data FROM workspaces WHERE id = 1", [], |r| r.get(0))
            .optional()?;
        Ok(row.unwrap_or_default())
    }

    // ---- 仓库与 worktree 的元数据（S3c）：新增的表，不动 schema_version（旧版本不读它们）。

    /// 编排的活（P4 K）：每件一行，`TaskInfo` 编码后整个存。
    pub fn save_task(&self, id: u64, data: &[u8]) -> Result<(), StoreError> {
        self.conn.execute(
            "INSERT INTO tasks (id, data) VALUES (?1, ?2)
             ON CONFLICT(id) DO UPDATE SET data = excluded.data",
            params![id as i64, data],
        )?;
        Ok(())
    }

    pub fn tasks(&self) -> Result<Vec<(u64, Vec<u8>)>, StoreError> {
        let mut stmt = self
            .conn
            .prepare("SELECT id, data FROM tasks ORDER BY id")?;
        let rows = stmt.query_map([], |r| Ok((r.get::<_, i64>(0)? as u64, r.get(1)?)))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    pub fn delete_task(&self, id: u64) -> Result<(), StoreError> {
        self.conn
            .execute("DELETE FROM tasks WHERE id = ?1", params![id as i64])?;
        Ok(())
    }

    pub fn repos(&self) -> Result<Vec<String>, StoreError> {
        let mut stmt = self.conn.prepare("SELECT root FROM repos ORDER BY root")?;
        let rows = stmt.query_map([], |r| r.get(0))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    pub fn add_repo(&self, root: &str) -> Result<(), StoreError> {
        self.conn.execute(
            "INSERT OR IGNORE INTO repos (root) VALUES (?1)",
            params![root],
        )?;
        Ok(())
    }

    /// 忘掉一个仓库和它的 worktree 元数据。
    pub fn remove_repo(&self, root: &str) -> Result<(), StoreError> {
        self.conn
            .execute("DELETE FROM repos WHERE root = ?1", params![root])?;
        self.conn
            .execute("DELETE FROM worktrees WHERE repo = ?1", params![root])?;
        Ok(())
    }

    pub fn worktree_meta(&self) -> Result<Vec<(String, String, WorktreeMeta)>, StoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT repo, path, status, comment, by_berth, created_ms, stage, no_setup
             FROM worktrees",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                WorktreeMeta {
                    status: r.get(2)?,
                    comment: r.get(3)?,
                    by_berth: r.get::<_, i64>(4)? != 0,
                    created_ms: r.get::<_, i64>(5)? as u64,
                    stage: r.get(6)?,
                    no_setup: r.get::<_, i64>(7)? != 0,
                },
            ))
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    pub fn save_worktree_meta(
        &self,
        repo: &str,
        path: &str,
        m: &WorktreeMeta,
    ) -> Result<(), StoreError> {
        self.conn.execute(
            "INSERT INTO worktrees
               (repo, path, status, comment, by_berth, created_ms, stage, no_setup)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
             ON CONFLICT(repo, path) DO UPDATE SET
               status = excluded.status, comment = excluded.comment,
               by_berth = excluded.by_berth, created_ms = excluded.created_ms,
               stage = excluded.stage, no_setup = excluded.no_setup",
            params![
                repo,
                path,
                m.status,
                m.comment,
                i64::from(m.by_berth),
                m.created_ms as i64,
                m.stage,
                i64::from(m.no_setup)
            ],
        )?;
        Ok(())
    }

    pub fn delete_worktree_meta(&self, repo: &str, path: &str) -> Result<(), StoreError> {
        self.conn.execute(
            "DELETE FROM worktrees WHERE repo = ?1 AND path = ?2",
            params![repo, path],
        )?;
        Ok(())
    }
}

/// Berth 给一个 worktree 记的元数据（S3c 规格 5.1）；清单本身以 git 为准。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WorktreeMeta {
    /// `todo` / `in-progress` / `in-review` / `completed`
    pub status: String,
    pub comment: String,
    pub by_berth: bool,
    pub created_ms: u64,
    /// 新建进行到哪一步（`copy` / `approve` / `setup`）；空 = 没有在新建。daemon 重启后据此标「被打断」。
    pub stage: String,
    /// 新建时要求不运行 setup（重试时仍然有效）。
    pub no_setup: bool,
}

/// 当前的结构：每次打开都跑，每一句都能重复执行（新库建成这样，早先的库补齐列、去掉旧的 layouts 表）。
fn current_schema(conn: &Connection) -> Result<(), StoreError> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
         CREATE TABLE IF NOT EXISTS panes (
             id TEXT PRIMARY KEY,
             holder TEXT NOT NULL,
             argv TEXT NOT NULL,
             cwd TEXT NOT NULL,
             created_unix_ms INTEGER NOT NULL
         );
         CREATE TABLE IF NOT EXISTS closed_panes (
             id TEXT PRIMARY KEY,
             holder TEXT NOT NULL,
             argv TEXT NOT NULL,
             cwd TEXT NOT NULL,
             created_unix_ms INTEGER NOT NULL,
             until_ms INTEGER NOT NULL,
             seq INTEGER NOT NULL
         );
         CREATE TABLE IF NOT EXISTS pane_extra (
             id TEXT PRIMARY KEY,
             dir TEXT NOT NULL DEFAULT '',
             agent TEXT NOT NULL DEFAULT '',
             session TEXT NOT NULL DEFAULT '',
             exited INTEGER NOT NULL DEFAULT 0,
             title TEXT NOT NULL DEFAULT ''
         );
         DROP TABLE IF EXISTS layouts;
         CREATE TABLE IF NOT EXISTS workspaces (id INTEGER PRIMARY KEY CHECK (id = 1), data BLOB NOT NULL);
         CREATE TABLE IF NOT EXISTS repos (root TEXT PRIMARY KEY);
         CREATE TABLE IF NOT EXISTS tasks (id INTEGER PRIMARY KEY, data BLOB NOT NULL);
         CREATE TABLE IF NOT EXISTS worktrees (
             repo TEXT NOT NULL,
             path TEXT NOT NULL,
             status TEXT NOT NULL,
             comment TEXT NOT NULL,
             by_berth INTEGER NOT NULL,
             created_ms INTEGER NOT NULL,
             stage TEXT NOT NULL,
             no_setup INTEGER NOT NULL DEFAULT 0,
             PRIMARY KEY (repo, path)
         );",
    )?;
    // 早先建的 worktrees 表没有 no_setup 列：补上。
    let has_no_setup = conn
        .prepare("SELECT 1 FROM pragma_table_info('worktrees') WHERE name = 'no_setup'")?
        .exists([])?;
    if !has_no_setup {
        conn.execute_batch(
            "ALTER TABLE worktrees ADD COLUMN no_setup INTEGER NOT NULL DEFAULT 0;",
        )?;
    }
    // 早先建的 pane_extra 没有这两列（S6c 终审）。
    for (col, decl) in [
        ("exited", "INTEGER NOT NULL DEFAULT 0"),
        ("title", "TEXT NOT NULL DEFAULT ''"),
        ("resting", "INTEGER NOT NULL DEFAULT 0"),
    ] {
        let has = conn
            .prepare(&format!(
                "SELECT 1 FROM pragma_table_info('pane_extra') WHERE name = '{col}'"
            ))?
            .exists([])?;
        if !has {
            conn.execute_batch(&format!("ALTER TABLE pane_extra ADD COLUMN {col} {decl};"))?;
        }
    }
    Ok(())
}

/// 从 `from` 一步一步升到 `SCHEMA_VERSION`：每一步在一个事务里做完，连同改版本号。
fn migrate(conn: &Connection, from: i64) -> Result<(), StoreError> {
    for v in from..SCHEMA_VERSION {
        let tx = conn.unchecked_transaction()?;
        step(&tx, v)?;
        tx.execute(
            "UPDATE meta SET value = ?1 WHERE key = 'schema_version'",
            params![(v + 1).to_string()],
        )?;
        tx.commit()?;
    }
    Ok(())
}

/// 从 `v` 升到 `v + 1` 的那一步（不能重复执行的改动）。现在还没有。
fn step(_tx: &Connection, v: i64) -> Result<(), StoreError> {
    Err(StoreError::Corrupt(format!("no migration from schema {v}")))
}
