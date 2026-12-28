//! Stretches of a final-sync measurement: the strong
//! anchors of each matched section grouped into its main level and the
//! runs that differ from it — a **jump** (a constant step), a **wander**
//! (a slowly changing offset) or **unsure** (flipping, scattered). Used on
//! the planned result at Sync and on the rendered file by QC, so both read
//! the same.

use edl::{SectionLevel, Stretch, StretchKind};
use sync::MatchMap;
use sync::signal::Signal;

/// Grouping parameters.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GroupParams {
    /// Points within this of a level belong to it, ms.
    pub level_tol_ms: f64,
    /// Anchors further than this from the base are false peaks, ms.
    pub max_abs_ms: f64,
    /// A jump needs this many anchors at its level (two that agree within
    /// 2 ms: after the correlation floor a stretch under music may keep
    /// only a few) …
    pub min_jump: usize,
    /// … holding this share of the stretch's anchors.
    pub jump_share: f64,
    /// A wander's line fits its anchors within this RMS, ms …
    pub wander_rms_ms: f64,
    /// … and moves at least this much, ms.
    pub wander_min_ms: f64,
    /// The matcher's chunk length, s (an anchor covers `[t, t + chunk)`).
    pub chunk_secs: f64,
    /// An anchor counts only when the result and the base correlate at
    /// least this much over its chunk at its offset (PHAT finds peaks in
    /// a dub's own music or a different mix that the waveforms don't
    /// share: those correlate about 0.03; real matches 0.15–0.98).
    pub min_corr: f64,
}

impl Default for GroupParams {
    fn default() -> Self {
        Self {
            level_tol_ms: 2.0,
            max_abs_ms: 200.0,
            min_jump: 2,
            jump_share: 0.75,
            wander_rms_ms: 1.5,
            wander_min_ms: 3.0,
            chunk_secs: 8.0,
            min_corr: 0.15,
        }
    }
}

/// QC's strong anchors as `(chunk start s, offset ms)` (`ref − out`), in
/// time order, without the false peaks far from the base.
pub fn anchor_points(map: &MatchMap, p: &GroupParams) -> Vec<(f64, f64)> {
    let mut v: Vec<(f64, f64)> = map
        .anchors
        .iter()
        .filter(|a| a.strong)
        .map(|a| (a.dub_t, (a.ref_t - a.dub_t) * 1000.0))
        .filter(|(_, o)| o.abs() <= p.max_abs_ms)
        .collect();
    v.sort_by(|a, b| a.0.total_cmp(&b.0));
    v
}

fn median(v: &mut [f64]) -> f64 {
    if v.is_empty() {
        return 0.0;
    }
    v.sort_by(f64::total_cmp);
    let n = v.len();
    if n % 2 == 1 {
        v[n / 2]
    } else {
        (v[n / 2 - 1] + v[n / 2]) / 2.0
    }
}

/// The level most points share: the median of the largest set within
/// ±`tol`/2 of one point.
fn main_level(offs: &[f64], tol: f64) -> f64 {
    let mut s = offs.to_vec();
    s.sort_by(f64::total_cmp);
    let med = median(&mut s.clone());
    let mut best: (usize, f64, usize, usize) = (0, f64::INFINITY, 0, 0);
    for &x in &s {
        let lo = s.partition_point(|y| *y < x - tol / 2.0);
        let hi = s.partition_point(|y| *y <= x + tol / 2.0);
        let n = hi - lo;
        let d = (x - med).abs();
        if n > best.0 || (n == best.0 && d < best.1) {
            best = (n, d, lo, hi);
        }
    }
    median(&mut s[best.2..best.3])
}

/// [`anchor_points`] without the anchors whose chunk of `out` doesn't
/// correlate with `reference` at the anchor's offset (below
/// [`GroupParams::min_corr`]).
pub fn reliable_points(
    map: &MatchMap,
    out: &Signal<'_>,
    reference: &Signal<'_>,
    p: &GroupParams,
) -> Vec<(f64, f64)> {
    let n = (p.chunk_secs * out.rate as f64) as usize;
    anchor_points(map, p)
        .into_iter()
        .filter(|&(t, o)| {
            ncorr(&seg(out, t, n), &seg(reference, t + o / 1000.0, n))
                .is_some_and(|c| c >= p.min_corr)
        })
        .collect()
}

