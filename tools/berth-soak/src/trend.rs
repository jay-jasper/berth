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
}
