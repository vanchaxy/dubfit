//! ASS vector drawings (`\p`): groups of drawing events shown together
//! (same time, position and alignment). A group of hundreds of small
//! squares of a common size is a QR code drawn in the subtitles (a text
//! scan misses it); it is flagged by that geometry alone and never decoded.
//! The group is rasterised with the even-odd rule only for the small picture
//! on Review.

use std::collections::BTreeMap;

use crate::events::SubEvent;

/// Drawing events shown together.
#[derive(Debug, Clone, PartialEq)]
pub struct DrawGroup {
    pub start: f64,
    pub end: f64,
    pub pos: Option<(f64, f64)>,
    /// Event ordinals in the group (file order).
    pub ordinals: Vec<usize>,
    /// Shapes that are small near-squares (QR modules).
    pub squares: usize,
    /// Enough small squares on a common grid to be a QR code.
    pub looks_qr: bool,
}

/// A group needs this many drawing events to be looked at.
pub const MIN_GROUP: usize = 20;

type Contour = Vec<(f64, f64)>;

/// Contours of a drawing (`m`, `n`, `l`, `b`, `s`, `p`; Bézier curves
/// flattened to 8 segments, splines taken through their control points).
pub fn contours(d: &str) -> Vec<Contour> {
    let mut out: Vec<Contour> = Vec::new();
    let mut cur: Contour = Vec::new();
    let mut cmd = 'm';
    let mut nums: Vec<f64> = Vec::new();
    let flush = |cmd: char, nums: &mut Vec<f64>, cur: &mut Contour, out: &mut Vec<Contour>| {
        match cmd {
            'm' | 'n' if nums.len() >= 2 => {
                if cur.len() > 2 {
                    out.push(std::mem::take(cur));
                }
                cur.clear();
                cur.push((nums[nums.len() - 2], nums[nums.len() - 1]));
            }
            'l' | 's' | 'p' => {
                for p in nums.as_chunks::<2>().0 {
                    cur.push((p[0], p[1]));
                }
            }
            'b' => {
                for c in nums.as_chunks::<6>().0 {
                    let p0 = *cur.last().unwrap_or(&(c[0], c[1]));
                    let (p1, p2, p3) = ((c[0], c[1]), (c[2], c[3]), (c[4], c[5]));
                    for k in 1..=8 {
                        let t = k as f64 / 8.0;
                        let u = 1.0 - t;
                        let f = |a: f64, b: f64, c: f64, d: f64| {
                            u * u * u * a
                                + 3.0 * u * u * t * b
                                + 3.0 * u * t * t * c
                                + t * t * t * d
                        };
                        cur.push((f(p0.0, p1.0, p2.0, p3.0), f(p0.1, p1.1, p2.1, p3.1)));
                    }
                }
            }
            _ => {}
        }
        nums.clear();
    };
    for tok in d.split_whitespace() {
        if let Ok(v) = tok.parse::<f64>() {
            nums.push(v);
            continue;
        }
        let c = tok.chars().next().unwrap_or(' ').to_ascii_lowercase();
        if "mnlbspc".contains(c) {
            flush(cmd, &mut nums, &mut cur, &mut out);
            cmd = c;
        }
    }
    flush(cmd, &mut nums, &mut cur, &mut out);
    if cur.len() > 2 {
        out.push(cur);
    }
    out
}

fn bbox(cs: &[Contour]) -> Option<(f64, f64, f64, f64)> {
    let mut it = cs.iter().flatten();
    let &(x, y) = it.next()?;
    let mut b = (x, y, x, y);
    for &(x, y) in it {
        b = (b.0.min(x), b.1.min(y), b.2.max(x), b.3.max(y));
    }
    Some(b)
}

