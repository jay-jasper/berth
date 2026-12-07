use std::time::{Duration, Instant};

use berth_session::latency::{KeyToPresent, LatencyStats};

#[test]
fn percentiles_use_nearest_rank() {
    let mut s = LatencyStats::new(100);
    assert_eq!(s.percentile(0.5), None);
    for ms in 1..=10 {
        s.record(Duration::from_millis(ms));
    }
    assert_eq!(s.percentile(0.5), Some(Duration::from_millis(5)));
    assert_eq!(s.percentile(0.99), Some(Duration::from_millis(10)));
    assert_eq!(s.percentile(0.0), Some(Duration::from_millis(1)));
}

#[test]
fn capacity_keeps_the_most_recent_samples() {
    let mut s = LatencyStats::new(3);
    for ms in [100, 1, 2, 3] {
        s.record(Duration::from_millis(ms));
    }
    assert_eq!(s.len(), 3);
    assert_eq!(s.percentile(1.0), Some(Duration::from_millis(3)));
}

#[test]
fn a_sample_needs_a_key_and_output_before_the_frame() {
    let t0 = Instant::now();
    let mut k = KeyToPresent::new();
    assert_eq!(k.presented(t0), None, "no key");
    k.pressed(t0);
    assert_eq!(
        k.presented(t0 + Duration::from_millis(1)),
        None,
        "no output yet: cursor blink or resize"
    );
    k.output_arrived();
    assert_eq!(
        k.presented(t0 + Duration::from_millis(7)),
        Some(Duration::from_millis(7))
    );
    assert_eq!(k.presented(t0 + Duration::from_millis(9)), None, "consumed");
}

#[test]
fn a_second_key_before_the_frame_keeps_the_first() {
    let t0 = Instant::now();
    let mut k = KeyToPresent::new();
    k.pressed(t0);
    k.pressed(t0 + Duration::from_millis(3));
    k.output_arrived();
    assert_eq!(
        k.presented(t0 + Duration::from_millis(5)),
        Some(Duration::from_millis(5))
    );
}

#[test]
fn output_long_after_the_key_is_not_an_echo() {
    // `sleep 10` 后回车：10 秒后才有输出，那是命令的结果，不是按键的回显。
    let t0 = Instant::now();
    let mut k = KeyToPresent::new();
    k.pressed(t0);
    k.output_arrived_at(t0 + Duration::from_secs(10));
    assert_eq!(k.presented(t0 + Duration::from_secs(10)), None);
    // 之后新的按键照常计时。
    let t1 = t0 + Duration::from_secs(11);
    k.pressed(t1);
    k.output_arrived_at(t1 + Duration::from_millis(5));
    assert_eq!(
        k.presented(t1 + Duration::from_millis(8)),
        Some(Duration::from_millis(8))
    );
}
