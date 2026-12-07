//! schema 快照（ADR-0010）：prost derive 没有反射，所以对每种消息的「完整样本」编码后扫描线格式，
//! 得到（字段路径, 标签号, 线类型）表，与仓库基准比对，只允许新增。

use std::collections::BTreeSet;

use crate::samples;

fn read_varint(bytes: &[u8], pos: &mut usize) -> Option<u64> {
    let mut v = 0u64;
    for shift in (0..64).step_by(7) {
        let b = *bytes.get(*pos)?;
        *pos += 1;
        v |= u64::from(b & 0x7f) << shift;
        if b & 0x80 == 0 {
            return Some(v);
        }
    }
    None
}

/// 把载荷当作一条消息扫描；不是合法消息时返回 None。
fn scan(prefix: &str, bytes: &[u8], out: &mut Vec<String>) -> Option<()> {
    let mut lines = Vec::new();
    let mut pos = 0;
    while pos < bytes.len() {
        let key = read_varint(bytes, &mut pos)?;
        let tag = key >> 3;
        if tag == 0 {
            return None;
        }
        let wire = match key & 7 {
            0 => {
                read_varint(bytes, &mut pos)?;
                "varint"
            }
            1 => {
                pos = pos.checked_add(8).filter(|&p| p <= bytes.len())?;
                "i64"
            }
            2 => {
                let len = usize::try_from(read_varint(bytes, &mut pos)?).ok()?;
                let end = pos.checked_add(len).filter(|&e| e <= bytes.len())?;
                let inner = &bytes[pos..end];
                pos = end;
                let mut nested = Vec::new();
                if !inner.is_empty()
                    && scan(&format!("{prefix}.{tag}"), inner, &mut nested).is_some()
                {
                    lines.extend(nested);
                }
                "len"
            }
            5 => {
                pos = pos.checked_add(4).filter(|&p| p <= bytes.len())?;
                "i32"
            }
            _ => return None,
        };
        lines.push(format!("{prefix} {tag} {wire}"));
    }
    out.extend(lines);
    Some(())
}

/// 一条消息载荷的线格式表，每行 `"{路径} {标签号} {线类型}"`；长度分隔字段若是嵌套消息则递归，
/// 路径记为 `"{外层}.{标签号}"`。
pub fn wire_table(name: &str, payload: &[u8]) -> Vec<String> {
    let mut out = Vec::new();
    // 顶层载荷一定是消息；扫描失败说明样本有问题，留给测试暴露。
    let _ = scan(name, payload, &mut out);
    out.sort();
    out.dedup();
    out
}

/// 所有样本的表的并集。行首用消息名（`Frame` 变体名），不带样本的变体后缀。
pub fn current_table() -> BTreeSet<String> {
    let mut all = BTreeSet::new();
    for (name, frame) in samples::all() {
        let message = name.split('.').next().unwrap_or(name);
        let bytes = frame.encode().expect("sample encodes");
        // 跳过帧头：4 字节长度 + kind + flags。
        all.extend(wire_table(message, &bytes[6..]));
    }
    all
}

/// 基准里有、当前没有的行：删除了字段，或改了标签号 / 线类型。
pub fn diff(baseline: &BTreeSet<String>, current: &BTreeSet<String>) -> Vec<String> {
    baseline
        .difference(current)
        .map(|line| format!("{line}  ← 当前协议里没有了（删除了字段，或改了它的标签号 / 类型）"))
        .collect()
}

#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    /// 基准与当前一致。
    Unchanged,
    /// 更新模式下有新增条目：把这份（基准 ∪ 当前）写回基准文件。
    Write(BTreeSet<String>),
}

/// 比对基准与当前协议。
/// - 基准里有、当前没有：不兼容的改动，**更新模式也拒绝**（删除字段要手工改基准，记为 reserved）；
/// - 当前有、基准没有：新增，只有更新模式（`BERTH_UPDATE_SCHEMA=1`）才接受，否则失败，
///   以免新字段没进基准、以后被改了也发现不了。
pub fn check(
    baseline: &BTreeSet<String>,
    current: &BTreeSet<String>,
    updating: bool,
) -> Result<Outcome, Vec<String>> {
    let missing = diff(baseline, current);
    if !missing.is_empty() {
        return Err(missing);
    }
    let added: Vec<&String> = current.difference(baseline).collect();
    if added.is_empty() {
        return Ok(Outcome::Unchanged);
    }
    if updating {
        return Ok(Outcome::Write(baseline.union(current).cloned().collect()));
    }
    Err(added
        .into_iter()
        .map(|line| {
            format!(
                "{line}  ← 新增条目还不在基准里：用 BERTH_UPDATE_SCHEMA=1 重跑并提交 baseline.txt"
            )
        })
        .collect())
}