/// Drawing events grouped by (start, end, position, alignment); groups
/// with at least `min` events, in time order.
pub fn drawing_groups(events: &[SubEvent], min: usize) -> Vec<DrawGroup> {
    type Key = (i64, i64, Option<(i64, i64)>, u8);
    let mut m: BTreeMap<Key, Vec<usize>> = BTreeMap::new();
    for e in events.iter().filter(|e| e.drawing.is_some()) {
        let k = (
            (e.start * 100.0).round() as i64,
            (e.end * 100.0).round() as i64,
            e.pos
                .map(|(x, y)| ((x * 10.0).round() as i64, (y * 10.0).round() as i64)),
            e.align,
        );
        m.entry(k).or_default().push(e.ordinal);
    }
    let by_ord: BTreeMap<usize, &SubEvent> = events.iter().map(|e| (e.ordinal, e)).collect();
    let mut out = Vec::new();
    for (_, ords) in m {
        if ords.len() < min {
            continue;
        }
        let first = by_ord[&ords[0]];
        let boxes: Vec<(f64, f64, f64, f64)> = ords
            .iter()
            .filter_map(|o| bbox(&contours(by_ord[o].drawing.as_deref()?)))
            .collect();
        let Some(all) = boxes
            .iter()
            .copied()
            .reduce(|a, b| (a.0.min(b.0), a.1.min(b.1), a.2.max(b.2), a.3.max(b.3)))
        else {
            continue;
        };
        let side = (all.2 - all.0).max(all.3 - all.1);
        let small: Vec<f64> = boxes
            .iter()
            .filter_map(|b| {
                let (w, h) = (b.2 - b.0, b.3 - b.1);
                let s = w.max(h);
                (s > 0.0 && (w - h).abs() <= 0.1 * s && s <= side / 8.0).then_some(s)
            })
            .collect();
        // A common module size: most small squares within 10 % of the
        // median.
        let mut sorted = small.clone();
        sorted.sort_by(f64::total_cmp);
        let med = sorted.get(sorted.len() / 2).copied().unwrap_or(0.0);
        let on_grid = small
            .iter()
            .filter(|s| (*s - med).abs() <= 0.1 * med)
            .count();
        out.push(DrawGroup {
            start: first.start,
            end: first.end,
            pos: first.pos,
            squares: small.len(),
            looks_qr: on_grid >= min && on_grid * 2 >= ords.len(),
            ordinals: ords,
        });
    }
    out.sort_by(|a, b| a.start.total_cmp(&b.start));
    out
}

/// A greyscale picture (0 black … 255 white).
#[derive(Debug, Clone)]
pub struct Raster {
    pub w: usize,
    pub h: usize,
    pub px: Vec<u8>,
}

fn lum(c: u32) -> u8 {
    let (r, g, b) = (c & 0xff, (c >> 8) & 0xff, (c >> 16) & 0xff);
    ((299 * r + 587 * g + 114 * b) / 1000) as u8
}

/// Paints the group's drawings in layer then file order, each filled with
/// the even-odd rule in its colour, over white, with a white margin of a
/// tenth of the size (the QR quiet zone).
pub fn rasterise(events: &[SubEvent], g: &DrawGroup) -> Option<Raster> {
    let mut evs: Vec<&SubEvent> = events
        .iter()
        .filter(|e| g.ordinals.binary_search(&e.ordinal).is_ok())
        .collect();
    evs.sort_by_key(|e| (e.layer, e.ordinal));
    let shapes: Vec<(u8, Vec<Contour>)> = evs
        .iter()
        .filter_map(|e| Some((lum(e.colour), contours(e.drawing.as_deref()?))))
        .collect();
    let all: Vec<Contour> = shapes.iter().flat_map(|s| s.1.clone()).collect();
    let (x0, y0, x1, y1) = bbox(&all)?;
    let side = (x1 - x0).max(y1 - y0);
    if side <= 0.0 {
        return None;
    }
    let s = (480.0 / side).clamp(0.25, 8.0);
    let margin = ((side * s) * 0.1).ceil().max(8.0);
    let w = ((x1 - x0) * s + 2.0 * margin).ceil() as usize;
    let h = ((y1 - y0) * s + 2.0 * margin).ceil() as usize;
    let mut px = vec![255u8; w * h];
    let tx = |x: f64| (x - x0) * s + margin;
    let ty = |y: f64| (y - y0) * s + margin;
    for (l, cs) in &shapes {
        let mut edges: Vec<(f64, f64, f64, f64)> = Vec::new();
        for c in cs {
            for k in 0..c.len() {
                let (a, b) = (c[k], c[(k + 1) % c.len()]);
                edges.push((tx(a.0), ty(a.1), tx(b.0), ty(b.1)));
            }
        }
        let ymin = edges.iter().map(|e| e.1.min(e.3)).fold(f64::MAX, f64::min);
        let ymax = edges.iter().map(|e| e.1.max(e.3)).fold(f64::MIN, f64::max);
        let r0 = ymin.floor().max(0.0) as usize;
        let r1 = (ymax.ceil() as usize).min(h);
        let mut xs: Vec<f64> = Vec::new();
        for row in r0..r1 {
            let yc = row as f64 + 0.5;
            xs.clear();
            for &(ax, ay, bx, by) in &edges {
                if (ay <= yc && yc < by) || (by <= yc && yc < ay) {
                    xs.push(ax + (yc - ay) / (by - ay) * (bx - ax));
                }
            }
            xs.sort_by(f64::total_cmp);
            for p in xs.as_chunks::<2>().0 {
                let a = (p[0] - 0.5).ceil().max(0.0) as usize;
                let b = ((p[1] - 0.5).ceil().max(0.0) as usize).min(w);
                for x in a..b {
                    px[row * w + x] = *l;
                }
            }
        }
    }
    Some(Raster { w, h, px })
}

