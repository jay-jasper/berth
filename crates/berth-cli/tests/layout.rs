//! `berth layout`（规格 I）：存下一个窗口的分栏，换个目录照样摆出来。
#![cfg(unix)]

mod common;

use std::time::Duration;

use berthd::client::Client;
use common::*;
use term_proto::frame_msg::Frame;
use term_proto::msg::command_envelope::Command;
use term_proto::msg::{ClientKind, LayoutNode, WindowLayout, state_op};

fn ids(n: &LayoutNode, out: &mut Vec<String>) {
    if !n.pane.is_empty() {
        out.push(n.pane.clone());
    }
    n.children.iter().for_each(|c| ids(c, out));
}

#[test]
fn a_layout_is_saved_and_opened_elsewhere() {
    let d = start_daemon("lay");
    let p = &d.paths;
    let root = p.data_dir.parent().unwrap().join("proj");
    let other = p.data_dir.parent().unwrap().join("other");
    std::fs::create_dir_all(root.join("web")).unwrap();
    std::fs::create_dir_all(other.join("web")).unwrap();
    let new = |dir: &std::path::Path, cmd: &[&str]| {
        let mut args = vec!["pane", "new", "--cwd", dir.to_str().unwrap(), "--"];
        args.extend(cmd);
        ok(berth(p, &args)).trim().to_string()
    };
    let a = new(&root, &["/bin/sh", "-i"]);
    let b = new(&root.join("web"), &["/bin/sh", "-c", "sleep 60; echo"]);
    // 窗口存了一个左右两栏的布局。
    let mut app = Client::connect(p, ClientKind::App).unwrap();
    let leaf = |pane: &str, size| LayoutNode {
        pane: pane.into(),
        size,
        ..Default::default()
    };
    let window = WindowLayout {
        root: Some(LayoutNode {
            children: vec![leaf(&a, 300), leaf(&b, 500)],
            ..Default::default()
        }),
        focused: a.clone(),
    };
    // 窗口把 b 拉到 a 的标签里，摆成左右两栏（窗口改分屏时就是这样告诉 daemon 的）。
    let tab = app
        .snapshot()
        .workspaces
        .iter()
        .flat_map(|w| &w.tabs)
        .find(
            |t| matches!(&t.kind, Some(term_proto::msg::tab::Kind::Terminal(l)) if l.focused == a),
        )
        .map(|t| t.id.clone())
        .expect("a's tab");
    let r = app
        .command(Command::TabSetLayout(term_proto::msg::TabSetLayout {
            tab,
            layout: Some(window),
        }))
        .unwrap();
    assert!(
        matches!(r.reply, Some(term_proto::msg::command_reply::Reply::Ack(_))),
        "{r:?}"
    );
    let saved = ok(berth(
        p,
        &["layout", "save", "two", "--dir", root.to_str().unwrap()],
    ));
    let text = std::fs::read_to_string(saved.trim()).unwrap();
    assert!(
        text.contains("split = \"right\"") && text.contains("size = 500"),
        "{text}"
    );
    // shell 不写命令；目录存成相对的。
    assert!(
        text.contains("dir = \".\"") && text.contains("dir = \"web\""),
        "{text}"
    );
    assert!(
        text.contains("\"sleep 60; echo\"") && text.matches("command").count() == 1,
        "{text}"
    );
    assert_eq!(ok(berth(p, &["layout", "ls"])).trim(), "two");

    // 换个目录开：新开两个 pane，叫窗口照样摆。
    let (_snap, _keep, rx) = app.split();
    let opened = ok(berth(
        p,
        &["layout", "open", "two", "--dir", other.to_str().unwrap()],
    ));
    let new_ids: Vec<&str> = opened.lines().collect();
    assert_eq!(new_ids.len(), 2, "{opened}");
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    let got = loop {
        let left = deadline.saturating_duration_since(std::time::Instant::now());
        let patch = match rx.recv_timeout(left) {
            Ok(Ok(Frame::StatePatch(patch))) => patch,
            Ok(Ok(_)) => continue,
            other => panic!("no OpenWindow: {other:?}"),
        };
        let open = patch.ops.into_iter().find_map(|o| match o.op {
            Some(state_op::Op::OpenWindow(w)) => Some(w),
            _ => None,
        });
        if let Some(w) = open {
            break w;
        }
    };
    let mut shown = Vec::new();
    ids(got.root.as_ref().unwrap(), &mut shown);
    assert_eq!(shown, new_ids);
    assert_eq!(got.root.as_ref().unwrap().children[1].size, 500);
    let ls = ok(berth(p, &["ls", "--json"]));
    let web = other.join("web");
    assert!(ls.contains(web.to_str().unwrap()), "{ls}");
    let here = format!("\"cwd\":{:?}", other.to_str().unwrap());
    assert!(ls.contains(&here), "{ls}");

    // 坏名字、坏模板说清楚。
    assert!(!berth(p, &["layout", "save", "../x"]).status.success());
    let file = p.data_dir.join("layouts/bad.toml");
    std::fs::write(&file, "split = \"left\"\n[[panes]]\n").unwrap();
    let o = berth(p, &["layout", "open", "bad"]);
    let err = String::from_utf8_lossy(&o.stderr).into_owned();
    assert!(
        !o.status.success() && err.contains("bad.toml") && err.contains("split"),
        "{err}"
    );
    let fails = |text: &str| -> String {
        std::fs::write(&file, text).unwrap();
        let o = berth(
            p,
            &["layout", "open", "bad", "--dir", other.to_str().unwrap()],
        );
        assert!(!o.status.success(), "{text}");
        String::from_utf8_lossy(&o.stderr).into_owned()
    };
    assert!(fails("[[panes]\n").contains("line 1"));
    assert!(fails("[[panes]]\ncmd = [\"x\"]\n").contains("不认识 cmd"));
    // 有一栏的目录不在：一个都不开。
    let before = ok(berth(p, &["ls"])).lines().count();
    let missing = fails("[[panes]]\ndir = \".\"\n[[panes]]\ndir = \"missing\"\n");
    assert!(missing.contains("目录不在"), "{missing}");
    assert_eq!(ok(berth(p, &["ls"])).lines().count(), before);
    // 没有窗口能摆：开了的都关掉。
    drop(_keep);
    std::thread::sleep(Duration::from_millis(300));
    assert!(fails("dir = \".\"\n").contains("没有开"));
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while ok(berth(p, &["ls"])).lines().count() != before {
        assert!(std::time::Instant::now() < deadline, "left a pane behind");
        std::thread::sleep(Duration::from_millis(100));
    }
    ok(berth(p, &["layout", "rm", "two"]));
    assert_eq!(ok(berth(p, &["layout", "ls"])).trim(), "bad");
}
