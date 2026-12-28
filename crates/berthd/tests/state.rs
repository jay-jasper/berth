use berthd::state::*;
use term_proto::msg::{Resume, state_op};

fn rec(id: &str) -> PaneRec {
    PaneRec {
        worktree: String::new(),
        id: id.into(),
        holder: format!("berthd-x-{id}"),
        argv: vec!["sh".into()],
        cwd: "/tmp".into(),
        created_unix_ms: 1,
        cols: 80,
        rows: 24,
        title: String::new(),
        exit_code: None,
        alive: true,
        attached: false,
        size_owner: None,
        status: None,
        now_in: String::new(),
        restorable: false,
        resume: String::new(),
        replaces: String::new(),
        ports: Vec::new(),
        name: String::new(),
        summary: String::new(),
        asleep: false,
        tasks: String::new(),
        browser: String::new(),
        chat: false,
    }
}

#[test]
fn each_change_bumps_epoch_and_yields_a_patch() {
    let mut s = State::new("i1".into(), 16);
    let c = s.upsert(rec("aaaa1111")).unwrap();
    assert_eq!((s.epoch(), c.patch.epoch), (1, 1));
    assert!(matches!(c.persist, Persist::Save(ref d) if d.id == "aaaa1111"));
    assert!(
        matches!(c.patch.ops[0].op, Some(state_op::Op::UpsertPane(ref p)) if p.id == "aaaa1111")
    );
    assert!(
        s.upsert(rec("aaaa1111")).is_none(),
        "no-op does not take an epoch"
    );
    assert_eq!(s.epoch(), 1);
}

#[test]
fn volatile_changes_are_not_persisted() {
    let mut s = State::new("i1".into(), 16);
    s.upsert(rec("aaaa1111"));
    let mut r = rec("aaaa1111");
    r.title = "vim".into();
    r.cols = 120;
    let c = s.upsert(r).unwrap();
    assert!(matches!(c.persist, Persist::None));
    assert_eq!(s.epoch(), 2);
}

#[test]
fn remove_deletes_and_patches() {
    let mut s = State::new("i1".into(), 16);
    s.upsert(rec("aaaa1111"));
    let c = s.remove("aaaa1111").unwrap();
    assert!(matches!(c.persist, Persist::Delete(ref id) if id == "aaaa1111"));
    assert!(s.remove("aaaa1111").is_none());
}

#[test]
fn catch_up_replays_or_snapshots() {
    let mut s = State::new("i1".into(), 3);
    for id in ["a0000001", "a0000002", "a0000003", "a0000004", "a0000005"] {
        s.upsert(rec(id));
    }
    // 环形缓冲保留 epoch 3..=5
    match s.catch_up(Some(&Resume {
        instance: "i1".into(),
        epoch: 3,
    })) {
        CatchUp::Patches(p) => {
            assert_eq!(p.iter().map(|p| p.epoch).collect::<Vec<_>>(), vec![4, 5])
        }
        CatchUp::Snapshot(_) => panic!("expected patches"),
    }
    assert!(matches!(
        s.catch_up(Some(&Resume {
            instance: "i1".into(),
            epoch: 1
        })),
        CatchUp::Snapshot(_)
    ));
    assert!(matches!(
        s.catch_up(Some(&Resume {
            instance: "other".into(),
            epoch: 4
        })),
        CatchUp::Snapshot(_)
    ));
    assert!(
        matches!(s.catch_up(None), CatchUp::Snapshot(ref snap) if snap.panes.len() == 5 && snap.epoch == 5)
    );
    match s.catch_up(Some(&Resume {
        instance: "i1".into(),
        epoch: 5,
    })) {
        CatchUp::Patches(p) => assert!(p.is_empty()),
        CatchUp::Snapshot(_) => panic!("up to date"),
    }
}

#[test]
fn find_by_unique_prefix() {
    let mut s = State::new("i1".into(), 16);
    s.upsert(rec("abcd1111"));
    s.upsert(rec("abce2222"));
    assert_eq!(s.find("abcd").ok(), Some("abcd1111".to_string()));
    assert!(matches!(s.find("abc"), Err(FindError::Ambiguous(ref v)) if v.len() == 2));
    assert!(matches!(s.find("zzz"), Err(FindError::NotFound)));
    assert_eq!(s.find("abce2222").ok(), Some("abce2222".to_string()));
}

