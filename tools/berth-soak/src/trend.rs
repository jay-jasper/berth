//! 长跑结果的判定：后半段在涨就是漏。

/// 一个量的一串采样（分钟, 值）。后半段做最小二乘直线，斜率换算成每小时涨多少。
pub fn slope_per_hour(samples: &[(f64, f64)]) -> f64 {
    let half = &samples[samples.len() / 2..];
    let n = half.len() as f64;
    if n < 2.0 {
        return 0.0;
    }
    let mx = half.iter().map(|p| p.0).sum::<f64>() / n;
    let my = half.iter().map(|p| p.1).sum::<f64>() / n;
    let sxy: f64 = half.iter().map(|p| (p.0 - mx) * (p.1 - my)).sum();
    let sxx: f64 = half.iter().map(|p| (p.0 - mx).powi(2)).sum();
    if sxx == 0.0 {
        return 0.0;
    }
    sxy / sxx * 60.0
}

/// 内存：后半段每小时涨超过平均值的 `pct`% 算漏。句柄、线程：后半段每小时涨超过 `abs` 个算漏。
pub fn leaking(samples: &[(f64, f64)], pct: Option<f64>, abs: Option<f64>) -> bool {
    let slope = slope_per_hour(samples);
    let half = &samples[samples.len() / 2..];
    let mean = half.iter().map(|p| p.1).sum::<f64>() / half.len().max(1) as f64;
    pct.is_some_and(|p| slope > mean * p / 100.0) || abs.is_some_and(|a| slope > a)
}

/// 从采样（分钟、六个量、pane 数、离上次重启几分钟）挑出拿来判定的六串：
/// 去掉开头 `warmup` 分钟；只要 pane 数等于最常见那个的（关了待撤销时少一个，量会跟着跳）；
/// daemon 的三个量（第 0、2、4 个）只看最后一次重启之后、过了 `warmup` 的（重启会把它们清零）。
pub fn series(samples: &[(f64, [f64; 6], usize, f64)], warmup: f64) -> [Vec<(f64, f64)>; 6] {
    let mut counts = std::collections::HashMap::new();
    for s in samples {
        *counts.entry(s.2).or_insert(0) += 1;
    }
    let usual = counts
        .into_iter()
        .max_by_key(|(n, c)| (*c, *n))
        .map(|(n, _)| n);
    // 最后一次重启：离上次重启的分钟数变小的地方。
    let last_restart = samples
        .windows(2)
        .rposition(|w| w[1].3 < w[0].3)
        .map_or(0, |i| i + 1);
    let mut out: [Vec<(f64, f64)>; 6] = Default::default();
    for (i, s) in samples.iter().enumerate() {
        if s.0 < warmup || Some(s.2) != usual {
            continue;
        }
        for (k, series) in out.iter_mut().enumerate() {
            let daemon = k % 2 == 0;
            if daemon && (i < last_restart || s.3 < warmup) {
                continue;
            }
            series.push((s.0, s.1[k]));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(minutes: usize, start: f64, per_minute: f64) -> Vec<(f64, f64)> {
        (0..minutes)
            .map(|m| (m as f64, start + per_minute * m as f64))
            .collect()
    }

    #[test]
    fn a_flat_series_is_not_a_leak() {
        let s = line(120, 100_000.0, 0.0);
        assert!(slope_per_hour(&s).abs() < 1e-9);
        assert!(!leaking(&s, Some(1.0), None));
    }

    #[test]
    fn steady_growth_in_the_second_half_is_a_leak() {
        // 每分钟涨 50 KiB，平均 ~103 MB：每小时 3 MB ≈ 2.9%。
        let s = line(120, 100_000.0, 50.0);
        assert!((slope_per_hour(&s) - 3000.0).abs() < 1.0);
        assert!(leaking(&s, Some(1.0), None));
        assert!(!leaking(&s, Some(5.0), None));
    }

    #[test]
    fn warm_up_growth_in_the_first_half_is_ignored() {
        // 前半段在涨（缓存填满），后半段平了：不算漏。
        let mut s = line(60, 50_000.0, 800.0);
        s.extend((60..120).map(|m| (m as f64, 98_000.0)));
        assert!(!leaking(&s, Some(1.0), None));
    }

    #[test]
    fn handles_count_in_absolute_terms() {
        let s = line(120, 40.0, 0.2);
        assert!(leaking(&s, None, Some(5.0)), "12 more handles an hour");
        assert!(!leaking(&line(120, 40.0, 0.0), None, Some(5.0)));
    }

    #[test]
    fn warmup_odd_pane_counts_and_old_daemons_are_left_out() {
        // 分钟、量、pane 数、离上次重启几分钟；第 10 分钟重启。
        let samples: Vec<_> = (0..20)
            .map(|m| {
                let m = m as f64;
                let panes = if m == 13.0 { 5 } else { 6 };
                let since = if m >= 10.0 { m - 10.0 } else { m };
                (m, [m; 6], panes, since)
            })
            .collect();
        let s = series(&samples, 5.0);
        let minutes = |k: usize| s[k].iter().map(|p| p.0 as u32).collect::<Vec<_>>();
        // pane 的量：第 5 分钟起，少了第 13 分钟。
        assert_eq!(
            minutes(1),
            [5, 6, 7, 8, 9, 10, 11, 12, 14, 15, 16, 17, 18, 19]
        );
        // daemon 的量：只看重启之后又过了 5 分钟的。
        assert_eq!(minutes(0), [15, 16, 17, 18, 19]);
    }
}
