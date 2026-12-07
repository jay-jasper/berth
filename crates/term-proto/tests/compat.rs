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
    if updating() {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(
            &path,
            current.iter().cloned().collect::<Vec<_>>().join("\n") + "\n",
        )
        .unwrap();
    }
    let baseline: BTreeSet<String> = std::fs::read_to_string(&path)
        .unwrap()
        .lines()
        .map(str::to_owned)
        .collect();
    let missing = schema::diff(&baseline, &current);
    assert!(
        missing.is_empty(),
        "协议不兼容的改动（ADR-0010 只允许新增）：\n{}",
        missing.join("\n")
    );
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
