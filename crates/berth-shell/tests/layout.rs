use berth_shell::layout::{Axis, Layout, LayoutError, LayoutTree};
use berth_shell::types::SlotId;

fn leaf(n: u32) -> LayoutTree {
    LayoutTree::Leaf(SlotId(n))
}

#[test]
fn two_panes_has_sidebar_and_two_leaves() {
    let l = Layout::two_panes(SlotId(1), SlotId(2));
    assert_eq!(l.sidebar_pt, Some(200.0));
    assert_eq!(l.tree.slots(), vec![SlotId(1), SlotId(2)]);
    assert_eq!(l.tree.validate(), Ok(()));
}

#[test]
fn nested_split_lists_slots_in_order() {
    let tree = LayoutTree::Split {
        axis: Axis::Horizontal,
        children: vec![
            leaf(1),
            LayoutTree::Split {
                axis: Axis::Vertical,
                children: vec![leaf(2), leaf(3)],
                sizes_pt: vec![None, Some(120.0)],
            },
        ],
        sizes_pt: vec![Some(300.0), None],
    };
    assert_eq!(tree.slots(), vec![SlotId(1), SlotId(2), SlotId(3)]);
    assert_eq!(tree.validate(), Ok(()));
}

#[test]
fn invalid_trees_are_rejected() {
    let empty = LayoutTree::Split {
        axis: Axis::Horizontal,
        children: vec![],
        sizes_pt: vec![],
    };
    assert_eq!(empty.validate(), Err(LayoutError::EmptySplit));
    let mismatch = LayoutTree::Split {
        axis: Axis::Horizontal,
        children: vec![leaf(1), leaf(2)],
        sizes_pt: vec![None],
    };
    assert_eq!(
        mismatch.validate(),
        Err(LayoutError::SizeCountMismatch {
            children: 2,
            sizes: 1
        })
    );
    let dup = LayoutTree::Split {
        axis: Axis::Vertical,
        children: vec![leaf(1), leaf(1)],
        sizes_pt: vec![None, None],
    };
    assert_eq!(dup.validate(), Err(LayoutError::DuplicateSlot(SlotId(1))));
    let bad = LayoutTree::Split {
        axis: Axis::Vertical,
        children: vec![leaf(1), leaf(2)],
        sizes_pt: vec![Some(0.0), None],
    };
    assert_eq!(bad.validate(), Err(LayoutError::BadSize(0.0)));
}

#[test]
fn non_finite_sizes_are_rejected() {
    for size in [f32::NAN, f32::INFINITY, -1.0] {
        let tree = LayoutTree::Split {
            axis: Axis::Horizontal,
            children: vec![leaf(1), leaf(2)],
            sizes_pt: vec![Some(size), None],
        };
        assert!(
            matches!(tree.validate(), Err(LayoutError::BadSize(_))),
            "{size}"
        );
    }
}
