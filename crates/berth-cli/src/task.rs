//! `berth task`：编排协议（P4 K）。开一件活、交给一个 pane、交回执、等、列出。

use berth_i18n::tr;
use std::time::{Duration, Instant};

use berth_client::paths::Paths;
use term_proto::msg::{
    DispatchInfo, DispatchState, TaskDone, TaskInfo, TaskList, TaskNew, TaskRequest, TaskSend,
    request, response, task_request::Op,
};

use crate::cli::TaskCmd;
use crate::commands::{Fail, connect};

const TIMEOUT: Duration = Duration::from_secs(30);

fn ask(paths: &Paths, op: Op) -> Result<term_proto::msg::TaskReply, Fail> {
    let req = request::Req::Task(TaskRequest { op: Some(op) });
    match connect(paths)?.request(req, TIMEOUT)? {
        response::Resp::Task(r) => Ok(r),
        _ => Err(Fail::new(tr!("意外的响应"))),
    }
}

fn state(d: &DispatchInfo) -> DispatchState {
    DispatchState::try_from(d.state).unwrap_or(DispatchState::Unknown)
}

fn state_word(s: DispatchState) -> &'static str {
    match s {
        DispatchState::Queued => "queued",
        DispatchState::Sent => "sent",
        DispatchState::Done => "done",
        DispatchState::Ended => "ended",
        DispatchState::Failed => "failed",
        DispatchState::Unknown => "unknown",
    }
}

/// 派出去过、手上没有还在做的：这件活有了结果（交了回执、结束了没交、或者失败了）。
fn finished(t: &TaskInfo) -> bool {
    !t.dispatches.is_empty()
        && t.dispatches
            .iter()
            .all(|d| !matches!(state(d), DispatchState::Queued | DispatchState::Sent))
}

fn json(t: &TaskInfo) -> serde_json::Value {
    serde_json::json!({
        "id": t.id,
        "run": t.run,
        "text": t.text,
        "coordinator": t.coordinator,
        "created_unix_ms": t.created_unix_ms,
        "dispatches": t.dispatches.iter().map(|d| serde_json::json!({
            "id": d.id,
            "pane": d.pane,
            "state": state_word(state(d)),
            "result": d.result,
            "note": d.note,
            "created_unix_ms": d.created_unix_ms,
            "finished_unix_ms": d.finished_unix_ms,
        })).collect::<Vec<_>>(),
    })
}

fn line(t: &TaskInfo) -> String {
    let first = t.text.lines().next().unwrap_or("");
    let ds: Vec<String> = t
        .dispatches
        .iter()
        .map(|d| {
            let mut s = format!("{}@{} {}", d.id, d.pane, state_word(state(d)));
            if let Some(r) = d.result.lines().next().filter(|r| !r.is_empty()) {
                s.push_str(&tr!("：{r}", r = r));
            } else if !d.note.is_empty() {
                s.push_str(&tr!("（{note}）", note = d.note));
            }
            s
        })
        .collect();
    format!("{}\t[{}]\t{first}\t{}", t.id, t.run, ds.join(" | "))
}

