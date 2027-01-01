//! AI 供应商请求（设置里的 AI 页）：在 daemon 这台机器上跑 `berth ai … --json`，把结果转回去。
//! 检测、钥匙串、HTTP 都在 `berth` 里：daemon 不链接它们，远程窗口看到的也是这台机器的状态。

use std::io::{Read, Write};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use term_proto::msg::{AiReply, AiRequest};

/// 等 `berth ai` 最多多久（列模型要连网）。
const TIMEOUT: Duration = Duration::from_secs(20);

/// 请求 → `berth` 的参数与要写进标准输入的（key）。只认这几种操作。
pub(crate) fn args(r: &AiRequest) -> Result<(Vec<String>, Option<String>), String> {
    // 目录里的，或者看着像一个自定义供应商的 id（`berth ai` 自己再对配置核对）。
    let known = berth_client::ai::find(&r.provider).is_some()
        || (r.provider.starts_with(|c: char| c.is_ascii_alphanumeric())
            && r.provider
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-'));
    let need = |ok: bool| match ok {
        true => Ok(()),
        false => Err(format!("unknown provider `{}`", r.provider)),
    };
    let mut a: Vec<String> = vec!["ai".into()];
    let mut stdin = None;
    match r.op.as_str() {
        "status" => a.extend(["status".into(), "--json".into()]),
        "models" | "test" => {
            need(known)?;
            a.extend([r.op.clone(), r.provider.clone(), "--json".into()]);
            if !r.base_url.is_empty() {
                a.extend(["--base-url".into(), r.base_url.clone()]);
            }
        }
        "key-set" => {
            need(known)?;
            a.extend(["key".into(), "set".into(), r.provider.clone()]);
            stdin = Some(format!("{}\n", r.secret));
        }
        "key-rm" => {
            need(known)?;
            a.extend(["key".into(), "rm".into(), r.provider.clone()]);
        }
        other => return Err(format!("unknown ai op `{other}`")),
    }
    Ok((a, stdin))
}

/// 跑一次（在工作线程里调）。
pub(crate) fn run(r: &AiRequest) -> AiReply {
    let fail = |e: String| AiReply {
        json: String::new(),
        error: e,
    };
    let (argv, stdin) = match args(r) {
        Ok(x) => x,
        Err(e) => return fail(e),
    };
    let Some(exe) = crate::shims::locate_cli() else {
        return fail("berth executable not found next to berthd".into());
    };
    let mut child = match Command::new(exe)
        .args(&argv)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
    {
        Ok(c) => c,
        Err(e) => return fail(e.to_string()),
    };
    if let Some(mut w) = child.stdin.take() {
        // key 只走标准输入：不出现在参数、日志里。
        let _ = w.write_all(stdin.unwrap_or_default().as_bytes());
    }
    // 边跑边读：输出比管道缓冲大时（很长的模型列表）不读它就一直卡着。
    let drain = |r: Option<Box<dyn Read + Send>>| {
        std::thread::spawn(move || {
            let mut s = String::new();
            if let Some(mut r) = r {
                let _ = r.read_to_string(&mut s);
            }
            s
        })
    };
    let out_t = drain(
        child
            .stdout
            .take()
            .map(|o| Box::new(o) as Box<dyn Read + Send>),
    );
    let err_t = drain(
        child
            .stderr
            .take()
            .map(|e| Box::new(e) as Box<dyn Read + Send>),
    );
    let deadline = Instant::now() + TIMEOUT;
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break s,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(20)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return fail("berth ai timed out".into());
            }
        }
    };
    let out = out_t.join().unwrap_or_default();
    let err = err_t.join().unwrap_or_default();
    let last = |s: &str| {
        s.lines()
            .rev()
            .find(|l| !l.trim().is_empty())
            .unwrap_or("")
            .to_string()
    };
    match status.success() {
        true => AiReply {
            json: last(&out),
            error: String::new(),
        },
        false => fail(last(&err)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn req(op: &str, provider: &str) -> AiRequest {
        AiRequest {
            op: op.into(),
            provider: provider.into(),
            secret: "sk-x".into(),
            base_url: String::new(),
        }
    }

    #[test]
    fn only_known_ops_and_providers_become_commands() {
        assert_eq!(
            args(&req("status", "")).unwrap().0,
            ["ai", "status", "--json"]
        );
        let (a, stdin) = args(&req("key-set", "openai")).unwrap();
        assert_eq!(a, ["ai", "key", "set", "openai"]);
        // key 不在参数里，只在标准输入。
        assert!(!a.iter().any(|x| x.contains("sk-x")));
        assert_eq!(stdin.as_deref(), Some("sk-x\n"));
        let mut m = req("models", "ollama");
        m.base_url = "http://localhost:11434/v1".into();
        assert_eq!(
            args(&m).unwrap().0,
            [
                "ai",
                "models",
                "ollama",
                "--json",
                "--base-url",
                "http://localhost:11434/v1"
            ]
        );
        assert!(args(&req("rm -rf", "openai")).is_err());
        assert!(args(&req("models", "--help")).is_err());
    }
}
