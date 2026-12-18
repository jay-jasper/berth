//! 量一次重排花多久（S6b）：`cargo run --release -p term-core --example reflow_prof`。
use term_core::{TermEngine, Terminal};

fn measure(name: &str, line: &str) {
    let mut t = Terminal::with_scrollback(120, 40, 64 << 20);
    for _ in 0..100 {
        t.feed(line.repeat(1000).as_bytes(), &mut Vec::new());
    }
    for w in [80, 120, 80, 120] {
        let at = std::time::Instant::now();
        t.resize(w, 40);
        eprintln!("{name} {w}: {:?}", at.elapsed());
    }
}

fn main() {
    // 十万行日志：纯 ASCII，带颜色，与带中文。
    measure(
        "ascii",
        "2026-12-18T10:00:00Z INFO server: request handled in 12 ms path=/api/v1/items/1234567\r\n",
    );
    measure(
        "color",
        "\x1b[2m2026-12-18T10:00:00Z\x1b[0m \x1b[32mINFO\x1b[0m server: request handled in 12 ms path=/api/v1/items/1234567\r\n",
    );
    measure(
        "cjk",
        "2026-12-18T10:00:00Z 信息 服务器：请求处理完成，用时 12 毫秒，路径=/api/v1/items/1234567\r\n",
    );
}
