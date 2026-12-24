//! 工作区与标签（工作区与标签页规格 5.1）：pane 归属、标签的增删改、分屏树里放进 / 拿掉 pane。
//! 纯数据，不碰进程与连接；`State` 拿它生成补丁，daemon 存盘。

use term_proto::msg::{
    LayoutNode, Tab, WindowLayout, WindowView, Workspace, WorkspaceStore, tab::Kind,
};

/// 一个 pane 该归到哪个工作区。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Key {
    Worktree { id: String, path: String },
    Folder { path: String },
}

pub fn ws_id(key: &Key) -> String {
    match key {
        Key::Worktree { id, .. } => format!("wt:{id}"),
        Key::Folder { path } => format!("dir:{:016x}", berth_client::paths::fnv1a(path.as_bytes())),
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Workspaces {
    list: Vec<Workspace>,
    windows: Vec<WindowView>,
    next_tab: u64,
}

fn tab_id(n: u64) -> String {
    format!("t{n}")
}

fn terminal(pane: &str) -> Kind {
    Kind::Terminal(WindowLayout {
        root: Some(LayoutNode {
            pane: pane.into(),
            ..Default::default()
        }),
        focused: pane.into(),
    })
}

/// `pane` 是不是在 `dir` 里（或就是它）：按路径分段比，`/rx` 不在 `/r` 里。
fn within(path: &str, dir: &str) -> bool {
    // Windows：两种分隔符都认，不分大小写。
    let norm = |s: &str| {
        let s = s.trim_end_matches(['/', '\\']);
        if cfg!(windows) {
            s.to_lowercase()
        } else {
            s.to_string()
        }
    };
    let (p, d) = (norm(path), norm(dir));
    p == d
        || p.strip_prefix(&d)
            .is_some_and(|rest| rest.starts_with('/') || rest.starts_with('\\'))
}

/// 一个工作区最多这么多标签；标签名最多这么多字；文件标签的路径最多这么多字节。
pub const MAX_TABS: usize = 200;
const MAX_TITLE: usize = 80;
const MAX_PATH: usize = 4096;

/// 标签名：去掉控制字符，截到 `MAX_TITLE` 个字。
fn clean_title(t: &str) -> String {
    t.chars()
        .filter(|c| !c.is_control())
        .take(MAX_TITLE)
        .collect()
}

/// 在 `focused` 那一栏右边分出 `pane`（找不到 focused 就分在整棵树右边）。
fn insert_right(root: LayoutNode, focused: &str, pane: &str) -> LayoutNode {
    fn walk(n: LayoutNode, focused: &str, pane: &str, done: &mut bool) -> LayoutNode {
        if *done {
            return n;
        }
        if n.children.is_empty() {
            if n.pane == focused {
                *done = true;
                let size = n.size;
                return LayoutNode {
                    vertical: false,
                    children: vec![
                        LayoutNode { size: 0, ..n },
                        LayoutNode {
                            pane: pane.into(),
                            ..Default::default()
                        },
                    ],
                    size,
                    ..Default::default()
                };
            }
            return n;
        }
        let children = n
            .children
            .into_iter()
            .map(|c| walk(c, focused, pane, done))
            .collect();
        LayoutNode { children, ..n }
    }
    let mut done = false;
    let out = walk(root.clone(), focused, pane, &mut done);
    if done {
        return out;
    }
    LayoutNode {
        vertical: false,
        children: vec![
            root,
            LayoutNode {
                pane: pane.into(),
                ..Default::default()
            },
        ],
        ..Default::default()
    }
}

/// 拿掉一个叶子；只剩一个孩子的那一层收起来；树空了是 None。
fn remove_leaf(n: LayoutNode, pane: &str) -> Option<LayoutNode> {
    if n.children.is_empty() {
        return (n.pane != pane).then_some(n);
    }
    let size = n.size;
    let mut kids: Vec<LayoutNode> = n
        .children
        .into_iter()
        .filter_map(|c| remove_leaf(c, pane))
        .collect();
    match kids.len() {
        0 => None,
        1 => {
            let mut only = kids.remove(0);
            only.size = size;
            Some(only)
        }
        _ => Some(LayoutNode {
            children: kids,
            ..n
        }),
    }
}

impl Workspaces {
    pub fn load(s: WorkspaceStore) -> Workspaces {
        Workspaces {
            list: s.workspaces,
            windows: s.windows,
            next_tab: s.next_tab,
        }
    }

    pub fn to_store(&self) -> WorkspaceStore {
        WorkspaceStore {
            workspaces: self.list.clone(),
            windows: self.windows.clone(),
            next_tab: self.next_tab,
        }
    }

    pub fn list(&self) -> &[Workspace] {
        &self.list
    }

    pub fn windows(&self) -> &[WindowView] {
        &self.windows
    }

    pub fn get(&self, id: &str) -> Option<&Workspace> {
        self.list.iter().find(|w| w.id == id)
    }

    fn get_mut(&mut self, id: &str) -> Option<&mut Workspace> {
        self.list.iter_mut().find(|w| w.id == id)
    }

    /// 标签在哪个工作区：(工作区下标, 标签下标)。
    fn find_tab(&self, tab: &str) -> Option<(usize, usize)> {
        self.list
            .iter()
            .enumerate()
            .find_map(|(i, w)| w.tabs.iter().position(|t| t.id == tab).map(|j| (i, j)))
    }

    /// pane 的工作区：给了 worktree 就是它；否则 cwd 落在哪个已有的目录工作区里（取最深的）；都没有就新建，目录取 cwd 所在的 git 仓库根（不是仓库取 cwd）。
    pub fn key_for(
        &self,
        worktree: Option<(&str, &str)>,
        cwd: &str,
        repo_root: impl Fn(&str) -> Option<String>,
    ) -> Key {
        if let Some((id, path)) = worktree.filter(|(id, _)| !id.is_empty()) {
            return Key::Worktree {
                id: id.into(),
                path: path.into(),
            };
        }
        // 在仓库里：只认仓库根之内的目录工作区（上级目录的不吞掉下面的仓库）；没有就用仓库根。
        let root = repo_root(cwd);
        let known = self
            .list
            .iter()
            .filter(|w| w.worktree.is_empty() && within(cwd, &w.path))
            .filter(|w| root.as_deref().is_none_or(|r| within(&w.path, r)))
            .max_by_key(|w| w.path.len());
        if let Some(w) = known {
            return Key::Folder {
                path: w.path.clone(),
            };
        }
        Key::Folder {
            path: root.unwrap_or_else(|| cwd.to_string()),
        }
    }

    /// 没有就建一个空的工作区（定档位用）。
    pub fn ensure_key(&mut self, key: &Key) {
        self.ensure(key);
    }

    fn ensure(&mut self, key: &Key) -> usize {
        let id = ws_id(key);
        if let Some(i) = self.list.iter().position(|w| w.id == id) {
            return i;
        }
        let (worktree, path) = match key {
            Key::Worktree { id, path } => (id.clone(), path.clone()),
            Key::Folder { path } => (String::new(), path.clone()),
        };
        self.list.push(Workspace {
            id,
            worktree,
            path,
            tabs: Vec::new(),
            active: String::new(),
            level: 0,
        });
        self.list.len() - 1
    }

    fn next_id(&mut self) -> String {
        self.next_tab += 1;
        tab_id(self.next_tab)
    }

    /// 放进一个标签：`tab` 是已有的终端标签就在它当前栏右边分，否则新开一个终端标签。返回变了的工作区 id。
    pub fn add_pane(&mut self, pane: &str, key: &Key, tab: &str) -> Vec<String> {
        if self.workspace_of_pane(pane).is_some() {
            return Vec::new();
        }
        let i = self.ensure(key);
        let into = self.list[i]
            .tabs
            .iter_mut()
            .find(|t| !tab.is_empty() && t.id == tab);
        if let Some(Tab {
            kind: Some(Kind::Terminal(l)),
            ..
        }) = into
        {
            let root = l.root.take().unwrap_or_default();
            l.root = Some(insert_right(root, &l.focused.clone(), pane));
            l.focused = pane.into();
        } else {
            let id = self.next_id();
            let w = &mut self.list[i];
            w.tabs.push(Tab {
                id: id.clone(),
                title: String::new(),
                kind: Some(terminal(pane)),
            });
            w.active = id;
        }
        vec![self.list[i].id.clone()]
    }

    /// 关掉的 pane 从树里拿掉；终端标签空了就关掉它。返回变了的工作区 id。
    pub fn remove_pane(&mut self, pane: &str) -> Vec<String> {
        let mut changed = Vec::new();
        for w in &mut self.list {
            let mut hit = false;
            w.tabs.retain_mut(|t| {
                let Some(Kind::Terminal(l)) = &mut t.kind else {
                    return true;
                };
                let Some(root) = l.root.take() else {
                    return false;
                };
                if !leaves(&root).iter().any(|p| p == pane) {
                    l.root = Some(root);
                    return true;
                }
                hit = true;
                match remove_leaf(root, pane) {
                    Some(r) => {
                        if l.focused == pane {
                            l.focused = leaves(&r).into_iter().next().unwrap_or_default();
                        }
                        l.root = Some(r);
                        true
                    }
                    None => false,
                }
            });
            if hit {
                if !w.tabs.iter().any(|t| t.id == w.active) {
                    w.active = w.tabs.last().map(|t| t.id.clone()).unwrap_or_default();
                }
                changed.push(w.id.clone());
            }
        }
        self.drop_empty();
        changed
    }

    /// 没有标签的目录工作区去掉（worktree 的留着：侧栏还列 worktree；改过放手程度的也留着：那个目录里的 Chat 还要用）。
    /// 调用方对 `get` 不到的 id 发 RemoveWorkspace。
    fn drop_empty(&mut self) {
        self.list
            .retain(|w| !(w.worktree.is_empty() && w.tabs.is_empty() && w.level == 0));
    }

    /// 恢复出来的 `new` 顶替 `old`：`new` 从它被放进的地方拿掉，`old` 的位置换成 `new`。`old` 不在树里就不动。
    pub fn replace_pane(&mut self, old: &str, new: &str) -> Vec<String> {
        fn rename(n: &mut LayoutNode, old: &str, new: &str) -> bool {
            if n.children.is_empty() {
                let hit = n.pane == old;
                if hit {
                    n.pane = new.into();
                }
                return hit;
            }
            n.children.iter_mut().any(|c| rename(c, old, new))
        }
        if old == new || self.workspace_of_pane(old).is_none() {
            return Vec::new();
        }
        let mut changed = self.remove_pane(new);
        for w in &mut self.list {
            for t in &mut w.tabs {
                if let Some(Kind::Terminal(l)) = &mut t.kind
                    && l.root.as_mut().is_some_and(|r| rename(r, old, new))
                {
                    if l.focused == old {
                        l.focused = new.into();
                    }
                    if !changed.contains(&w.id) {
                        changed.push(w.id.clone());
                    }
                }
            }
        }
        changed
    }

    /// 这个 pane 在哪个终端标签里。
    pub fn tab_of(&self, pane: &str) -> Option<String> {
        self.list
            .iter()
            .flat_map(|w| &w.tabs)
            .find_map(|t| match &t.kind {
                Some(Kind::Terminal(l))
                    if l.root
                        .as_ref()
                        .is_some_and(|r| leaves(r).iter().any(|p| p == pane)) =>
                {
                    Some(t.id.clone())
                }
                _ => None,
            })
    }

    /// 标签所在工作区的键：在标签里新建的 pane 归这个工作区（不管它的当前目录在哪）。
    pub fn key_of_tab(&self, tab: &str) -> Option<Key> {
        let (i, _) = self.find_tab(tab)?;
        let w = &self.list[i];
        Some(match w.worktree.is_empty() {
            true => Key::Folder {
                path: w.path.clone(),
            },
            false => Key::Worktree {
                id: w.worktree.clone(),
                path: w.path.clone(),
            },
        })
    }

    pub fn workspace_of_pane(&self, pane: &str) -> Option<&Workspace> {
        self.list.iter().find(|w| {
            w.tabs.iter().any(|t| match &t.kind {
                Some(Kind::Terminal(l)) => l
                    .root
                    .as_ref()
                    .is_some_and(|r| leaves(r).iter().any(|p| p == pane)),
                _ => false,
            })
        })
    }

    /// 新标签（改动、文件，或布局模板的终端），返回标签 id。
    pub fn new_tab(&mut self, ws: &str, tab: Tab, after: &str) -> Result<String, String> {
        if self.get(ws).is_none() {
            return Err(format!("no workspace {ws:?}"));
        }
        if tab.kind.is_none() {
            return Err("tab has no kind".into());
        }
        // 来自命令行、别的客户端：名字去掉控制字符，路径不能太长、不能带控制字符，标签不能无限多。
        if let Some(Kind::File(f)) = &tab.kind
            && (f.path.len() > MAX_PATH || f.path.chars().any(char::is_control))
        {
            return Err("bad file path".into());
        }
        if self.get(ws).is_some_and(|w| w.tabs.len() >= MAX_TABS) {
            return Err(format!("at most {MAX_TABS} tabs in a workspace"));
        }
        let tab = Tab {
            title: clean_title(&tab.title),
            ..tab
        };
        let id = self.next_id();
        let w = self.get_mut(ws).expect("checked");
        let at = w
            .tabs
            .iter()
            .position(|t| t.id == after)
            .map_or(w.tabs.len(), |i| i + 1);
        w.tabs.insert(
            at,
            Tab {
                id: id.clone(),
                ..tab
            },
        );
        w.active = id.clone();
        Ok(id)
    }

    /// 关掉一个标签：改动 / 文件标签直接拿掉，返回 (工作区, [])；终端标签返回它里面的 pane（调用方去关它们，最后一个关了标签就没了）。
    pub fn close_tab(&mut self, tab: &str) -> Result<(String, Vec<String>), String> {
        let (i, j) = self
            .find_tab(tab)
            .ok_or_else(|| format!("no tab {tab:?}"))?;
        let w = &mut self.list[i];
        if let Some(Kind::Terminal(l)) = &w.tabs[j].kind {
            return Ok((
                w.id.clone(),
                l.root.as_ref().map(leaves).unwrap_or_default(),
            ));
        }
        w.tabs.remove(j);
        if w.active == tab {
            w.active = w
                .tabs
                .get(j)
                .or(w.tabs.last())
                .map(|t| t.id.clone())
                .unwrap_or_default();
        }
        let id = w.id.clone();
        self.drop_empty();
        Ok((id, Vec::new()))
    }

    pub fn select(&mut self, ws: &str, tab: &str) -> Result<(), String> {
        let w = self
            .get_mut(ws)
            .ok_or_else(|| format!("no workspace {ws:?}"))?;
        if !w.tabs.iter().any(|t| t.id == tab) {
            return Err(format!("no tab {tab:?} in {ws:?}"));
        }
        w.active = tab.into();
        Ok(())
    }

    pub fn move_tab(&mut self, tab: &str, index: usize) -> Result<String, String> {
        let (i, j) = self
            .find_tab(tab)
            .ok_or_else(|| format!("no tab {tab:?}"))?;
        let w = &mut self.list[i];
        let t = w.tabs.remove(j);
        w.tabs.insert(index.min(w.tabs.len()), t);
        Ok(w.id.clone())
    }

    /// 改放手程度（0 谨慎、1 常规、2 放手）。
    pub fn set_level(&mut self, ws: &str, level: u32) -> Result<String, String> {
        if level > 2 {
            return Err(format!("no level {level}"));
        }
        let w = self
            .list
            .iter_mut()
            .find(|w| w.id == ws)
            .ok_or_else(|| format!("no workspace {ws:?}"))?;
        w.level = level;
        let id = w.id.clone();
        // 改回谨慎的空目录工作区不再留着。
        self.drop_empty();
        Ok(id)
    }

    /// 这个 pane 所在工作区的放手程度（不在哪个工作区：谨慎）。
    pub fn level_of_pane(&self, pane: &str) -> u32 {
        self.workspace_of_pane(pane).map_or(0, |w| w.level)
    }

    /// 这个 worktree 的工作区的放手程度。
    pub fn level_of_worktree(&self, id: &str) -> u32 {
        self.list
            .iter()
            .find(|w| w.worktree == id)
            .map_or(0, |w| w.level)
    }

    pub fn rename(&mut self, tab: &str, title: &str) -> Result<String, String> {
        let (i, j) = self
            .find_tab(tab)
            .ok_or_else(|| format!("no tab {tab:?}"))?;
        self.list[i].tabs[j].title = clean_title(title);
        Ok(self.list[i].id.clone())
    }

    /// 换一个终端标签的分屏。新树里的 pane 都要是这个工作区的、每个只出现一次；原来在、新树里没有的 pane 返回，调用方给它们各开一个标签。
    pub fn set_layout(
        &mut self,
        tab: &str,
        layout: WindowLayout,
        in_ws: impl Fn(&str) -> bool,
    ) -> Result<(String, Vec<String>), String> {
        let (i, j) = self
            .find_tab(tab)
            .ok_or_else(|| format!("no tab {tab:?}"))?;
        let root = layout.root.clone().ok_or("empty layout")?;
        crate::layouts::check_tree(&root)?;
        let new = leaves(&root);
        let mut seen = std::collections::HashSet::new();
        for p in &new {
            if !seen.insert(p.clone()) {
                return Err(format!("pane {p} appears twice"));
            }
            if !in_ws(p) {
                return Err(format!("pane {p} is not in this workspace"));
            }
        }
        // 同一个工作区别的标签里的 pane：挪过来（分屏时新开的 pane、拖进来的栏），那边空了就关掉。
        let here = match &self.list[i].tabs[j].kind {
            Some(Kind::Terminal(l)) => l.root.as_ref().map(leaves).unwrap_or_default(),
            _ => return Err("not a terminal tab".into()),
        };
        for p in new.iter().filter(|p| !here.contains(p)) {
            self.remove_pane(p);
        }
        let (i, j) = self
            .find_tab(tab)
            .ok_or_else(|| format!("no tab {tab:?}"))?;
        let w = &mut self.list[i];
        let Some(Kind::Terminal(old)) = &mut w.tabs[j].kind else {
            return Err("not a terminal tab".into());
        };
        let before = old.root.as_ref().map(leaves).unwrap_or_default();
        let dropped = before.into_iter().filter(|p| !new.contains(p)).collect();
        let focused = if new.contains(&layout.focused) {
            layout.focused
        } else {
            new[0].clone()
        };
        *old = WindowLayout {
            root: Some(root),
            focused,
        };
        Ok((w.id.clone(), dropped))
    }

    pub fn set_windows(&mut self, windows: Vec<WindowView>) {
        self.windows = windows;
    }

    /// 去掉树里已经不存在的 pane（启动时）。返回变了的工作区 id。
    pub fn prune(&mut self, exists: impl Fn(&str) -> bool) -> Vec<String> {
        let gone: Vec<String> = self
            .list
            .iter()
            .flat_map(|w| &w.tabs)
            .filter_map(|t| match &t.kind {
                Some(Kind::Terminal(l)) => l.root.as_ref().map(leaves),
                _ => None,
            })
            .flatten()
            .filter(|p| !exists(p))
            .collect();
        let mut changed = Vec::new();
        for p in gone {
            for id in self.remove_pane(&p) {
                if !changed.contains(&id) {
                    changed.push(id);
                }
            }
        }
        changed
    }
}

/// 树里的叶子（pane），从左到右、从上到下。
pub fn leaves(n: &LayoutNode) -> Vec<String> {
    if n.children.is_empty() {
        return if n.pane.is_empty() {
            Vec::new()
        } else {
            vec![n.pane.clone()]
        };
    }
    n.children.iter().flat_map(leaves).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn leaf(p: &str) -> LayoutNode {
        LayoutNode {
            pane: p.into(),
            ..Default::default()
        }
    }

    fn terminal_panes(w: &Workspace, tab: &str) -> Vec<String> {
        let t = w.tabs.iter().find(|t| t.id == tab).unwrap();
        match &t.kind {
            Some(Kind::Terminal(l)) => leaves(l.root.as_ref().unwrap()),
            _ => vec![],
        }
    }

    fn wt(id: &str) -> Key {
        Key::Worktree {
            id: id.into(),
            path: format!("/repo/{id}"),
        }
    }

    #[test]
    fn pane_goes_to_its_worktree_workspace() {
        let mut w = Workspaces::default();
        let k = w.key_for(Some(("w1", "/repo/w1")), "/repo/w1/src", |_| None);
        assert_eq!(k, wt("w1"));
        let changed = w.add_pane("p1", &k, "");
        assert_eq!(changed, vec!["wt:w1".to_string()]);
        let ws = w.get("wt:w1").unwrap();
        assert_eq!(
            (ws.tabs.len(), ws.path.as_str(), ws.worktree.as_str()),
            (1, "/repo/w1", "w1")
        );
        assert_eq!(ws.active, ws.tabs[0].id);
        assert_eq!(terminal_panes(ws, &ws.active), ["p1"]);
    }

    #[test]
    fn subdirectory_joins_the_ancestor_folder_workspace() {
        let mut w = Workspaces::default();
        let k = w.key_for(None, "/r", |_| None);
        assert_eq!(k, Key::Folder { path: "/r".into() });
        w.add_pane("p1", &k, "");
        assert_eq!(
            w.key_for(None, "/r/src/a", |_| None),
            Key::Folder { path: "/r".into() }
        );
        // 不是已有的：取仓库根。
        assert_eq!(
            w.key_for(None, "/other/x", |_| Some("/other".into())),
            Key::Folder {
                path: "/other".into()
            }
        );
        // /rx 不是 /r 的子目录。
        assert_eq!(
            w.key_for(None, "/rx", |_| None),
            Key::Folder { path: "/rx".into() }
        );
    }

    #[test]
    fn tab_pane_split_right() {
        let mut w = Workspaces::default();
        w.add_pane("p1", &wt("w1"), "");
        let tab = w.get("wt:w1").unwrap().active.clone();
        w.add_pane("p2", &wt("w1"), &tab);
        let ws = w.get("wt:w1").unwrap();
        assert_eq!(ws.tabs.len(), 1);
        assert_eq!(terminal_panes(ws, &tab), ["p1", "p2"]);
        // 不存在的标签：新开一个。
        w.add_pane("p3", &wt("w1"), "nope");
        assert_eq!(w.get("wt:w1").unwrap().tabs.len(), 2);
        assert_eq!(w.workspace_of_pane("p3").unwrap().id, "wt:w1");
    }

    #[test]
    fn closing_the_last_pane_closes_the_tab_but_keeps_the_workspace() {
        let mut w = Workspaces::default();
        w.add_pane("p1", &wt("w1"), "");
        let tab = w.get("wt:w1").unwrap().active.clone();
        w.add_pane("p2", &wt("w1"), &tab);
        w.remove_pane("p1");
        assert_eq!(terminal_panes(w.get("wt:w1").unwrap(), &tab), ["p2"]);
        assert_eq!(w.remove_pane("p2"), vec!["wt:w1".to_string()]);
        let ws = w.get("wt:w1").unwrap();
        assert!(ws.tabs.is_empty() && ws.active.is_empty());
        assert!(w.remove_pane("p9").is_empty());
    }

    #[test]
    fn set_layout_rejects_foreign_or_duplicate_panes() {
        let mut w = Workspaces::default();
        w.add_pane("p1", &wt("w1"), "");
        let tab = w.get("wt:w1").unwrap().active.clone();
        let dup = WindowLayout {
            root: Some(LayoutNode {
                children: vec![leaf("p1"), leaf("p1")],
                ..Default::default()
            }),
            focused: "p1".into(),
        };
        assert!(w.set_layout(&tab, dup, |_| true).is_err());
        let foreign = WindowLayout {
            root: Some(leaf("px")),
            focused: "px".into(),
        };
        assert!(w.set_layout(&tab, foreign, |p| p == "p1").is_err());
    }

    #[test]
    fn set_layout_returns_dropped_live_panes() {
        let mut w = Workspaces::default();
        w.add_pane("p1", &wt("w1"), "");
        let tab = w.get("wt:w1").unwrap().active.clone();
        w.add_pane("p2", &wt("w1"), &tab);
        let only = WindowLayout {
            root: Some(leaf("p1")),
            focused: "p1".into(),
        };
        let (ws, dropped) = w.set_layout(&tab, only, |_| true).unwrap();
        assert_eq!((ws.as_str(), dropped), ("wt:w1", vec!["p2".to_string()]));
    }

    #[test]
    fn tab_ids_are_never_reused() {
        let mut w = Workspaces::default();
        w.add_pane("p1", &wt("w1"), "");
        let first = w.get("wt:w1").unwrap().active.clone();
        w.remove_pane("p1");
        w.add_pane("p2", &wt("w1"), "");
        assert_ne!(w.get("wt:w1").unwrap().active, first);
        // 存下来再读回来，下一个号接着往上。
        let mut back = Workspaces::load(w.to_store());
        back.add_pane("p3", &wt("w1"), "");
        let ids: Vec<String> = back
            .get("wt:w1")
            .unwrap()
            .tabs
            .iter()
            .map(|t| t.id.clone())
            .collect();
        assert_eq!(ids.len(), 2);
        assert_ne!(ids[0], ids[1]);
    }

    #[test]
    fn file_and_review_tabs_close_directly_terminal_returns_panes() {
        let mut w = Workspaces::default();
        w.add_pane("p1", &wt("w1"), "");
        let file = Tab {
            kind: Some(Kind::File(term_proto::msg::FileTab {
                path: "/repo/w1/a.rs".into(),
                line: 3,
            })),
            ..Default::default()
        };
        let id = w.new_tab("wt:w1", file, "").unwrap();
        assert_eq!(w.get("wt:w1").unwrap().active, id);
        assert_eq!(w.close_tab(&id).unwrap(), ("wt:w1".to_string(), vec![]));
        let term = w.get("wt:w1").unwrap().tabs[0].id.clone();
        assert_eq!(w.close_tab(&term).unwrap().1, vec!["p1".to_string()]);
        assert!(w.new_tab("nope", Tab::default(), "").is_err());
    }

    #[test]
    fn move_and_rename() {
        let mut w = Workspaces::default();
        w.add_pane("p1", &wt("w1"), "");
        w.add_pane("p2", &wt("w1"), "");
        let ids: Vec<String> = w
            .get("wt:w1")
            .unwrap()
            .tabs
            .iter()
            .map(|t| t.id.clone())
            .collect();
        w.move_tab(&ids[1], 0).unwrap();
        assert_eq!(w.get("wt:w1").unwrap().tabs[0].id, ids[1]);
        w.rename(&ids[0], "dev").unwrap();
        assert_eq!(w.get("wt:w1").unwrap().tabs[1].title, "dev");
        w.select("wt:w1", &ids[0]).unwrap();
        assert_eq!(w.get("wt:w1").unwrap().active, ids[0]);
        assert!(w.select("wt:w1", "nope").is_err());
    }

    #[test]
    fn prune_drops_missing_panes() {
        let mut w = Workspaces::default();
        w.add_pane("p1", &wt("w1"), "");
        let tab = w.get("wt:w1").unwrap().active.clone();
        w.add_pane("p2", &wt("w1"), &tab);
        assert_eq!(w.prune(|p| p == "p2"), vec!["wt:w1".to_string()]);
        assert_eq!(terminal_panes(w.get("wt:w1").unwrap(), &tab), ["p2"]);
    }

    /// 目录工作区的放手程度不因为最后一个 pane 关了（或重启时 pane 都不在了）就丢：只开了 Chat 的目录也记得。
    #[test]
    fn a_folder_keeps_its_level_without_tabs() {
        let mut w = Workspaces::default();
        let k = Key::Folder { path: "/r".into() };
        w.add_pane("p1", &k, "");
        let id = w.list()[0].id.clone();
        w.set_level(&id, 1).unwrap();
        w.remove_pane("p1");
        assert_eq!(w.get(&id).map(|x| x.level), Some(1));
        // 谨慎的空目录照旧去掉。
        w.set_level(&id, 0).unwrap();
        w.add_pane("p2", &k, "");
        w.remove_pane("p2");
        assert!(w.get(&id).is_none());
    }

    #[test]
    fn replace_pane_takes_the_old_slot() {
        let mut w = Workspaces::default();
        let k = Key::Folder { path: "/r".into() };
        w.add_pane("old", &k, "");
        let t = w.list()[0].tabs[0].id.clone();
        w.add_pane("p2", &k, &t);
        // 恢复出来的新 pane 先被放进了一个新标签。
        w.add_pane("new", &k, "");
        assert_eq!(w.list()[0].tabs.len(), 2);
        w.replace_pane("old", "new");
        let ws = &w.list()[0];
        assert_eq!(ws.tabs.len(), 1);
        let Some(Kind::Terminal(l)) = &ws.tabs[0].kind else {
            panic!()
        };
        assert_eq!(leaves(l.root.as_ref().unwrap()), ["new", "p2"]);
        // 旧的不在任何树里了：之后 remove_pane(old) 什么也不动。
        assert!(w.remove_pane("old").is_empty());
    }

    #[test]
    fn a_parent_folder_does_not_swallow_a_repo_below_it() {
        let mut w = Workspaces::default();
        let home = w.key_for(None, "/h", |_| None);
        w.add_pane("p1", &home, "");
        let root = |d: &str| {
            d.starts_with("/h/code/foo")
                .then(|| "/h/code/foo".to_string())
        };
        assert_eq!(
            w.key_for(None, "/h/code/foo/src", root),
            Key::Folder {
                path: "/h/code/foo".into()
            }
        );
        // 仓库里已有的更深的目录工作区照样认。
        w.add_pane(
            "p2",
            &Key::Folder {
                path: "/h/code/foo/docs".into(),
            },
            "",
        );
        assert_eq!(
            w.key_for(None, "/h/code/foo/docs/x", root),
            Key::Folder {
                path: "/h/code/foo/docs".into()
            }
        );
        // 不在仓库里：还是归最近的上级目录工作区。
        assert_eq!(
            w.key_for(None, "/h/notes", |_| None),
            Key::Folder { path: "/h".into() }
        );
    }

    #[test]
    fn an_empty_folder_workspace_goes_away() {
        let mut w = Workspaces::default();
        let k = Key::Folder { path: "/a".into() };
        w.add_pane("p1", &k, "");
        let id = w.list()[0].id.clone();
        assert_eq!(w.remove_pane("p1"), vec![id.clone()]);
        assert!(w.get(&id).is_none());
        // worktree 的留着（侧栏还列 worktree）。
        w.add_pane("p2", &wt("w1"), "");
        w.remove_pane("p2");
        assert!(w.get("wt:w1").is_some());
    }

    #[test]
    fn set_layout_pulls_a_pane_in_from_another_tab_of_the_workspace() {
        let mut w = Workspaces::default();
        w.add_pane("p1", &wt("w1"), "");
        w.add_pane("p2", &wt("w1"), "");
        let (t1, t2) = {
            let ws = w.get("wt:w1").unwrap();
            (ws.tabs[0].id.clone(), ws.tabs[1].id.clone())
        };
        let both = WindowLayout {
            root: Some(LayoutNode {
                children: vec![leaf("p1"), leaf("p2")],
                ..Default::default()
            }),
            focused: "p2".into(),
        };
        let (_, dropped) = w.set_layout(&t1, both, |_| true).unwrap();
        assert!(dropped.is_empty());
        let ws = w.get("wt:w1").unwrap();
        assert_eq!(ws.tabs.len(), 1, "p2's own tab closed");
        assert_eq!(terminal_panes(ws, &t1), ["p1", "p2"]);
        assert!(ws.tabs.iter().all(|t| t.id != t2));
    }

    #[test]
    fn a_tab_hint_decides_the_workspace() {
        let mut w = Workspaces::default();
        w.add_pane("p1", &wt("w1"), "");
        let tab = w.get("wt:w1").unwrap().active.clone();
        assert_eq!(w.key_of_tab(&tab), Some(wt("w1")));
        assert_eq!(w.key_of_tab("nope"), None);
    }

    #[test]
    fn new_tabs_are_cleaned_and_capped() {
        use term_proto::msg::FileTab;
        let mut w = Workspaces::default();
        w.add_pane("p1", &wt("w1"), "");
        let file = |title: &str, path: &str| Tab {
            title: title.into(),
            kind: Some(Kind::File(FileTab {
                path: path.into(),
                line: 0,
            })),
            ..Default::default()
        };
        let id = w.new_tab("wt:w1", file("a\u{1b}[31mb", "/x"), "").unwrap();
        let t = w
            .get("wt:w1")
            .unwrap()
            .tabs
            .iter()
            .find(|t| t.id == id)
            .unwrap()
            .clone();
        assert_eq!(t.title, "a[31mb", "control characters dropped");
        assert!(
            w.new_tab("wt:w1", file("", &"x".repeat(5000)), "").is_err(),
            "path too long"
        );
        while w.get("wt:w1").unwrap().tabs.len() < MAX_TABS {
            w.new_tab("wt:w1", file("", "/x"), "").unwrap();
        }
        assert!(
            w.new_tab("wt:w1", file("", "/x"), "").is_err(),
            "too many tabs"
        );
    }

    #[test]
    fn windows_paths_match_any_separator_and_case() {
        assert!(within("C:\\r\\src", "C:\\r\\"));
        assert!(within("/r/src", "/r/"));
        assert!(!within("/rx", "/r"));
        if cfg!(windows) {
            assert!(within("c:\\R\\src", "C:\\r"));
        }
    }
}
