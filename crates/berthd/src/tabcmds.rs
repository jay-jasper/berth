//! 工作区与标签的命令（工作区与标签页规格 5.2、5.4）。

use berth_i18n::tr;
use term_proto::msg::command_envelope::Command;
use term_proto::msg::{ClientKind, Reason, Tab, tab::Kind};

use crate::daemon::{Daemon, rejected};

impl Daemon {
    /// 在 pane 里运行的命令只许动它所在工作区的标签。
    fn tab_scope(&self, from_pane: &str, ws: &str) -> Result<(), String> {
        if from_pane.is_empty() {
            return Ok(());
        }
        let own = self
            .state
            .workspaces
            .workspace_of_pane(from_pane)
            .map(|w| w.id.clone());
        match own {
            Some(own) if own == ws => Ok(()),
            _ => Err(tr!("在 pane 里只能动自己所在工作区的标签").into()),
        }
    }

    fn ws_of_tab(&self, tab: &str) -> Option<String> {
        self.state
            .workspaces
            .list()
            .iter()
            .find(|w| w.tabs.iter().any(|t| t.id == tab))
            .map(|w| w.id.clone())
    }

    /// 标签相关的命令：处理了返回 true（已经回复）。
    pub(crate) fn tab_command(&mut self, conn: u64, cmd_id: u64, cmd: &Command) -> bool {
        let epoch = self.state.epoch();
        let fail = |d: &mut Daemon, reason: Reason, msg: String| {
            d.send(conn, rejected(cmd_id, reason, msg, epoch));
        };
        let result: Result<(Vec<String>, String), (Reason, String)> = match cmd {
            Command::SaveWindows(w) => {
                if self.conn_kinds.get(&conn) != Some(&ClientKind::App) {
                    fail(self, Reason::Invalid, tr!("只有窗口能存窗口列表").into());
                    return true;
                }
                let change = self.state.windows_changed(w.windows.clone());
                self.commit(change);
                Ok((Vec::new(), String::new()))
            }
            Command::TabNew(t) => {
                let tab = t.tab.clone().unwrap_or_default();
                match (&tab.kind, self.tab_scope(&t.from_pane, &t.workspace)) {
                    (_, Err(why)) => Err((Reason::Invalid, why)),
                    (Some(Kind::Terminal(_)), _) => {
                        Err((Reason::Invalid, tr!("终端标签用 NewPane 开").into()))
                    }
                    _ => self
                        .state
                        .workspaces
                        .new_tab(
                            &t.workspace,
                            Tab {
                                id: String::new(),
                                ..tab
                            },
                            &t.after,
                        )
                        .map(|id| (vec![t.workspace.clone()], id))
                        .map_err(|e| (Reason::NotFound, e)),
                }
            }
            Command::TabClose(t) => match self.ws_of_tab(&t.tab) {
                None => Err((Reason::NotFound, format!("no tab {:?}", t.tab))),
                Some(ws) => match self.tab_scope(&t.from_pane, &ws) {
                    Err(why) => Err((Reason::Invalid, why)),
                    Ok(()) => match self.state.workspaces.close_tab(&t.tab) {
                        Ok((ws, panes)) => {
                            // 终端标签：关掉里面的 pane（能撤销），最后一个关了标签就没了。
                            for p in panes {
                                self.close_with_undo(&p);
                            }
                            Ok((vec![ws], String::new()))
                        }
                        Err(e) => Err((Reason::NotFound, e)),
                    },
                },
            },
            Command::TabSelect(t) => match self.tab_scope(&t.from_pane, &t.workspace) {
                Err(why) => Err((Reason::Invalid, why)),
                Ok(()) => self
                    .state
                    .workspaces
                    .select(&t.workspace, &t.tab)
                    .map(|()| (vec![t.workspace.clone()], String::new()))
                    .map_err(|e| (Reason::NotFound, e)),
            },
            Command::TabMove(t) => match self.ws_of_tab(&t.tab) {
                None => Err((Reason::NotFound, format!("no tab {:?}", t.tab))),
                Some(ws) => match self.tab_scope(&t.from_pane, &ws) {
                    Err(why) => Err((Reason::Invalid, why)),
                    Ok(()) => self
                        .state
                        .workspaces
                        .move_tab(&t.tab, t.index as usize)
                        .map(|ws| (vec![ws], String::new()))
                        .map_err(|e| (Reason::NotFound, e)),
                },
            },
            Command::TabRename(t) => match self.ws_of_tab(&t.tab) {
                None => Err((Reason::NotFound, format!("no tab {:?}", t.tab))),
                Some(ws) => match self.tab_scope(&t.from_pane, &ws) {
                    Err(why) => Err((Reason::Invalid, why)),
                    Ok(()) => self
                        .state
                        .workspaces
                        .rename(&t.tab, &t.title)
                        .map(|ws| (vec![ws], String::new()))
                        .map_err(|e| (Reason::NotFound, e)),
                },
            },
            Command::TabSetLayout(t) => {
                let Some(ws) = self.ws_of_tab(&t.tab) else {
                    fail(self, Reason::NotFound, format!("no tab {:?}", t.tab));
                    return true;
                };
                let layout = t.layout.clone().unwrap_or_default();
                let in_ws = |p: &str| {
                    self.state
                        .workspaces
                        .workspace_of_pane(p)
                        .is_some_and(|w| w.id == ws)
                };
                // 只能在同一个工作区里挪：先算好每个 pane 在不在，再改。
                let members: Vec<String> =
                    crate::workspaces::leaves(layout.root.as_ref().unwrap_or(&Default::default()))
                        .into_iter()
                        .filter(|p| in_ws(p))
                        .collect();
                match self
                    .state
                    .workspaces
                    .set_layout(&t.tab, layout, |p| members.iter().any(|m| m == p))
                {
                    Ok((ws, dropped)) => {
                        // 被挤出去的 pane：各开一个终端标签（每个 pane 都在某个标签里）。
                        let mut changed = vec![ws.clone()];
                        for p in dropped {
                            if let Some(key) = self.state.workspaces.get(&ws).map(|w| {
                                match w.worktree.is_empty() {
                                    true => crate::workspaces::Key::Folder {
                                        path: w.path.clone(),
                                    },
                                    false => crate::workspaces::Key::Worktree {
                                        id: w.worktree.clone(),
                                        path: w.path.clone(),
                                    },
                                }
                            }) {
                                changed.extend(self.state.workspaces.add_pane(&p, &key, ""));
                            }
                        }
                        Ok((changed, String::new()))
                    }
                    Err(e) => Err((Reason::Invalid, e)),
                }
            }
            _ => return false,
        };
        match result {
            Ok((changed, reply)) => {
                let change = self.state.workspaces_changed(changed);
                self.commit(change);
                self.ack(conn, cmd_id, reply);
            }
            Err((reason, msg)) => fail(self, reason, msg),
        }
        true
    }
}
