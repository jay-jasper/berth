//! daemon 启动时重新连上存活的持有进程（ADR-0009、规格 5.3）。

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use berth_pty::client::HolderInfo;

use crate::pane::{PaneEvent, PaneIo};
use crate::state::{DurablePane, PaneRec};
use berth_client::paths::Paths;

const RECONNECT_TIMEOUT: Duration = Duration::from_secs(2);

/// 一条恢复连接的代次与事件回调。
pub type Sink = (u64, Box<dyn Fn(PaneEvent) + Send>);

pub struct RecoveredPane {
    pub rec: PaneRec,
    pub live: Option<(HolderInfo, PaneIo)>,
    /// 运行目录里扫到、但不在记录里的（daemon 在写记录前崩溃）。
    pub adopted: bool,
    /// 这条连接的代次（daemon 据此丢弃旧连接迟到的事件）。
    pub generation: u64,
    /// 关掉了、留到什么时候（S5d；0 = 没关）。
    pub closed_until_ms: u64,
}

/// 运行目录里本 daemon 前缀的持有进程 socket 对应的 pane id（只在 Unix 上能列举）。
fn scan(paths: &Paths) -> Vec<String> {
    #[cfg(unix)]
    {
        let prefix = format!("berthd-{}-", paths.tag());
        let Ok(dir) = std::fs::read_dir(&paths.run_dir) else {
            return Vec::new();
        };
        dir.filter_map(|e| e.ok())
            .filter_map(|e| {
                let name = e.file_name().into_string().ok()?;
                let id = name.strip_prefix(&prefix)?.strip_suffix(".sock")?;
                (!id.is_empty()).then(|| id.to_string())
            })
            .collect()
    }
    #[cfg(windows)]
    {
        let _ = paths;
        Vec::new()
    }
}

/// `sink(pane_id)` 返回该连接的代次与事件回调。
pub fn recover(
    paths: &Paths,
    records: Vec<DurablePane>,
    sink: &mut dyn FnMut(&str) -> Sink,
    resume: &dyn Fn(&str) -> u64,
) -> Vec<RecoveredPane> {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64);
    let known: Vec<String> = records.iter().map(|d| d.id.clone()).collect();
    let mut todo: Vec<(DurablePane, bool)> = records.into_iter().map(|d| (d, false)).collect();
    for id in scan(paths) {
        if !known.contains(&id) {
            todo.push((
                DurablePane {
                    holder: paths.holder_id(&id),
                    id,
                    argv: Vec::new(),
                    cwd: String::new(),
                    created_unix_ms: now,
                    closed_until_ms: 0,
                },
                true,
            ));
        }
    }
    // 并行重连：每条记录最多等 RECONNECT_TIMEOUT，串行的话失效记录一多启动就很慢。
    let attempts: Vec<_> = todo
        .into_iter()
        .map(|(d, adopted)| {
            let id = d.id.clone();
            let (generation, events) = sink(&id);
            // 有检查点：只要它之后的字节；没有：持有进程缓冲里的全部。
            let from = resume(&id);
            let socket = paths.holder_socket(&id).map_err(|e| e.to_string());
            let handle = std::thread::spawn(move || {
                socket.and_then(|s| PaneIo::connect(&s, from, RECONNECT_TIMEOUT, events))
            });
            (d, adopted, generation, handle)
        })
        .collect();
    let mut out = Vec::new();
    for (d, adopted, generation, handle) in attempts {
        let id = d.id.clone();
        let closed_until_ms = d.closed_until_ms;
        let mut rec = PaneRec::from_durable(d);
        let live = handle
            .join()
            .unwrap_or_else(|_| Err("reconnect thread panicked".into()));
        match live {
            Ok((info, io)) => {
                rec.alive = true;
                rec.cols = info.cols;
                rec.rows = info.rows;
                out.push(RecoveredPane {
                    rec,
                    live: Some((info, io)),
                    adopted,
                    generation,
                    closed_until_ms,
                });
            }
            Err(e) => {
                if adopted {
                    // 扫到的 socket 连不上：多半是持有进程已经结束留下的文件，不补记录。
                    continue;
                }
                log::info!("pane {id}: holder is gone ({e})");
                out.push(RecoveredPane {
                    rec,
                    live: None,
                    adopted,
                    generation,
                    closed_until_ms,
                });
            }
        }
    }
    out
}