/// A small picture of the group (`#` dark, `.` light rows, at most
/// 64×64) for Review; empty when nothing is drawn.
pub fn picture(events: &[SubEvent], g: &DrawGroup) -> Vec<String> {
    let Some(r) = rasterise(events, g) else {
        return vec![];
    };
    let k = r.w.max(r.h).div_ceil(64).max(1);
    let (w, h) = (r.w.div_ceil(k), r.h.div_ceil(k));
    (0..h)
        .map(|y| {
            (0..w)
                .map(|x| {
                    let v = r.px[(y * k).min(r.h - 1) * r.w + (x * k).min(r.w - 1)];
                    if v < 128 { '#' } else { '.' }
                })
                .collect()
        })
        .collect()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::SubFormat;
    use crate::events::parse_events;

    /// A version 2 QR code (25×25, byte mode, level L, mask 0) of a made-up
    /// link: `https://send.monobank.ua/jar/abc`.
    pub const QR: [&str; 25] = [
        "#######...##..##..#######",
        "#.....#..#.##..##.#.....#",
        "#.###.#.#..#..##..#.###.#",
        "#.###.#...#...#...#.###.#",
        "#.###.#...###.##..#.###.#",
        "#.....#....#.#.#..#.....#",
        "#######.#.#.#.#.#.#######",
        "........##...##.#........",
        "###.######...#.####...#..",
        "###.#..###..#...###.....#",
        "####..#####..#...###..###",
        "###.#...####.#..#..#...#.",
        "#####.#.#.#.##.#####.#.##",
        "..#.#..###..#...###..#..#",
        "#.#.#####.#.###..#.#..###",
        ".#...#...##..######.#..#.",
        "#..#.##.##############...",
        "........#...#..##...##.##",
        "#######.###..#.##.#.##.##",
        "#.....#.#...##..#...##.#.",
        "#.###.#.##.###..######..#",
        "#.###.#...#..####..######",
        "#.###.#.##.....#....#...#",
        "#.....#.#..#.####...##.#.",
        "#######.#.#.##..#.##...##",
    ];

    /// The QR code drawn the way a fansub studio draws it: a white square
    /// (layer 0), the three finder patterns as an outer square with an
    /// inner hole plus their centre, and one 8×8 square per other dark
    /// module, all at the same time and `\pos`.
    pub fn qr_ass_events(start: &str, end: &str) -> String {
        let m = 8;
        let n = QR.len() as i64;
        let sq = |x: i64, y: i64, s: i64| {
            format!(
                "m {x} {y} l {} {y} {} {} {x} {}",
                x + s,
                x + s,
                y + s,
                y + s
            )
        };
        let ev = |layer: u8, colour: &str, d: String| {
            format!(
                "Dialogue: {layer},{start},{end},Logo,,0,0,0,,{{\\an7\\pos(1500,700)\\1c&H{colour}&\\p1}}{d}{{\\p0}}\n"
            )
        };
        let mut s = ev(0, "FFFFFF", sq(-2 * m, -2 * m, (n + 4) * m));
        let finders = [(0, 0), (0, n - 7), (n - 7, 0)];
        for &(r, c) in &finders {
            let (x, y) = (c * m, r * m);
            s.push_str(&ev(
                1,
                "000000",
                format!("{} {}", sq(x, y, 7 * m), sq(x + m, y + m, 5 * m)),
            ));
            s.push_str(&ev(1, "000000", sq(x + 2 * m, y + 2 * m, 3 * m)));
        }
        for (r, row) in QR.iter().enumerate() {
            for (c, ch) in row.chars().enumerate() {
                let (r, c) = (r as i64, c as i64);
                let in_finder = finders
                    .iter()
                    .any(|&(fr, fc)| (fr..fr + 7).contains(&r) && (fc..fc + 7).contains(&c));
                if ch == '#' && !in_finder {
                    s.push_str(&ev(1, "000000", sq(c * m, r * m, m)));
                }
            }
        }
        s
    }

    pub fn qr_script() -> String {
        format!(
            "[Script Info]\nPlayResX: 1920\nPlayResY: 1080\n\n[V4+ Styles]\nFormat: Name, Fontname, Fontsize, PrimaryColour, Alignment\nStyle: Default,Arial,20,&H00FFFFFF,2\nStyle: Logo,Arial,20,&H00FFFFFF,7\n\n[Events]\nFormat: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\nDialogue: 0,0:00:00.00,0:00:10.00,Default,,0,0,0,,Підтримайте нас на Скарбничці\n{}Dialogue: 0,0:01:00.00,0:01:02.00,Default,,0,0,0,,Звичайна репліка\n",
            qr_ass_events("0:00:00.00", "0:00:10.00")
        )
    }

    #[test]
    fn a_qr_code_drawn_with_squares_is_detected() {
        let (_, ev) = parse_events(&qr_script(), SubFormat::Ass);
        let groups = drawing_groups(&ev, MIN_GROUP);
        assert_eq!(groups.len(), 1);
        let g = &groups[0];
        // Background + 3 finders × 2 + the other dark modules: one group.
        assert!(g.ordinals.len() > 150, "{}", g.ordinals.len());
        assert!(g.squares > 150, "{}", g.squares);
        assert!(g.looks_qr);
        assert_eq!((g.start, g.end), (0.0, 10.0));
        // The picture for Review: at most 64×64, dark where the modules are.
        let p = picture(&ev, g);
        assert!(!p.is_empty() && p.len() <= 64, "{}", p.len());
        assert!(p.iter().all(|r| r.len() <= 64));
        assert!(p.iter().any(|r| r.contains('#')));
    }

    /// `n` drawing events of `side`-unit squares on a grid with `gap`
    /// between them, at one time and position.
    fn grid_of_squares(n: usize, side: i64, gap: i64) -> String {
        let cols = (n as f64).sqrt().ceil() as i64;
        let mut s = String::from(
            "[Script Info]\nPlayResX: 1920\nPlayResY: 1080\n\n[Events]\nFormat: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\n",
        );
        for i in 0..n as i64 {
            let (x, y) = ((i % cols) * (side + gap), (i / cols) * (side + gap));
            s.push_str(&format!(
                "Dialogue: 0,0:00:00.00,0:00:05.00,Default,,0,0,0,,{{\\an7\\pos(100,100)\\p1}}m {x} {y} l {} {y} {} {} {x} {}{{\\p0}}\n",
                x + side,
                x + side,
                y + side,
                y + side
            ));
        }
        s
    }

    #[test]
    fn a_logo_of_large_shapes_is_not_qr_like() {
        // 25 large squares (a fifth of the drawing each): a logo or a
        // mosaic, not QR modules.
        let (_, ev) = parse_events(&grid_of_squares(25, 100, 20), SubFormat::Ass);
        let g = drawing_groups(&ev, MIN_GROUP);
        assert_eq!(g.len(), 1);
        assert!(!g[0].looks_qr, "{:?}", g[0].squares);
        // Shapes of many sizes (a lettering logo): no common module size.
        let mut s = String::from(
            "[Events]\nFormat: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\n",
        );
        for i in 0..30i64 {
            let (x, w, h) = (i * 40, 4 + i, 6 + 2 * i);
            s.push_str(&format!(
                "Dialogue: 0,0:00:00.00,0:00:05.00,Default,,0,0,0,,{{\\pos(10,10)\\p1}}m {x} 0 l {} 0 {} {h} {x} {h}{{\\p0}}\n",
                x + w,
                x + w
            ));
        }
        let (_, ev) = parse_events(&s, SubFormat::Ass);
        let g = drawing_groups(&ev, MIN_GROUP);
        assert_eq!(g.len(), 1);
        assert!(!g[0].looks_qr);
        // Too few drawing events to be looked at.
        let (_, ev) = parse_events(&grid_of_squares(12, 8, 0), SubFormat::Ass);
        assert!(drawing_groups(&ev, MIN_GROUP).is_empty());
    }

    #[test]
    fn even_odd_leaves_the_finder_hole_white() {
        let d = "m 0 0 l 56 0 56 56 0 56 m 8 8 l 48 8 48 48 8 48";
        let cs = contours(d);
        assert_eq!(cs.len(), 2);
        let e = SubEvent {
            ordinal: 0,
            n: 1,
            start: 0.0,
            end: 1.0,
            layer: 0,
            style: String::new(),
            raw: String::new(),
            text: String::new(),
            pos: None,
            align: 7,
            drawing: Some(d.into()),
            colour: 0,
        };
        let g = DrawGroup {
            start: 0.0,
            end: 1.0,
            pos: None,
            ordinals: vec![0],
            squares: 0,
            looks_qr: false,
        };
        let r = rasterise(&[e], &g).unwrap();
        let at = |fx: f64, fy: f64| {
            let m = ((r.w as f64) - 56.0 * (480.0f64 / 56.0).min(8.0)) / 2.0;
            let s = (480.0f64 / 56.0).min(8.0);
            r.px[((fy * s + m) as usize) * r.w + (fx * s + m) as usize]
        };
        assert_eq!(at(4.0, 4.0), 0); // the ring
        assert_eq!(at(28.0, 28.0), 255); // the hole
    }
}
