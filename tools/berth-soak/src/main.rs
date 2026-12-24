//! 长跑测试（C3）：一个隔离的 daemon（临时目录，不碰这台机器上已有的 Berth），开几个持续输出的 pane，
//! 不停地关了又撤销、改尺寸、抓屏幕、发字，每隔一段时间重启 daemon（pane 不能丢）。每分钟量一次 daemon 与持有进程的
//! 内存、打开的文件、线程，写 CSV；结束时看后半段有没有在涨。
//!
//! 用法：cargo run --release -p berth-soak -- [--minutes 60] [--panes 6] [--restart-every 10] [--bin target/release] [--out soak.csv]

mod trend;

use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::{Duration, Instant};

struct Args {
    minutes: u64,
    panes: usize,
    restart_every: u64,
    bin: PathBuf,
    out: PathBuf,
}

fn args() -> Args {
    let mut a = Args {
        minutes: 60,
        panes: 6,
        restart_every: 10,
        bin: std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(Path::to_path_buf))
            .unwrap_or_else(|| PathBuf::from("target/release")),
        out: PathBuf::from("soak.csv"),
    };
    let mut it = std::env::args().skip(1);
    while let Some(k) = it.next() {
        let v = it.next().unwrap_or_default();
        match k.as_str() {
            "--minutes" => a.minutes = v.parse().unwrap_or(a.minutes),
            "--panes" => a.panes = v.parse().unwrap_or(a.panes),
            "--restart-every" => a.restart_every = v.parse().unwrap_or(a.restart_every),
            "--bin" => a.bin = PathBuf::from(v),
            "--out" => a.out = PathBuf::from(v),
            other => {
                eprintln!("berth-soak: unknown option {other}");
                std::process::exit(2);
            }
        }
    }
    a
}

/// 隔离的环境：自己的运行目录、数据目录、配置。
struct Env {
    work: PathBuf,
    bin: PathBuf,
}

impl Env {
    fn berth(&self, args: &[&str]) -> Output {
        Command::new(self.bin.join("berth"))
            .args(args)
            .env("BERTH_RUN_DIR", self.work.join("r"))
            .env("BERTH_DATA_DIR", self.work.join("d"))
            .env("BERTH_CONFIG", self.work.join("config.toml"))
            .env("BERTHD_EXE", self.bin.join("berthd"))
            .env("BERTH_PTY_EXE", self.bin.join("berth-pty"))
            .output()
            .unwrap_or_else(|e| panic!("berth {args:?}: {e}"))
    }

    fn ok(&self, args: &[&str]) -> String {
        let o = self.berth(args);
        if !o.status.success() {
            eprintln!(
                "berth {args:?} failed: {}",
                String::from_utf8_lossy(&o.stderr)
            );
        }
        String::from_utf8_lossy(&o.stdout).trim().to_string()
    }

    fn panes(&self) -> Vec<String> {
        let v: serde_json::Value =
            serde_json::from_str(&self.ok(&["ls", "--json"])).unwrap_or_default();
        v["panes"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|p| p["id"].as_str().map(str::to_string))
            .collect()
    }

    fn daemon_pid(&self) -> Option<u32> {
        std::fs::read_to_string(self.work.join("r").join("berthd.pid"))
            .ok()?
            .trim()
            .parse()
            .ok()
    }

    fn holder_pids(&self) -> Vec<u32> {
        let out = Command::new("pgrep")
            .args([
                "-f",
                &self.work.join("d").join("holders").display().to_string(),
            ])
            .output();
        out.map(|o| {
            String::from_utf8_lossy(&o.stdout)
                .lines()
                .filter_map(|l| l.trim().parse().ok())
                .collect()
        })
        .unwrap_or_default()
    }
}