pub fn run(paths: &Paths, cmd: TaskCmd) -> Result<(), Fail> {
    match cmd {
        TaskCmd::New { text, run, quiet } => {
            let run = run.unwrap_or_default();
            let r = ask(paths, Op::New(TaskNew { text, run, quiet }))?;
            println!("{}", r.id);
        }
        TaskCmd::Send { task, to } => {
            let r = ask(paths, Op::Send(TaskSend { task, pane: to }))?;
            println!("{}", r.id);
        }
        TaskCmd::Done {
            dispatch,
            result,
            result_file,
        } => {
            let result = match (result, result_file) {
                (Some(r), None) => r,
                (None, Some(f)) => std::fs::read_to_string(&f)
                    .map_err(|e| Fail::new(format!("{}: {e}", f.display())))?,
                (None, None) => String::new(),
                (Some(_), Some(_)) => {
                    return Err(Fail::usage(tr!("--result 与 --result-file 只能给一个")));
                }
            };
            ask(paths, Op::Done(TaskDone { dispatch, result }))?;
        }
        TaskCmd::Ls { run, json: as_json } => {
            let r = ask(
                paths,
                Op::List(TaskList {
                    run: run.unwrap_or_default(),
                    tasks: Vec::new(),
                }),
            )?;
            if as_json {
                let all: Vec<_> = r.tasks.iter().map(json).collect();
                crate::json::emit(serde_json::Value::Array(all));
            } else {
                for t in &r.tasks {
                    println!("{}", line(t));
                }
            }
        }
        TaskCmd::Wait {
            tasks,
            any,
            timeout,
            json: as_json,
        } => {
            if tasks.is_empty() {
                return Err(Fail::usage(tr!("要给 task 编号")));
            }
            let deadline = timeout.map(|s| Instant::now() + Duration::from_secs(s));
            // 一直连着收 daemon 的状态推送：有变化（活做完、pane 状态变了）就再问一次，没有就等着。
            let mut watch = Watch::new(paths)?;
            loop {
                let r = ask(
                    paths,
                    Op::List(TaskList {
                        run: String::new(),
                        tasks: tasks.clone(),
                    }),
                )?;
                if let Some(missing) = tasks
                    .iter()
                    .find(|id| !r.tasks.iter().any(|t| t.id == **id))
                {
                    return Err(Fail::new(tr!("没有 task {missing}", missing = missing)));
                }
                // 还没派出去的活不会自己有结果：别一直等。
                if let Some(t) = r.tasks.iter().find(|t| t.dispatches.is_empty()) {
                    return Err(Fail::usage(tr!(
                        "task {id} 还没派出去（先 berth task send）",
                        id = t.id
                    )));
                }
                let done: Vec<&TaskInfo> = r.tasks.iter().filter(|t| finished(t)).collect();
                let enough = match any {
                    true => !done.is_empty(),
                    false => done.len() == r.tasks.len(),
                };
                if enough {
                    if as_json {
                        let all: Vec<_> = done.into_iter().map(json).collect();
                        crate::json::emit(serde_json::Value::Array(all));
                    } else {
                        for t in done {
                            println!("{}", line(t));
                        }
                    }
                    return Ok(());
                }
                if deadline.is_some_and(|d| Instant::now() >= d) {
                    // 和 `pane wait` 的超时同一个退出码（docs/10 第 4 节）。
                    return Err(Fail {
                        code: 6,
                        msg: tr!("等到时限了，还没做完").into(),
                    });
                }
                watch.until_change();
            }
        }
    }
    Ok(())
}

/// 收 daemon 状态推送的一条连接，用来等「有变化了再问」。
pub struct Watch<'a> {
    paths: &'a berth_client::paths::Paths,
    conn: Option<berth_client::client::Client>,
    last: Instant,
}

impl<'a> Watch<'a> {
    pub fn new(paths: &'a berth_client::paths::Paths) -> Result<Watch<'a>, Fail> {
        Ok(Watch {
            paths,
            conn: Some(crate::commands::connect(paths)?),
            last: Instant::now(),
        })
    }

    /// 等下一个状态变化（最多 1 秒，兜底再问一次）。两次之间至少隔 250 毫秒：标题一直在变的 pane
    /// 不会让人一秒问几十次。连接断了（daemon 重启）隔 300 毫秒重连。
    pub fn until_change(&mut self) {
        match &mut self.conn {
            Some(c) => {
                let epoch = c.snapshot().epoch;
                match c.wait(Duration::from_secs(1), |s| s.epoch != epoch) {
                    Ok(()) | Err(berth_client::client::ClientError::Timeout) => {}
                    Err(_) => {
                        self.conn = None;
                        std::thread::sleep(Duration::from_millis(300));
                    }
                }
            }
            None => {
                std::thread::sleep(Duration::from_millis(300));
                self.conn = crate::commands::connect(self.paths).ok();
            }
        }
        std::thread::sleep(Duration::from_millis(250).saturating_sub(self.last.elapsed()));
        self.last = Instant::now();
    }
}
