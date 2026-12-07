use std::collections::BTreeSet;
use std::path::PathBuf;
use term_proto::frame::FrameReader;
use term_proto::frame_msg::Frame;
use term_proto::{samples, schema};

fn dir(sub: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(sub)
}

/// 设 BERTH_UPDATE_SCHEMA=1 时重写基准与黄金文件（只在有意新增字段或消息时用）。
fn updating() -> bool {
    std::env::var_os("BERTH_UPDATE_SCHEMA").is_some()
}

#[test]
fn schema_matches_baseline() {
    let path = dir("schema/baseline.txt");
    let current = schema::current_table();
    let baseline: BTreeSet<String> = std::fs::read_to_string(&path)
        .unwrap_or_default()
        .lines()
        .map(str::to_owned)
        .collect();
    match schema::check(&baseline, &current, updating()) {
        Ok(schema::Outcome::Unchanged) => {}
        Ok(schema::Outcome::Write(all)) => {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, all.into_iter().collect::<Vec<_>>().join("\n") + "\n").unwrap();
        }
        Err(lines) => panic!(
            "协议与基准不一致（ADR-0010 只允许新增）：\n{}",
            lines.join("\n")
        ),
    }
}

#[test]
fn changed_wire_type_is_reported() {
    let baseline: BTreeSet<String> = ["PaneResize 2 varint".to_string()].into();
    let current: BTreeSet<String> = ["PaneResize 2 len".to_string()].into();
    let d = schema::diff(&baseline, &current);
    assert_eq!(d.len(), 1);
    assert!(d[0].contains("PaneResize 2 varint"));
}

#[test]
fn every_sample_round_trips() {
    for (name, f) in samples::all() {
        let bytes = f.encode().unwrap();
        let mut r = FrameReader::new();
        r.push(&bytes);
        let back = Frame::decode(&r.next_frame().unwrap().unwrap())
            .unwrap()
            .unwrap();
        assert_eq!(back, f, "{name}");
    }
}

#[test]
fn golden_v1_bytes_still_decode() {
    for (name, f) in samples::golden_v1() {
        let path = dir("golden/v1").join(format!("{name}.bin"));
        if updating() && !path.exists() {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, f.encode().unwrap()).unwrap();
        }
        let bytes = std::fs::read(&path).unwrap_or_else(|e| panic!("{name}: {e}"));
        let mut r = FrameReader::new();
        r.push(&bytes);
        let back = Frame::decode(&r.next_frame().unwrap().unwrap())
            .unwrap()
            .unwrap();
        assert_eq!(back, f, "{name}：旧版本编码的样本必须仍能解成同样的值");
    }
}

fn set(lines: &[&str]) -> BTreeSet<String> {
    lines.iter().map(|s| s.to_string()).collect()
}

#[test]
fn new_entries_fail_until_the_baseline_is_updated() {
    let baseline = set(&["Ping 1 varint"]);
    let current = set(&["Ping 1 varint", "Ping 2 len"]);
    let err = schema::check(&baseline, &current, false).unwrap_err();
    assert!(
        err.iter()
            .any(|l| l.contains("Ping 2 len") && l.contains("BERTH_UPDATE_SCHEMA"))
    );
    match schema::check(&baseline, &current, true).unwrap() {
        schema::Outcome::Write(all) => assert_eq!(all, current),
        schema::Outcome::Unchanged => panic!("expected a write"),
    }
}

#[test]
fn update_mode_refuses_breaking_changes() {
    let baseline = set(&["PaneResize 2 varint", "Ping 1 varint"]);
    let current = set(&["PaneResize 2 len", "Ping 1 varint"]);
    let err = schema::check(&baseline, &current, true).unwrap_err();
    assert!(err.iter().any(|l| l.contains("PaneResize 2 varint")));
}
