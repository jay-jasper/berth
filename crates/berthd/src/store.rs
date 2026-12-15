//! 持久层：只有 pane 的持久字段（ADR-0008）。SQLite 自身用 WAL 写入模式；不保存补丁历史。

use std::path::Path;

use rusqlite::{Connection, OptionalExtension, params};

use crate::state::{DurablePane, Persist};

const SCHEMA_VERSION: i64 = 1;

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("sqlite: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("database schema {0} is newer than this berthd supports ({SCHEMA_VERSION})")]
    Newer(i64),
    #[error("corrupt database: {0}")]
    Corrupt(String),
}

pub struct Store {
    conn: Connection,
}

impl Store {
    pub fn open(path: &Path) -> Result<Store, StoreError> {
        let conn = Connection::open(path)?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
             CREATE TABLE IF NOT EXISTS panes (
                 id TEXT PRIMARY KEY,
                 holder TEXT NOT NULL,
                 argv TEXT NOT NULL,
                 cwd TEXT NOT NULL,
                 created_unix_ms INTEGER NOT NULL,
                 closed_until_ms INTEGER NOT NULL DEFAULT 0
             );
             CREATE TABLE IF NOT EXISTS repos (root TEXT PRIMARY KEY);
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
        // 早先建的 panes 表没有 closed_until_ms 列（S5d）。旧版本不读它：关掉的会重新出现，不会丢。
        let has_closed = conn
            .prepare("SELECT 1 FROM pragma_table_info('panes') WHERE name = 'closed_until_ms'")?
            .exists([])?;
        if !has_closed {
            conn.execute_batch(
                "ALTER TABLE panes ADD COLUMN closed_until_ms INTEGER NOT NULL DEFAULT 0;",
            )?;
        }
        let version: Option<String> = conn
            .query_row(
                "SELECT value FROM meta WHERE key = 'schema_version'",
                [],
                |r| r.get(0),
            )
            .optional()?;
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
                       cwd = excluded.cwd, created_unix_ms = excluded.created_unix_ms,
                       closed_until_ms = 0",
                    params![
                        d.id,
                        d.holder,
                        d.argv.join("\0"),
                        d.cwd,
                        d.created_unix_ms as i64
                    ],
                )?;
            }
            Persist::Close(id, until_ms) => {
                self.conn.execute(
                    "UPDATE panes SET closed_until_ms = ?2 WHERE id = ?1",
                    params![id, i64::try_from(*until_ms).unwrap_or(i64::MAX)],
                )?;
            }
            Persist::Delete(id) => {
                self.conn
                    .execute("DELETE FROM panes WHERE id = ?1", params![id])?;
            }
        }
        Ok(())
    }

    pub fn load(&self) -> Result<Vec<DurablePane>, StoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT id, holder, argv, cwd, created_unix_ms, closed_until_ms FROM panes
             ORDER BY created_unix_ms, id",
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

    // ---- 仓库与 worktree 的元数据（S3c）：新增的表，不动 schema_version（旧版本不读它们）。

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
