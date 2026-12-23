//! 窗口布局：侧栏占位 + 分屏树（P0a 的形态；S1 由 daemon 下发）。

use std::collections::HashSet;

use crate::types::SlotId;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Axis {
    Horizontal,
    Vertical,
}

#[derive(Clone, Debug, PartialEq)]
pub enum LayoutTree {
    Leaf(SlotId),
    /// `sizes_pt[i]` 是第 i 个孩子的初始尺寸（点）；`None` 表示分享剩余空间。
    Split {
        axis: Axis,
        children: Vec<LayoutTree>,
        sizes_pt: Vec<Option<f32>>,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct Layout {
    pub sidebar_pt: Option<f32>,
    pub tree: LayoutTree,
}

#[derive(Debug, PartialEq, thiserror::Error)]
pub enum LayoutError {
    #[error("split has no children")]
    EmptySplit,
    #[error("split has {children} children but {sizes} sizes")]
    SizeCountMismatch { children: usize, sizes: usize },
    #[error("slot {0:?} appears twice")]
    DuplicateSlot(SlotId),
    #[error("size must be positive, got {0}")]
    BadSize(f32),
}

impl LayoutTree {
    /// 叶子的 slot，按从左到右、从上到下的顺序。
    pub fn slots(&self) -> Vec<SlotId> {
        let mut out = Vec::new();
        self.collect(&mut out);
        out
    }

    fn collect(&self, out: &mut Vec<SlotId>) {
        match self {
            LayoutTree::Leaf(slot) => out.push(*slot),
            LayoutTree::Split { children, .. } => children.iter().for_each(|c| c.collect(out)),
        }
    }

    pub fn validate(&self) -> Result<(), LayoutError> {
        self.validate_shape()?;
        let mut seen = HashSet::new();
        for slot in self.slots() {
            if !seen.insert(slot) {
                return Err(LayoutError::DuplicateSlot(slot));
            }
        }
        Ok(())
    }

    fn validate_shape(&self) -> Result<(), LayoutError> {
        let LayoutTree::Split {
            children, sizes_pt, ..
        } = self
        else {
            return Ok(());
        };
        if children.is_empty() {
            return Err(LayoutError::EmptySplit);
        }
        if children.len() != sizes_pt.len() {
            return Err(LayoutError::SizeCountMismatch {
                children: children.len(),
                sizes: sizes_pt.len(),
            });
        }
        if let Some(bad) = sizes_pt
            .iter()
            .flatten()
            .find(|s| !s.is_finite() || **s <= 0.0)
        {
            return Err(LayoutError::BadSize(*bad));
        }
        children.iter().try_for_each(LayoutTree::validate_shape)
    }
}

impl Layout {
    /// 200 点宽的侧栏 + 横向两栏等分。
    pub fn two_panes(left: SlotId, right: SlotId) -> Layout {
        Layout {
            sidebar_pt: Some(200.0),
            tree: LayoutTree::Split {
                axis: Axis::Horizontal,
                children: vec![LayoutTree::Leaf(left), LayoutTree::Leaf(right)],
                sizes_pt: vec![None, None],
            },
        }
    }
}

/// 一块画布四个角里哪几个贴着内容卡片的角（浮起造型时渲染器把这几个角画圆）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CornerMask {
    pub tl: bool,
    pub tr: bool,
    pub bl: bool,
    pub br: bool,
}

/// 每块画布的角：从整棵树的四个角往下分。
pub fn corner_masks(tree: &LayoutTree) -> Vec<(SlotId, CornerMask)> {
    fn walk(node: &LayoutTree, m: CornerMask, out: &mut Vec<(SlotId, CornerMask)>) {
        match node {
            LayoutTree::Leaf(slot) => out.push((*slot, m)),
            LayoutTree::Split { axis, children, .. } => {
                let last = children.len().saturating_sub(1);
                for (i, c) in children.iter().enumerate() {
                    let (first, end) = (i == 0, i == last);
                    let sub = match axis {
                        // 左右排：第一个拿左边两个角，最后一个拿右边两个角。
                        Axis::Horizontal => CornerMask {
                            tl: m.tl && first,
                            bl: m.bl && first,
                            tr: m.tr && end,
                            br: m.br && end,
                        },
                        Axis::Vertical => CornerMask {
                            tl: m.tl && first,
                            tr: m.tr && first,
                            bl: m.bl && end,
                            br: m.br && end,
                        },
                    };
                    walk(c, sub, out);
                }
            }
        }
    }
    let mut out = Vec::new();
    let all = CornerMask {
        tl: true,
        tr: true,
        bl: true,
        br: true,
    };
    walk(tree, all, &mut out);
    out
}

#[cfg(test)]
mod corner_tests {
    use super::*;

    #[test]
    fn corner_mask_for_leaf() {
        let all = CornerMask {
            tl: true,
            tr: true,
            bl: true,
            br: true,
        };
        assert_eq!(
            corner_masks(&LayoutTree::Leaf(SlotId(1))),
            vec![(SlotId(1), all)]
        );
        let two = Layout::two_panes(SlotId(1), SlotId(2)).tree;
        assert_eq!(
            corner_masks(&two),
            vec![
                (
                    SlotId(1),
                    CornerMask {
                        tl: true,
                        bl: true,
                        ..Default::default()
                    }
                ),
                (
                    SlotId(2),
                    CornerMask {
                        tr: true,
                        br: true,
                        ..Default::default()
                    }
                ),
            ]
        );
        // 右边一栏再上下分：右上那块只有右上角，右下那块只有右下角。
        let nested = LayoutTree::Split {
            axis: Axis::Horizontal,
            children: vec![
                LayoutTree::Leaf(SlotId(1)),
                LayoutTree::Split {
                    axis: Axis::Vertical,
                    children: vec![LayoutTree::Leaf(SlotId(2)), LayoutTree::Leaf(SlotId(3))],
                    sizes_pt: vec![None, None],
                },
            ],
            sizes_pt: vec![None, None],
        };
        let m = corner_masks(&nested);
        assert_eq!(
            m[1],
            (
                SlotId(2),
                CornerMask {
                    tr: true,
                    ..Default::default()
                }
            )
        );
        assert_eq!(
            m[2],
            (
                SlotId(3),
                CornerMask {
                    br: true,
                    ..Default::default()
                }
            )
        );
    }
}