/// Greedy clusters of sorted values within `tol` of each cluster's first.
fn clusters(vals: &[f64], tol: f64) -> Vec<Vec<f64>> {
    let mut s = vals.to_vec();
    s.sort_by(f64::total_cmp);
    let mut out: Vec<Vec<f64>> = Vec::new();
    for x in s {
        match out.last_mut() {
            Some(c) if x - c[0] <= tol => c.push(x),
            _ => out.push(vec![x]),
        }
    }
    out.sort_by_key(|c| std::cmp::Reverse(c.len()));
    out
}

/// Least-squares line `off = a + b·t` and its RMS residual.
fn line(pts: &[(f64, f64)]) -> (f64, f64, f64) {
    let n = pts.len() as f64;
    let mt = pts.iter().map(|p| p.0).sum::<f64>() / n;
    let mo = pts.iter().map(|p| p.1).sum::<f64>() / n;
    let sxx: f64 = pts.iter().map(|p| (p.0 - mt).powi(2)).sum();
    let sxy: f64 = pts.iter().map(|p| (p.0 - mt) * (p.1 - mo)).sum();
    let b = if sxx > 0.0 { sxy / sxx } else { 0.0 };
    let a = mo - b * mt;
    let rms = (pts.iter().map(|p| (p.1 - a - b * p.0).powi(2)).sum::<f64>() / n).sqrt();
    (a, b, rms)
}

/// Groups `points` (chunk start, offset ms; time order) per section
/// (`(start, end)` output seconds): each section's main level and its
/// stretches. An anchor counts only when its chunk lies inside one section.
pub fn group(
    points: &[(f64, f64)],
    sections: &[(f64, f64)],
    p: &GroupParams,
) -> (Vec<SectionLevel>, Vec<Stretch>) {
    let half = p.chunk_secs / 2.0;
    let mut levels = Vec::new();
    let mut out = Vec::new();
    for (k, &(a, b)) in sections.iter().enumerate() {
        let pts: Vec<(f64, f64)> = points
            .iter()
            .filter(|(t, _)| *t >= a - 0.05 && *t + p.chunk_secs <= b + 0.05)
            .map(|&(t, o)| (t + half, o))
            .collect();
        if pts.is_empty() {
            levels.push(SectionLevel {
                start_secs: a,
                end_secs: b,
                level_ms: 0.0,
                anchors: 0,
            });
            continue;
        }
        let offs: Vec<f64> = pts.iter().map(|x| x.1).collect();
        let main = main_level(&offs, p.level_tol_ms);
        levels.push(SectionLevel {
            start_secs: a,
            end_secs: b,
            level_ms: main,
            anchors: pts.len(),
        });
        let off_main = |o: f64| (o - main).abs() > p.level_tol_ms;
        // Zones: runs of off-main points, bridged over one main point.
        let mut zones: Vec<(usize, usize)> = Vec::new();
        let mut i = 0;
        while i < pts.len() {
            if !off_main(pts[i].1) {
                i += 1;
                continue;
            }
            let s = i;
            let mut e = i;
            let mut j = i + 1;
            while j < pts.len() {
                if off_main(pts[j].1) {
                    e = j;
                    j += 1;
                } else if j + 1 < pts.len() && off_main(pts[j + 1].1) {
                    j += 1;
                } else {
                    break;
                }
            }
            zones.push((s, e));
            i = e + 1;
        }
        for (s, e) in zones {
            let z = &pts[s..=e];
            let n_off = z.iter().filter(|x| off_main(x.1)).count();
            if n_off < 2 {
                continue;
            }
            let start = if s == 0 {
                a
            } else {
                (pts[s - 1].0 + z[0].0) / 2.0
            };
            let to_end = e + 1 == pts.len();
            let end = if to_end {
                b
            } else {
                (z[z.len() - 1].0 + pts[e + 1].0) / 2.0
            };
            let vals: Vec<f64> = z.iter().map(|x| x.1).collect();
            let cl = clusters(&vals, p.level_tol_ms);
            // The jump's level: the largest cluster off the main level; its
            // share counts only the anchors off the main level (one main
            // anchor bridged inside is a chunk across an edge, not a flip).
            let off_vals: Vec<f64> = vals.iter().copied().filter(|v| off_main(*v)).collect();
            let off_cl = clusters(&off_vals, p.level_tol_ms);
            let dom = &off_cl[0];
            let bridged = z.len() - n_off;
            let dom_level = median(&mut dom.clone());
            let (la, lb, rms) = line(z);
            let (kind, offset, total, lv) = if dom.len() >= p.min_jump
                && dom.len() as f64 >= p.jump_share * n_off as f64
                && (off_cl.len() == 1 || bridged as f64 <= (1.0 - p.jump_share) * z.len() as f64)
                && off_main(dom_level)
            {
                (
                    StretchKind::Jump,
                    dom_level - main,
                    dom_level.abs(),
                    vec![dom_level],
                )
            } else if z.len() >= 4
                && rms <= p.wander_rms_ms
                && (lb * (z[z.len() - 1].0 - z[0].0)).abs() >= p.wander_min_ms
            {
                let l0 = la + lb * start;
                let l1 = la + lb * end;
                (
                    StretchKind::Wander,
                    l1 - l0,
                    l0.abs().max(l1.abs()),
                    vec![l0, l1],
                )
            } else {
                let lv: Vec<f64> = cl.iter().take(4).map(|c| median(&mut c.clone())).collect();
                let far = vals
                    .iter()
                    .copied()
                    .max_by(|x, y| (x - main).abs().total_cmp(&(y - main).abs()))
                    .unwrap_or(main);
                let total = vals.iter().map(|x| x.abs()).fold(0.0, f64::max);
                (StretchKind::Unsure, far - main, total, lv)
            };
            out.push(Stretch {
                start_secs: start,
                end_secs: end,
                kind,
                offset_ms: offset,
                total_ms: total,
                levels_ms: lv,
                anchors: z.len(),
                section: k,
                to_end,
                fix: None,
            });
        }
    }
    (levels, out)
}

