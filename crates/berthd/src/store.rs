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
                 created_unix_ms INTEGER NOT NULL
             );",
        )?;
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
                       cwd = excluded.cwd, created_unix_ms = excluded.created_unix_ms",
                    params![
                        d.id,
                        d.holder,
                        d.argv.join("\0"),
                        d.cwd,
                        d.created_unix_ms as i64
                    ],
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
            "SELECT id, holder, argv, cwd, created_unix_ms FROM panes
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
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }
}
