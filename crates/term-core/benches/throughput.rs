//! 基准（S4b 规格 5.1）：`cargo bench -p term-core`。数字因机器而异，不做门槛；改数据结构前后各记一次。
//!
//! 每种流量三样：解析器单独（`Perform` 什么都不做）、`Terminal::feed`、每 KiB 输入分配几次。
//! 最后量 5 万行历史占多少内存（按分配器统计）。

use std::alloc::{GlobalAlloc, Layout, System};
use std::hint::black_box;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;

use term_core::parser::{Params, Parser, Perform};
use term_core::{TermEngine, Terminal};

struct Counting;

static ALLOCS: AtomicUsize = AtomicUsize::new(0);
static LIVE: AtomicUsize = AtomicUsize::new(0);

// SAFETY: 原样转给系统分配器，只多记两个数。
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        ALLOCS.fetch_add(1, Ordering::Relaxed);
        LIVE.fetch_add(l.size(), Ordering::Relaxed);
        // SAFETY: 调用方保证的条件原样满足。
        unsafe { System.alloc(l) }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        LIVE.fetch_sub(l.size(), Ordering::Relaxed);
        // SAFETY: 同上。
        unsafe { System.dealloc(p, l) }
    }
}

#[global_allocator]
static ALLOC: Counting = Counting;

struct Null;

impl Perform for Null {
    fn print(&mut self, c: char) {
        black_box(c);
    }
    fn execute(&mut self, b: u8) {
        black_box(b);
    }
    fn csi_dispatch(&mut self, p: &Params, _: Option<u8>, _: &[u8], _: u8) {
        black_box(p);
    }
    fn esc_dispatch(&mut self, _: &[u8], _: u8) {}
    fn osc_dispatch(&mut self, _: &[u8], _: bool) {}
    fn dcs_dispatch(&mut self, _: &Params, _: Option<u8>, _: &[u8], _: u8, _: &[u8]) {}
    fn apc_dispatch(&mut self, _: &[u8]) {}
}

const COLS: u16 = 120;
const ROWS: u16 = 50;
const SIZE: usize = 16 << 20;

/// 一段一段接到 `SIZE` 为止。
fn repeat(mut piece: impl FnMut(usize) -> String) -> Vec<u8> {
    let mut out = Vec::with_capacity(SIZE + 4096);
    let mut i = 0;
    while out.len() < SIZE {
        out.extend_from_slice(piece(i).as_bytes());
        i += 1;
    }
    out
}

fn words(seed: usize, width: usize) -> String {
    (0..width)
        .map(|i| match (i * 7 + seed * 13) % 11 {
            0 => ' ',
            k => char::from(b'a' + ((k * 5 + seed + i) % 26) as u8),
        })
        .collect()
}

fn streams() -> Vec<(&'static str, Vec<u8>)> {
    vec![
        ("ascii", repeat(|i| words(i, 100) + "\r\n")),
        (
            "log",
            repeat(|i| {
                format!(
                    "\x1b[2m12:34:{:02}\x1b[0m \x1b[1;3{}mINFO\x1b[0m {}\r\n",
                    i % 60,
                    i % 8,
                    words(i, 60)
                )
            }),
        ),
        (
            "cjk",
            repeat(|i| {
                "终端内核吞吐测试数据行"
                    .chars()
                    .cycle()
                    .skip(i % 11)
                    .take(50)
                    .collect::<String>()
                    + "\r\n"
            }),
        ),
        (
            "redraw",
            repeat(|i| {
                let row = i % usize::from(ROWS) + 1;
                format!(
                    "\x1b[{row};1H\x1b[38;5;{}m{}\x1b[48;2;30;30;{}m{}\x1b[m\x1b[K",
                    i % 256,
                    words(i, 40),
                    i % 200,
                    words(i + 1, 40)
                )
            }),
        ),
        ("scroll", repeat(|_| "x\r\n".repeat(64))),
    ]
}

/// 喂一遍（按读 PTY 的大小分块），三次取最好，MiB/s。
fn best(data: &[u8], mut run: impl FnMut(&[u8])) -> f64 {
    let best = (0..3)
        .map(|_| {
            let t = Instant::now();
            run(data);
            t.elapsed().as_secs_f64()
        })
        .fold(f64::MAX, f64::min);
    data.len() as f64 / best / f64::from(1 << 20)
}

fn history(name: &str, line: impl Fn(usize) -> String) {
    let before = LIVE.load(Ordering::Relaxed);
    let mut t = Terminal::new(COLS, ROWS);
    let mut events = Vec::new();
    for i in 0..50_000 {
        t.feed(line(i).as_bytes(), &mut events);
        t.feed(b"\r\n", &mut events);
    }
    let bytes = LIVE.load(Ordering::Relaxed) - before;
    let rows = t.scrollback().rows;
    println!(
        "history {name:<8} {rows:>6} rows {:>7.1} MiB {:>6} B/row",
        bytes as f64 / f64::from(1 << 20),
        bytes / rows.max(1)
    );
}

fn main() {
    // `cargo test --benches` 也会跑到这里：只确认编得过、跑得起来。
    if !std::env::args().any(|a| a == "--bench") {
        return;
    }
    let only = std::env::args().skip(1).find(|a| !a.starts_with('-'));
    println!("{COLS}x{ROWS}, {} MiB per stream, best of 3", SIZE >> 20);
    println!("stream      parser MiB/s    feed MiB/s   allocs/KiB");
    for (name, data) in streams() {
        if only.as_ref().is_some_and(|o| o != name) {
            continue;
        }
        let parser = best(&data, |d| {
            let mut p = Parser::new();
            for chunk in d.chunks(16 * 1024) {
                p.feed(&mut Null, chunk);
            }
        });
        let allocs = ALLOCS.load(Ordering::Relaxed);
        let feed = best(&data, |d| {
            let mut t = Terminal::new(COLS, ROWS);
            let mut events = Vec::new();
            for chunk in d.chunks(16 * 1024) {
                t.feed(chunk, &mut events);
                events.clear();
            }
            black_box(&t);
        });
        let allocs = (ALLOCS.load(Ordering::Relaxed) - allocs) as f64 / 3.0;
        println!(
            "{name:<10} {parser:>13.1} {feed:>13.1} {:>12.2}",
            allocs / (data.len() as f64 / 1024.0)
        );
    }
    if only.is_none() {
        history("plain", |i| words(i, 120));
        history("log", |i| {
            format!("\x1b[2m12:34\x1b[0m \x1b[1;32mINFO\x1b[0m {}", words(i, 60))
        });
        history("cjk", |_| "终端内核吞吐".repeat(10));
    }
}