/// The worst error over the sections' main levels and the stretches, ms.
pub fn worst_ms(levels: &[SectionLevel], stretches: &[Stretch]) -> f64 {
    levels
        .iter()
        .filter(|l| l.anchors > 0)
        .map(|l| l.level_ms.abs())
        .chain(stretches.iter().map(|s| s.total_ms))
        .fold(0.0, f64::max)
}

fn seg(sig: &Signal<'_>, t: f64, n: usize) -> Vec<f32> {
    let i = (t * sig.rate as f64 - sig.lead_samples).round() as i64;
    sig.mono_range(i, n)
}

fn ncorr(x: &[f32], y: &[f32]) -> Option<f64> {
    let (mut xy, mut xx, mut yy) = (0f64, 0f64, 0f64);
    for (a, b) in x.iter().zip(y) {
        let (a, b) = (*a as f64, *b as f64);
        xy += a * b;
        xx += a * a;
        yy += b * b;
    }
    (xx > 1e-9 && yy > 1e-9).then(|| xy / (xx * yy).sqrt())
}

/// Where between `lo` and `hi` (output seconds) the result moves from
/// level `a_ms` to `b_ms`: short windows of `out` against `reference` at
/// both levels; the split that best has `a` before and `b` after. `None`
/// when nothing in the window tells them apart.
pub fn refine_step(
    out: &Signal<'_>,
    reference: &Signal<'_>,
    lo: f64,
    hi: f64,
    a_ms: f64,
    b_ms: f64,
) -> Option<f64> {
    let w = 0.5;
    let step = 0.1;
    let n = (w * out.rate as f64) as usize;
    let mut d: Vec<(f64, f64)> = Vec::new();
    let mut t = lo.max(0.0);
    while t + w <= hi {
        let x = seg(out, t, n);
        let ca = ncorr(&x, &seg(reference, t + a_ms / 1000.0, n));
        let cb = ncorr(&x, &seg(reference, t + b_ms / 1000.0, n));
        if let (Some(ca), Some(cb)) = (ca, cb) {
            d.push((t + w / 2.0, cb - ca));
        }
        t += step;
    }
    if d.len() < 2 || d.iter().all(|x| x.1.abs() < 0.05) {
        return None;
    }
    // score(k) = −Σ_{i<k} d + Σ_{i≥k} d.
    let total: f64 = d.iter().map(|x| x.1).sum();
    let mut before = 0.0;
    let mut best = (f64::NEG_INFINITY, d[0].0);
    for (k, x) in d.iter().enumerate() {
        let score = -before + (total - before);
        if score > best.0 {
            best = (score, if k == 0 { lo } else { (d[k - 1].0 + x.0) / 2.0 });
        }
        before += x.1;
    }
    Some(best.1)
}

