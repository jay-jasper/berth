//! 存着的窗口布局（分屏规格 3.5）：检查大小、换 id。内容不解释，窗口程序自己看。

use berth_i18n::tr;
use term_proto::msg::{LayoutNode, SaveLayout};

const MAX_WINDOWS: usize = 32;
const MAX_LEAVES: usize = 256;
const MAX_DEPTH: usize = 16;

/// 太大、太深、不成样子的不收。
pub fn check(l: &SaveLayout) -> Result<(), String> {
    if l.windows.len() > MAX_WINDOWS {
        return Err(tr!("最多 {MAX_WINDOWS} 个窗口", MAX_WINDOWS = MAX_WINDOWS));
    }
    let mut leaves = 0;
    for w in &l.windows {
        let root = w.root.as_ref().ok_or(tr!("窗口没有布局"))?;
        node(root, 1, &mut leaves)?;
    }
    Ok(())
}

/// 一个标签的分屏树：同样的大小、深度、形状限制。
pub fn check_tree(root: &LayoutNode) -> Result<(), String> {
    node(root, 1, &mut 0)
}

fn node(n: &LayoutNode, depth: usize, leaves: &mut usize) -> Result<(), String> {
    if depth > MAX_DEPTH {
        return Err(tr!("最多嵌套 {MAX_DEPTH} 层", MAX_DEPTH = MAX_DEPTH));
    }
    if n.pane.is_empty() == n.children.is_empty() {
        return Err(tr!("节点要么是一个 pane，要么是一层分栏").into());
    }
    // 每一层都算：只有一个孩子的空壳套起来也有上限。
    *leaves += 1;
    if *leaves > 2 * MAX_LEAVES {
        return Err(tr!("最多 {MAX_LEAVES} 栏", MAX_LEAVES = MAX_LEAVES));
    }
    n.children
        .iter()
        .try_for_each(|c| node(c, depth + 1, leaves))
}

/// 恢复出来的 pane 换了 id：旧的换成新的。返回有没有换到。
pub fn rename(l: &mut SaveLayout, old: &str, new: &str) -> bool {
    fn walk(n: &mut LayoutNode, old: &str, new: &str) -> bool {
        let mut hit = n.pane == old;
        if hit {
            n.pane = new.into();
        }
        for c in &mut n.children {
            hit |= walk(c, old, new);
        }
        hit
    }
    let mut hit = false;
    for w in &mut l.windows {
        if w.focused == old {
            w.focused = new.into();
        }
        if let Some(r) = &mut w.root {
            hit |= walk(r, old, new);
        }
    }
    hit
}

#[cfg(test)]
mod tests {
    use super::*;
    use term_proto::msg::WindowLayout;

    fn leaf(p: &str) -> LayoutNode {
        LayoutNode {
            pane: p.into(),
            ..Default::default()
        }
    }

    fn split(children: Vec<LayoutNode>) -> LayoutNode {
        LayoutNode {
            children,
            ..Default::default()
        }
    }

    fn save(root: LayoutNode) -> SaveLayout {
        SaveLayout {
            windows: vec![WindowLayout {
                root: Some(root),
                focused: "a".into(),
            }],
        }
    }

    #[test]
    fn sane_layouts_pass_and_absurd_ones_do_not() {
        assert!(check(&SaveLayout::default()).is_ok());
        assert!(
            check(&save(split(vec![
                leaf("a"),
                split(vec![leaf("b"), leaf("c")])
            ])))
            .is_ok()
        );
        assert!(check(&save(LayoutNode::default())).is_err());
        assert!(check(&save(split((0..600).map(|_| leaf("a")).collect()))).is_err());
        let mut deep = leaf("a");
        for _ in 0..20 {
            deep = split(vec![deep]);
        }
        assert!(check(&save(deep)).is_err());
        let mut many = save(leaf("a"));
        many.windows = vec![many.windows[0].clone(); 33];
        assert!(check(&many).is_err());
    }

    #[test]
    fn a_restored_pane_takes_the_old_place() {
        let mut l = save(split(vec![leaf("a"), split(vec![leaf("b")])]));
        assert!(rename(&mut l, "b", "n"));
        assert!(rename(&mut l, "a", "m"));
        assert!(!rename(&mut l, "zz", "m"));
        assert_eq!(l.windows[0].focused, "m");
        assert_eq!(
            l.windows[0].root,
            Some(split(vec![leaf("m"), split(vec![leaf("n")])]))
        );
    }
}
