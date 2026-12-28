//! Act-break pauses: a fill from the original inside the programme that
//! sits on black frames of the base video is labelled and confirmed
//! automatically.

use std::path::Path;

use anyhow::Result;
use edl::{Edl, EdlItem};
use project::ActBreakPause;
use tools::Tools;

/// Longest fill that can be an act-break pause (s).
pub const MAX_PAUSE_SECS: f64 = 10.0;
/// Share of the fill that must be black.
pub const MIN_BLACK_SHARE: f64 = 0.6;
/// The `blackdetect` filter: spans ≥ 0.3 s, picture ≥ 98 % black, pixels
/// ≤ 10 % luma.
const BLACKDETECT: &str = "blackdetect=d=0.3:pic_th=0.98:pix_th=0.10";
/// Seconds of video checked before and after a fill.
const MARGIN: f64 = 0.5;

/// Black spans `(start, end)` in video seconds of `[start, start+dur)`.
pub fn black_spans(tools: &Tools, video: &Path, start: f64, dur: f64) -> Result<Vec<(f64, f64)>> {
    let t0 = start.max(0.0);
    let out = tools
        .command(tools::ToolId::Ffmpeg)?
        .args(["-hide_banner", "-nostats", "-ss"])
        .arg(format!("{t0:.3}"))
        .arg("-t")
        .arg(format!("{dur:.3}"))
        .arg("-i")
        .path_arg(video)
        .args([
            "-map",
            "0:v:0",
            "-an",
            "-sn",
            "-vf",
            BLACKDETECT,
            "-f",
            "null",
            "-",
        ])
        .run_checked()?;
    let text = String::from_utf8_lossy(&out.stderr);
    Ok(parse_blackdetect(&text)
        .into_iter()
        .map(|(a, b)| (a + t0, b + t0))
        .collect())
}

/// `black_start:1.2 black_end:2.8 …` lines (seconds from the cut start).
pub fn parse_blackdetect(text: &str) -> Vec<(f64, f64)> {
    let num = |line: &str, key: &str| -> Option<f64> {
        let i = line.find(key)? + key.len();
        line[i..].split_whitespace().next()?.parse().ok()
    };
    text.lines()
        .filter_map(|l| Some((num(l, "black_start:")?, num(l, "black_end:")?)))
        .collect()
}

/// The fills that can be pauses: inside the programme (not at the start,
/// not running to the end), at most [`MAX_PAUSE_SECS`]. `(a, b)` samples.
pub fn pause_candidates(edl: &Edl) -> Vec<(i64, i64)> {
    let end = edl.out_len();
    let r = edl.rate as f64;
    edl.items
        .iter()
        .filter_map(|it| match it {
            EdlItem::Fill { out_start, len, .. }
                if *out_start > 0 && out_start + len < end && *len as f64 / r <= MAX_PAUSE_SECS =>
            {
                Some((*out_start, out_start + len))
            }
            _ => None,
        })
        .collect()
}

/// A pause when black covers at least [`MIN_BLACK_SHARE`] of the fill
/// (`a`, `b` in seconds; spans in the same time).
pub fn pause_of(a: f64, b: f64, spans: &[(f64, f64)], key: String) -> Option<ActBreakPause> {
    let black: f64 = spans
        .iter()
        .map(|&(x, y)| (y.min(b) - x.max(a)).max(0.0))
        .sum();
    (b > a && black >= MIN_BLACK_SHARE * (b - a)).then_some(ActBreakPause {
        start_secs: a,
        end_secs: b,
        black_secs: black,
        key,
    })
}

/// The act-break pauses of `edl`: each candidate fill checked against the
/// base video (`video_delay` = video time − output time, s).
pub fn detect(
    tools: &Tools,
    video: &Path,
    edl: &Edl,
    video_delay: f64,
) -> Result<Vec<ActBreakPause>> {
    let r = edl.rate as f64;
    let mut out = Vec::new();
    for (a, b) in pause_candidates(edl) {
        let (ta, tb) = (a as f64 / r, b as f64 / r);
        let spans = black_spans(
            tools,
            video,
            ta + video_delay - MARGIN,
            tb - ta + 2.0 * MARGIN,
        )?;
        let spans: Vec<(f64, f64)> = spans
            .into_iter()
            .map(|(x, y)| (x - video_delay, y - video_delay))
            .collect();
        if let Some(p) = pause_of(ta, tb, &spans, format!("fill@{a}-{b}")) {
            out.push(p);
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pauses_need_black_on_most_of_the_fill() {
        let p = pause_of(100.0, 101.6, &[(99.95, 101.55)], "k".into()).unwrap();
        assert!((p.black_secs - 1.55).abs() < 1e-9);
        assert!(pause_of(100.0, 101.6, &[(100.0, 100.5)], "k".into()).is_none());
        assert!(pause_of(100.0, 101.6, &[], "k".into()).is_none());
        let t = "[blackdetect @ 0x1] black_start:0.48 black_end:2.08 black_duration:1.6\nother\n";
        assert_eq!(parse_blackdetect(t), vec![(0.48, 2.08)]);
    }

    /// A generated video: 3 s of grey, 1.6 s of black, 3 s of grey.
    #[test]
    fn black_spans_of_a_generated_video() {
        if !testkit::have_tools(&[tools::ToolId::Ffmpeg]) {
            return;
        }
        let tools = testkit::tools();
        let dir = testkit::work_dir("pauses");
        let v = dir.join("black.mkv");
        tools
            .command(tools::ToolId::Ffmpeg)
            .unwrap()
            .args(["-v", "error", "-y", "-f", "lavfi", "-i"])
            .arg("color=c=gray:s=160x90:r=24:d=3")
            .args(["-f", "lavfi", "-i"])
            .arg("color=c=black:s=160x90:r=24:d=1.6")
            .args(["-f", "lavfi", "-i"])
            .arg("color=c=gray:s=160x90:r=24:d=3")
            .args([
                "-filter_complex",
                "[0:v][1:v][2:v]concat=n=3:v=1:a=0[v]",
                "-map",
                "[v]",
                "-c:v",
                "ffv1",
            ])
            .path_arg(&v)
            .run_checked()
            .unwrap();
        let spans = black_spans(&tools, &v, 2.0, 4.0).unwrap();
        assert_eq!(spans.len(), 1, "{spans:?}");
        assert!(
            (spans[0].0 - 3.0).abs() < 0.1 && (spans[0].1 - 4.6).abs() < 0.1,
            "{spans:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
