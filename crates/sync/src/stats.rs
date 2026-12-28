//! Small robust-statistics helpers.

/// Median with numpy semantics (mean of the two middle values for an even
/// count). NaN-free input expected; empty → NaN.
#[must_use]
pub fn median(x: &[f64]) -> f64 {
    median_in_place(&mut x.to_vec())
}

/// [`median`] on a scratch buffer it may reorder. `total_cmp` is a total
/// order, so the selected elements are the same values a full sort puts at
/// the middle, bit for bit.
fn median_in_place(v: &mut [f64]) -> f64 {
    let n = v.len();
    if n == 0 {
        return f64::NAN;
    }
    let (lower, &mut mid, _) = v.select_nth_unstable_by(n / 2, f64::total_cmp);
    if n % 2 == 1 {
        mid
    } else {
        let below = lower
            .iter()
            .copied()
            .max_by(f64::total_cmp)
            .expect("an even, non-empty count leaves a non-empty lower half");
        0.5 * (below + mid)
    }
}

/// Weighted median: the smallest value whose cumulative weight reaches
/// half the total.
#[must_use]
pub fn weighted_median(vals: &[(f64, f64)]) -> f64 {
    if vals.is_empty() {
        return f64::NAN;
    }
    let mut v = vals.to_vec();
    v.sort_by(|a, b| a.0.total_cmp(&b.0));
    let total: f64 = v.iter().map(|x| x.1).sum();
    let mut acc = 0.0;
    for (x, w) in &v {
        acc += w;
        if acc >= 0.5 * total {
            return *x;
        }
    }
    v.last().expect("checked non-empty above").0
}

/// Median absolute deviation around `center`.
#[must_use]
pub fn mad(x: &[f64], center: f64) -> f64 {
    median_in_place(&mut x.iter().map(|v| (v - center).abs()).collect::<Vec<_>>())
}

/// Huber loss.
#[inline]
#[must_use]
pub fn huber(r: f64, delta: f64) -> f64 {
    let a = r.abs();
    if a <= delta {
        0.5 * a * a
    } else {
        delta * (a - 0.5 * delta)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn medians() {
        assert_eq!(median(&[3.0, 1.0, 2.0]), 2.0);
        assert_eq!(median(&[4.0, 1.0, 2.0, 3.0]), 2.5);
        assert_eq!(
            weighted_median(&[(1.0, 1.0), (2.0, 1.0), (10.0, 5.0)]),
            10.0
        );
        assert_eq!(mad(&[1.0, 2.0, 3.0, 100.0], 2.5), 1.0);
    }

    #[test]
    fn median_matches_full_sort_bit_for_bit() {
        let sorted_median = |x: &[f64]| {
            let mut v = x.to_vec();
            v.sort_by(f64::total_cmp);
            let n = v.len();
            if n % 2 == 1 {
                v[n / 2]
            } else {
                0.5 * (v[n / 2 - 1] + v[n / 2])
            }
        };
        let mut seed = 0x2545_f491_4f6c_dd1du64;
        for n in 1..60 {
            let x: Vec<f64> = (0..n)
                .map(|i| {
                    seed ^= seed << 13;
                    seed ^= seed >> 7;
                    seed ^= seed << 17;
                    match i % 7 {
                        0 => 0.0,
                        1 => -0.0,
                        _ => (seed % 1000) as f64 / 7.0 - 70.0,
                    }
                })
                .collect();
            assert_eq!(median(&x).to_bits(), sorted_median(&x).to_bits(), "n = {n}");
        }
    }
}
