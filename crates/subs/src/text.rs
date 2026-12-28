//! SRT and ASS/SSA timestamp remapping. Everything except
//! the event times is kept byte for byte (BOM, line endings, styles,
//! comments, override tags).

use crate::ShiftReport;
use crate::map::TimeMap;

/// Splits keeping line terminators.
fn lines(text: &str) -> Vec<&str> {
    text.split_inclusive('\n').collect()
}

fn eol(line: &str) -> &str {
    if line.ends_with("\r\n") {
        "\r\n"
    } else if line.ends_with('\n') {
        "\n"
    } else {
        ""
    }
}

// ------------------------------------------------------------------ SRT

pub fn parse_srt_time(s: &str) -> Option<f64> {
    let s = s.trim();
    let (hms, ms) = s.split_once([',', '.'])?;
    let mut it = hms.split(':');
    let h: f64 = it.next()?.trim().parse().ok()?;
    let m: f64 = it.next()?.parse().ok()?;
    let sec: f64 = it.next()?.parse().ok()?;
    let frac: f64 = format!("0.{ms}").parse().ok()?;
    Some(h * 3600.0 + m * 60.0 + sec + frac)
}

pub fn format_srt_time(t: f64) -> String {
    let ms = (t.max(0.0) * 1000.0).round() as u64;
    format!(
        "{:02}:{:02}:{:02},{:03}",
        ms / 3_600_000,
        ms / 60_000 % 60,
        ms / 1000 % 60,
        ms % 1000
    )
}

/// Remaps an SRT file. Events inside cuts are dropped, events straddling a
/// boundary are clamped, and the cues are renumbered.
pub fn shift_srt(text: &str, map: &TimeMap) -> (String, ShiftReport) {
    let mut rep = ShiftReport::new("srt");
    let ls = lines(text);
    let nl = ls
        .first()
        .map(|l| eol(l))
        .filter(|e| !e.is_empty())
        .unwrap_or("\n");
    // Blocks separated by blank lines.
    let mut blocks: Vec<Vec<&str>> = vec![];
    let mut cur: Vec<&str> = vec![];
    for l in ls {
        if l.trim().is_empty() {
            if !cur.is_empty() {
                blocks.push(std::mem::take(&mut cur));
            }
        } else {
            cur.push(l);
        }
    }
    if !cur.is_empty() {
        blocks.push(cur);
    }
    let mut out = String::new();
    let bom = text.starts_with('\u{feff}');
    if bom {
        out.push('\u{feff}');
    }
    let mut n = 0;
    for b in blocks {
        let ti = b.iter().position(|l| l.contains("-->"));
        let Some(ti) = ti else {
            continue;
        };
        rep.events_in += 1;
        let tl = b[ti].trim_end_matches(['\r', '\n']);
        let (a, rest) = tl.split_once("-->").expect("has -->");
        let (bt, extra) = match rest.trim_start().split_once(' ') {
            Some((x, y)) => (x, format!(" {y}")),
            None => (rest.trim(), String::new()),
        };
        let (Some(s), Some(e)) = (parse_srt_time(a), parse_srt_time(bt)) else {
            rep.unparsed += 1;
            continue;
        };
        let Some((ns, ne, clamped)) = map.map_span(s, e) else {
            rep.dropped += 1;
            continue;
        };
        if ne <= 0.0 || ne <= ns {
            rep.dropped += 1;
            continue;
        }
        rep.clamped += clamped as usize;
        n += 1;
        rep.events_out += 1;
        out.push_str(&format!("{n}{nl}"));
        out.push_str(&format!(
            "{} --> {}{extra}{nl}",
            format_srt_time(ns),
            format_srt_time(ne)
        ));
        for l in &b[ti + 1..] {
            out.push_str(l.trim_end_matches(['\r', '\n']));
            out.push_str(nl);
        }
        out.push_str(nl);
    }
    (out, rep)
}

// ------------------------------------------------------------------ ASS

pub fn parse_ass_time(s: &str) -> Option<f64> {
    let mut it = s.trim().split(':');
    let h: f64 = it.next()?.parse().ok()?;
    let m: f64 = it.next()?.parse().ok()?;
    let sec: f64 = it.next()?.parse().ok()?;
    Some(h * 3600.0 + m * 60.0 + sec)
}

pub fn format_ass_time(t: f64) -> String {
    let cs = (t.max(0.0) * 100.0).round() as u64;
    format!(
        "{}:{:02}:{:02}.{:02}",
        cs / 360_000,
        cs / 6000 % 60,
        cs / 100 % 60,
        cs % 100
    )
}

/// Remaps `Dialogue:`/`Comment:` lines of the `[Events]` section using its
/// `Format:` line (Start/End columns).
pub fn shift_ass(text: &str, map: &TimeMap) -> (String, ShiftReport) {
    let mut rep = ShiftReport::new("ass");
    let mut out = String::with_capacity(text.len());
    let mut in_events = false;
    let mut cols: Option<(usize, usize, usize)> = None; // start, end, count
    for l in lines(text) {
        let body = l.trim_end_matches(['\r', '\n']);
        let t = body.trim_start_matches('\u{feff}').trim_start();
        if t.starts_with('[') {
            in_events = t.eq_ignore_ascii_case("[events]");
            out.push_str(l);
            continue;
        }
        if in_events && let Some(f) = t.strip_prefix("Format:") {
            let names: Vec<String> = f.split(',').map(|x| x.trim().to_lowercase()).collect();
            let s = names.iter().position(|n| n == "start");
            let e = names.iter().position(|n| n == "end");
            cols = s.zip(e).map(|(s, e)| (s, e, names.len()));
            out.push_str(l);
            continue;
        }
        let kind = ["Dialogue:", "Comment:"]
            .into_iter()
            .find(|k| t.starts_with(k));
        let (Some(kind), true, Some((si, ei, nc))) = (kind, in_events, cols) else {
            out.push_str(l);
            continue;
        };
        rep.events_in += 1;
        let prefix_len = body.len() - t.len() + kind.len();
        let fields: Vec<&str> = body[prefix_len..].splitn(nc, ',').collect();
        let parsed = fields
            .get(si)
            .and_then(|x| parse_ass_time(x))
            .zip(fields.get(ei).and_then(|x| parse_ass_time(x)));
        let Some((s, e)) = parsed else {
            rep.unparsed += 1;
            out.push_str(l);
            continue;
        };
        let Some((ns, ne, clamped)) = map.map_span(s, e) else {
            rep.dropped += 1;
            continue;
        };
        if ne <= 0.0 || ne < ns {
            rep.dropped += 1;
            continue;
        }
        rep.clamped += clamped as usize;
        rep.events_out += 1;
        let mut f: Vec<String> = fields.iter().map(|x| x.to_string()).collect();
        // Keep the original field's leading whitespace.
        let lead = |x: &str| x.len() - x.trim_start().len();
        f[si] = format!("{}{}", &fields[si][..lead(fields[si])], format_ass_time(ns));
        f[ei] = format!("{}{}", &fields[ei][..lead(fields[ei])], format_ass_time(ne));
        out.push_str(&body[..prefix_len]);
        out.push_str(&f.join(","));
        out.push_str(eol(l));
    }
    (out, rep)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_round_trip() {
        assert_eq!(parse_srt_time("01:02:03,456"), Some(3723.456));
        assert_eq!(format_srt_time(3723.456), "01:02:03,456");
        assert_eq!(parse_ass_time("1:02:03.45"), Some(3723.45));
        assert_eq!(format_ass_time(3723.45), "1:02:03.45");
        assert_eq!(format_ass_time(-1.0), "0:00:00.00");
    }
}