/// 一个进程的 (RSS KiB, 打开的文件, 线程)。
fn measure(pid: u32) -> (f64, f64, f64) {
    let ps = |field: &str| -> f64 {
        Command::new("ps")
            .args(["-o", &format!("{field}="), "-p", &pid.to_string()])
            .output()
            .ok()
            .and_then(|o| String::from_utf8_lossy(&o.stdout).trim().parse().ok())
            .unwrap_or(0.0)
    };
    let rss = ps("rss");
    let (fds, threads) = if cfg!(target_os = "linux") {
        let count =
            |d: &str| std::fs::read_dir(format!("/proc/{pid}/{d}")).map_or(0, |r| r.count()) as f64;
        (count("fd"), count("task"))
    } else {
        let fds = Command::new("lsof")
            .args(["-n", "-P", "-p", &pid.to_string(), "-F", "f"])
            .output()
            .map(|o| {
                String::from_utf8_lossy(&o.stdout)
                    .lines()
                    .filter(|l| l.starts_with('f'))
                    .count()
            })
            .unwrap_or(0) as f64;
        let threads = Command::new("ps")
            .args(["-M", "-p", &pid.to_string()])
            .output()
            .map(|o| {
                String::from_utf8_lossy(&o.stdout)
                    .lines()
                    .count()
                    .saturating_sub(1)
            })
            .unwrap_or(0) as f64;
        (fds, threads)
    };
    (rss, fds, threads)
}

/// 一直输出的 pane：彩色、中日韩、时间戳。
const OUTPUT: &str = "i=0; while :; do printf '\\033[3%dm%06d 长跑 soak output line %s\\033[0m\\n' $((i%7)) $i \"$(date +%s)\"; i=$((i+1)); sleep 0.002; done";

/// 开头（与每次重启 daemon 之后）这么多分钟不算：pane 还在起、历史还在填
/// （输出很快，持有进程 4 MiB 的环形缓冲与 1 MiB 的滚动历史几分钟就满）。
const WARMUP_MINUTES: f64 = 8.0;
/// 能拿来判断的采样至少要跨这么多分钟。
const MIN_SPAN_MINUTES: f64 = 10.0;