/// The quietest frame boundary of `sig` within `[lo, hi]` seconds on a grid
/// of `frame` seconds (±2 frames scored), with its quiet seconds (frames
/// within 12 dB of the quietest, or below −60 dBFS). `None` past the end.
pub fn quietest(sig: &Signal<'_>, lo: f64, hi: f64, frame: f64) -> Option<(f64, f64)> {
    if frame <= 0.0 || hi < lo {
        return None;
    }
    let n = ((frame * sig.rate as f64).round() as usize).max(1);
    let (f0, f1) = ((lo / frame).ceil() as i64, (hi / frame).floor() as i64);
    if f1 < f0 {
        return None;
    }
    let c = 2i64;
    let e: Vec<f64> = (f0 - c..=f1 + c)
        .map(|f| {
            let x = seg(sig, f as f64 * frame, n);
            x.iter().map(|v| (*v as f64).powi(2)).sum::<f64>() / n as f64
        })
        .collect();
    let at = |f: i64| e[(f - (f0 - c)) as usize];
    let (score, best) = (f0..=f1)
        .map(|f| ((f - c..f + c).map(at).sum::<f64>(), f))
        .min_by(|a, b| a.0.total_cmp(&b.0))?;
    let thr = (score / (2 * c) as f64 * 16.0).max(1e-6);
    let quiet = |g: i64| g >= f0 - c && g <= f1 + c && at(g) <= thr;
    let (mut a, mut b) = (best, best);
    while quiet(a - 1) {
        a -= 1;
    }
    while quiet(b) {
        b += 1;
    }
    Some((best as f64 * frame, (b - a).max(0) as f64 * frame))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pts(f: impl Fn(f64) -> f64, from: f64, to: f64) -> Vec<(f64, f64)> {
        let mut v = Vec::new();
        let mut t = from;
        while t + 8.0 <= to {
            v.push((t, f(t)));
            t += 4.0;
        }
        v
    }

    fn jitter(t: f64) -> f64 {
        ((t * 7.3).sin()) * 0.4
    }

    #[test]
    fn a_clean_step_of_one_frame_is_one_jump() {
        // Main +9.6 ms; from 1339 s to the end +31 ms (one AAC frame more).
        let p = GroupParams::default();
        let v = pts(
            |t| if t + 4.0 >= 1339.0 { 31.0 } else { 9.6 } + jitter(t),
            609.0,
            1420.0,
        );
        let (lv, st) = group(&v, &[(609.0, 1420.0)], &p);
        assert!((lv[0].level_ms - 9.6).abs() < 0.5, "{lv:?}");
        assert_eq!(st.len(), 1, "{st:?}");
        let s = &st[0];
        assert_eq!(s.kind, StretchKind::Jump);
        assert!((s.offset_ms - 21.4).abs() < 0.6, "{s:?}");
        assert!((s.total_ms - 31.0).abs() < 0.6);
        assert!((s.start_secs - 1339.0).abs() <= 4.0, "{s:?}");
        assert!(s.to_end && s.end_secs == 1420.0);
        assert!((worst_ms(&lv, &st) - 31.0).abs() < 0.6);
    }

    #[test]
    fn a_slow_ramp_is_a_wander() {
        let p = GroupParams::default();
        let v = pts(
            |t| {
                if (300.0..400.0).contains(&(t + 4.0)) {
                    5.0 + 3.0 + (t + 4.0 - 300.0) * 0.06
                } else {
                    5.0
                }
            },
            0.0,
            600.0,
        );
        let (_, st) = group(&v, &[(0.0, 600.0)], &p);
        assert_eq!(st.len(), 1, "{st:?}");
        assert_eq!(st[0].kind, StretchKind::Wander, "{st:?}");
        assert!(st[0].offset_ms > 4.0);
    }

    #[test]
    fn flipping_levels_are_unsure() {
        let p = GroupParams::default();
        let flip = [28.3, 41.8, 87.8, 41.8, 28.3, 87.8, 41.8, 28.3, 87.8, 41.8];
        let mut v = pts(|_| 9.8, 0.0, 400.0);
        for (i, x) in v.iter_mut().enumerate().skip(14).take(flip.len()) {
            x.1 = flip[i - 14];
        }
        let (_, st) = group(&v, &[(0.0, 400.0)], &p);
        assert_eq!(st.len(), 1, "{st:?}");
        assert_eq!(st[0].kind, StretchKind::Unsure);
        assert!((st[0].total_ms - 87.8).abs() < 1e-9);
        assert!(st[0].levels_ms.len() >= 3);
    }

    #[test]
    fn single_anchors_are_noise_and_small_steps_no_stretch() {
        let p = GroupParams::default();
        let mut v = pts(|_| -4.8, 0.0, 600.0);
        v[20].1 = 30.0;
        v[60].1 = -40.0;
        // A step of 1.9 ms stays within the level.
        for x in v.iter_mut().skip(80) {
            x.1 = -4.8 + 1.9;
        }
        let (_, st) = group(&v, &[(0.0, 600.0)], &p);
        assert!(st.is_empty(), "{st:?}");
    }

    #[test]
    fn anchors_across_a_section_edge_are_not_used() {
        let p = GroupParams::default();
        let v = pts(|t| if t < 100.0 { 5.0 } else { -5.0 }, 0.0, 200.0);
        let (lv, st) = group(&v, &[(0.0, 102.0), (102.0, 200.0)], &p);
        assert!(st.is_empty(), "{st:?}");
        assert!((lv[0].level_ms - 5.0).abs() < 1e-9);
        assert!((lv[1].level_ms + 5.0).abs() < 1e-9);
    }

    #[test]
    fn the_step_is_found_between_two_levels() {
        // A noise "reference"; the result plays it 10 ms early before 5 s
        // and 31 ms early after.
        let rate = 8000u32;
        let mut seed = 1u64;
        let r: Vec<f32> = (0..rate * 12)
            .map(|_| {
                seed = seed
                    .wrapping_mul(6364136223846793005)
                    .wrapping_add(1442695040888963407);
                ((seed >> 33) as f32 / (1u64 << 31) as f32) - 0.5
            })
            .collect();
        let out: Vec<f32> = (0..rate as usize * 10)
            .map(|i| {
                let t = i as f64 / rate as f64;
                let lag = if t < 5.0 { 0.010 } else { 0.031 };
                r[((t + lag) * rate as f64).round() as usize]
            })
            .collect();
        let o = Signal::mono(&out, rate);
        let rs = Signal::mono(&r, rate);
        let at = refine_step(&o, &rs, 2.0, 8.0, 10.0, 31.0).unwrap();
        assert!((at - 5.0).abs() < 0.3, "{at}");
        // Quiet: a silent second at 7 s.
        let mut q = out.clone();
        for x in &mut q[(7 * rate) as usize..(8 * rate) as usize] {
            *x = 0.0;
        }
        let (t, secs) = quietest(&Signal::mono(&q, rate), 5.0, 9.0, 0.021333).unwrap();
        assert!((7.0..8.0).contains(&t), "{t}");
        assert!(secs > 0.8, "{secs}");
    }
}
