//! `--json` 的输出。设了 `BERTH_JSON=v1`：每份都套上统一的外壳
//! `{"schema":"berth.v1","ok":true,"data":…}`，出错时是 `{"schema":"berth.v1","ok":false,"error":{…}}`
//!（docs/10 第 3 节）；不设就照旧只输出数据本身（已有的脚本不受影响）。

use serde_json::{Value, json};

fn enveloped() -> bool {
    std::env::var("BERTH_JSON").is_ok_and(|v| v == "v1")
}

/// 套外壳（要的话）。
pub fn wrap(data: Value) -> Value {
    match enveloped() {
        true => json!({ "schema": "berth.v1", "ok": true, "data": data }),
        false => data,
    }
}

/// 打印一份 JSON 输出（一行）。
pub fn emit(data: Value) {
    println!("{}", wrap(data));
}

/// 出错时的外壳（设了 `BERTH_JSON=v1` 才输出；返回是否输出了）。
pub fn emit_error(code: i32, message: &str) -> bool {
    if !enveloped() {
        return false;
    }
    println!(
        "{}",
        json!({ "schema": "berth.v1", "ok": false, "error": { "code": code, "message": message } })
    );
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn envelope_only_when_asked() {
        // 测试进程里没设 BERTH_JSON：原样。
        assert_eq!(wrap(json!({"a": 1})), json!({"a": 1}));
    }
}
