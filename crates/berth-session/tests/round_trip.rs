//! 持有进程往返的基准（不经过 shell 与界面）：对 `cat` 写一个字节，计到读线程通知与 `pump` 取到。
//! 手动运行：`cargo test --release -p berth-session --test round_trip -- --ignored --nocapture`。

#![cfg(unix)]

use berth_session::latency::LatencyStats;
use berth_session::session::{Session, SessionConfig};
use std::sync::mpsc::channel;
use std::time::{Duration, Instant};

#[test]
#[ignore = "基准，手动运行"]
fn holder_round_trip() {
    let cfg = SessionConfig {
        id: format!("rtt-{}", std::process::id()),
        argv: vec!["/bin/cat".into()],
        cwd: std::env::temp_dir(),
        cols: 80,
        rows: 24,
    };
    let (tx, rx) = channel();
    let mut s = Session::open(
        &cfg,
        Box::new(move || {
            let _ = tx.send(Instant::now());
        }),
    )
    .unwrap();
    std::thread::sleep(Duration::from_millis(300));
    s.pump();
    while rx.try_recv().is_ok() {}
    let (mut notify, mut pumped) = (LatencyStats::new(1000), LatencyStats::new(1000));
    for i in 0..300 {
        s.pump();
        while rx.try_recv().is_ok() {}
        let t0 = Instant::now();
        s.text(if i % 70 == 69 { "\n" } else { "x" });
        let t1 = rx.recv_timeout(Duration::from_secs(2)).unwrap();
        s.pump();
        let t2 = Instant::now();
        notify.record(t1 - t0);
        pumped.record(t2 - t0);
        while rx.try_recv().is_ok() {}
        std::thread::sleep(Duration::from_millis(20));
    }
    let ms = |s: &LatencyStats, p| s.percentile(p).unwrap().as_secs_f64() * 1000.0;
    println!(
        "write→reader-thread notify p50={:.2} p99={:.2} max={:.2} ms",
        ms(&notify, 0.5),
        ms(&notify, 0.99),
        ms(&notify, 1.0)
    );
    println!(
        "write→pumped            p50={:.2} p99={:.2} max={:.2} ms",
        ms(&pumped, 0.5),
        ms(&pumped, 0.99),
        ms(&pumped, 1.0)
    );
    s.shutdown();
    std::thread::sleep(Duration::from_millis(300));
}