#[test]
fn snapshot_carries_attention_items() {
    use berthd::inbox::Change as IChange;
    use term_proto::msg::{AttentionItem, Resume, state_op};
    let mut s = State::new("inst".into(), 16);
    let item = |id: u64| AttentionItem {
        id,
        pane: "p1".into(),
        ..Default::default()
    };
    assert!(s.attention(Vec::new()).is_none());
    let c = s
        .attention(vec![IChange::Upsert(item(2)), IChange::Upsert(item(1))])
        .unwrap();
    assert_eq!((c.patch.epoch, c.patch.ops.len()), (1, 2));
    assert!(matches!(
        c.patch.ops[0].op,
        Some(state_op::Op::UpsertAttention(_))
    ));
    let ids: Vec<u64> = s.snapshot().attention.iter().map(|a| a.id).collect();
    assert_eq!(ids, [1, 2]);
    let c = s.attention(vec![IChange::Remove(2)]).unwrap();
    assert!(matches!(
        c.patch.ops[0].op,
        Some(state_op::Op::RemoveAttention(_))
    ));
    assert_eq!(s.snapshot().attention.len(), 1);
    let resume = Resume {
        instance: "inst".into(),
        epoch: 0,
    };
    match s.catch_up(Some(&resume)) {
        berthd::state::CatchUp::Patches(p) => assert_eq!(p.len(), 2),
        berthd::state::CatchUp::Snapshot(_) => panic!("expected patches"),
    }
}

#[test]
fn notify_is_a_patch_but_not_in_snapshot() {
    use term_proto::msg::{NotifyEvent, Resume, state_op};
    let mut s = State::new("inst".into(), 16);
    let c = s.notify(NotifyEvent {
        item_id: 1,
        pane: "p1".into(),
        ..Default::default()
    });
    assert_eq!(c.patch.epoch, 1);
    assert!(matches!(c.patch.ops[0].op, Some(state_op::Op::Notify(_))));
    assert_eq!(s.snapshot().epoch, 1);
    let resume = Resume {
        instance: "inst".into(),
        epoch: 0,
    };
    match s.catch_up(Some(&resume)) {
        berthd::state::CatchUp::Patches(p) => assert_eq!(p.len(), 1),
        berthd::state::CatchUp::Snapshot(_) => panic!("expected patches"),
    }
}

/// 关掉一个终端标签（里面的 pane 都关、能撤销）再一个个撤销：回到同一个标签里，不是各开一个。
#[test]
fn undoing_a_closed_tab_brings_its_panes_back_together() {
    let mut s = State::new("i1".into(), 16);
    let mut a = rec("a");
    a.cwd = "/nowhere-a".into();
    let mut b = rec("b");
    b.cwd = "/nowhere-a".into();
    s.upsert(a.clone());
    let tab = s.snapshot().workspaces[0].tabs[0].id.clone();
    s.hint_tab("b", &tab);
    s.upsert(b.clone());
    assert_eq!(s.snapshot().workspaces[0].tabs.len(), 1);
    s.close("a", 10);
    s.close("b", 10);
    assert!(s.snapshot().workspaces.iter().all(|w| w.tabs.is_empty()));
    s.upsert(b);
    s.upsert(a);
    let tabs: usize = s.snapshot().workspaces.iter().map(|w| w.tabs.len()).sum();
    assert_eq!(tabs, 1, "both panes back in one tab");
}

/// 撤销关闭时顺着“标签改名”一路找到底：中间那个标签也没了，还是回到最后那个。
#[test]
fn undo_follows_the_tab_alias_chain_to_the_end() {
    let mut s = State::new("i1".into(), 16);
    let mut a = rec("a");
    a.cwd = "/nowhere-a".into();
    let mut b = rec("b");
    b.cwd = "/nowhere-a".into();
    s.upsert(a.clone());
    let tab = s.snapshot().workspaces[0].tabs[0].id.clone();
    s.hint_tab("b", &tab);
    s.upsert(b.clone());
    s.close("a", 10);
    s.close("b", 10);
    s.upsert(a.clone()); // T1 → T2
    s.close("a", 10);
    s.upsert(a); // T2 → T3
    s.upsert(b);
    let tabs: usize = s.snapshot().workspaces.iter().map(|w| w.tabs.len()).sum();
    assert_eq!(tabs, 1, "b follows T1 → T2 → T3");
}

/// 别名指到了别的工作区的标签：不跟过去，在自己的工作区开。
#[test]
fn undo_alias_does_not_cross_workspaces() {
    let mut s = State::new("i1".into(), 16);
    let mut a = rec("a");
    a.cwd = "/nowhere-a".into();
    let mut b = rec("b");
    b.cwd = "/nowhere-a".into();
    s.upsert(a.clone());
    let tab = s.snapshot().workspaces[0].tabs[0].id.clone();
    s.hint_tab("b", &tab);
    s.upsert(b.clone());
    s.close("a", 10);
    s.close("b", 10);
    a.cwd = "/nowhere-b".into();
    s.upsert(a); // 回到了另一个工作区：T1 → 那边的 T2
    s.upsert(b);
    let snap = s.snapshot();
    let ws_of = |p: &str| {
        snap.workspaces
            .iter()
            .find(|w| {
                w.tabs
                    .iter()
                    .any(|t| format!("{t:?}").contains(&format!("\"{p}\"")))
            })
            .map(|w| w.path.clone())
    };
    assert_eq!(ws_of("b").as_deref(), Some("/nowhere-a"));
}