fn main() {
    let a = args();
    let work = std::env::temp_dir().join(format!("berth-soak-{}", std::process::id()));
    std::fs::create_dir_all(&work).expect("work dir");
    let env = Env {
        work: work.clone(),
        bin: a.bin.clone(),
    };
    // 滚动历史放小：几分钟就满，之后内存该平了（默认 64 MiB 要灌很久，涨着的是历史不是漏）。
    std::fs::write(work.join("config.toml"), "[terminal]\nscrollback_mib = 1\n").expect("config");
    env.ok(&["daemon", "start"]);
    let mut csv = String::from(
        "minute,daemon_rss_kib,holders_rss_kib,daemon_fds,holders_fds,daemon_threads,holders_threads,panes\n",
    );
    // 每个采样：分钟、六个量、当时几个 pane、离上次重启 daemon 几分钟。
    let mut samples: Vec<(f64, [f64; 6], usize, f64)> = Vec::new();
    let mut failures: Vec<String> = Vec::new();
    let start = Instant::now();
    let mut restarted = start;
    let end = start + Duration::from_secs(a.minutes * 60);
    let (mut tick, mut next_sample, mut next_restart) = (
        0u64,
        start,
        start + Duration::from_secs(a.restart_every * 60),
    );
    let mut closed: Option<String> = None;
    while Instant::now() < end {
        tick += 1;
        let panes = env.panes();
        if panes.len() < a.panes {
            env.ok(&["pane", "new", "--size", "120x40", "--", "sh", "-c", OUTPUT]);
        } else if let Some(p) = panes.get(tick as usize % panes.len()) {
            match tick % 6 {
                0 if closed.is_none() => {
                    env.ok(&["pane", "close", p, "--undo"]);
                    closed = Some(p.clone());
                }
                1 => {
                    if let Some(c) = closed.take() {
                        env.ok(&["pane", "undo-close", &c]);
                    }
                }
                2 => {
                    let size = if tick % 4 == 2 { "100x30" } else { "120x40" };
                    env.ok(&["pane", "resize", p, size]);
                }
                3 => {
                    env.ok(&["pane", "capture", p, "--lines", "200"]);
                }
                _ => {}
            }
        }
        // 重启 daemon：pane 一个都不能少。只在前一半重启：后一半留给判断 daemon 自己漏不漏（重启会清零）。
        if Instant::now() >= next_restart && start.elapsed() < (end - start) / 2 {
            let before = env.panes().len();
            env.ok(&["daemon", "stop"]);
            env.ok(&["daemon", "start"]);
            std::thread::sleep(Duration::from_secs(2));
            let after = env.panes().len();
            if after < before {
                failures.push(format!("daemon restart lost panes: {before} -> {after}"));
            }
            next_restart += Duration::from_secs(a.restart_every * 60);
            restarted = Instant::now();
            // 关了待撤销的 pane 不跨重启（撤销窗口是 daemon 内存里的）。
            closed = None;
        }
        if Instant::now() >= next_sample {
            let minute = start.elapsed().as_secs_f64() / 60.0;
            let d = env.daemon_pid().map(measure).unwrap_or_default();
            let hs: Vec<_> = env.holder_pids().into_iter().map(measure).collect();
            let sum = |f: fn(&(f64, f64, f64)) -> f64| hs.iter().map(f).sum::<f64>();
            let row = [d.0, sum(|m| m.0), d.1, sum(|m| m.1), d.2, sum(|m| m.2)];
            let count = env.panes().len();
            samples.push((minute, row, count, restarted.elapsed().as_secs_f64() / 60.0));
            csv.push_str(&format!(
                "{minute:.1},{},{},{},{},{},{},{count}\n",
                row[0], row[1], row[2], row[3], row[4], row[5],
            ));
            let _ = std::fs::write(&a.out, &csv);
            next_sample += Duration::from_secs(60);
        }
        std::thread::sleep(Duration::from_secs(2));
    }
    env.ok(&["daemon", "stop"]);
    for pid in env.holder_pids() {
        let _ = Command::new("kill").arg(pid.to_string()).status();
    }
    let _ = std::fs::remove_dir_all(&work);
    // 后半段：内存每小时涨超过 5%、文件 / 线程每小时多出 5 / 2 个就算漏。
    let names = [
        "daemon RSS",
        "holders RSS",
        "daemon fds",
        "holders fds",
        "daemon threads",
        "holders threads",
    ];
    let limits: [(Option<f64>, Option<f64>); 6] = [
        (Some(5.0), None),
        (Some(5.0), None),
        (None, Some(5.0)),
        (None, Some(5.0)),
        (None, Some(2.0)),
        (None, Some(2.0)),
    ];
    let series = trend::series(&samples, WARMUP_MINUTES);
    for ((name, s), (pct, abs)) in names.iter().zip(&series).zip(limits) {
        // 不到 10 分钟的一段看不出趋势：两三个点之间的一点抖动换算成每小时会很大。
        let span = s.last().map_or(0.0, |l| l.0) - s.first().map_or(0.0, |f| f.0);
        if span < MIN_SPAN_MINUTES {
            println!("{name}: not judged ({span:.0} minutes of samples)");
            continue;
        }
        let slope = trend::slope_per_hour(s);
        let bad = trend::leaking(s, pct, abs);
        println!(
            "{name}: {slope:+.1}/hour{}",
            if bad { "  ← growing" } else { "" }
        );
        if bad {
            failures.push(format!("{name} keeps growing ({slope:+.1}/hour)"));
        }
    }
    println!("samples: {} (csv: {})", series[0].len(), a.out.display());
    if !failures.is_empty() {
        for f in &failures {
            eprintln!("berth-soak: {f}");
        }
        std::process::exit(1);
    }
    println!("berth-soak: ok");
}
