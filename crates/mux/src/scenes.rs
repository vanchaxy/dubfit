//! Scene starts of the base video for chapters: per-frame scene
//! scores from ffmpeg at the video's own timestamps, the first frame of a
//! scene, and frame times and thumbnails for the editor.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tools::{ToolId, Tools};

use crate::MuxError;

/// Default scene threshold (ffmpeg's scene score, 0–1).
pub const DEFAULT_THRESHOLD: f64 = 0.30;
/// How far a scene start is looked for around a chapter (seconds).
pub const SCENE_REACH: f64 = 2.0;
/// Decoded around a time asked for: the reach plus a margin, so the
/// frame before the first one in reach has been seen too.
pub const SCAN_PAD: f64 = 2.5;
/// A time this close after a frame's timestamp is on that frame.
const EPS: f64 = 0.0005;

/// One decoded frame: its timestamp (seconds) and scene score against
/// the frame before it (`None`: the first frame a scan saw).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct SceneFrame {
    pub t: f64,
    #[serde(default)]
    pub score: Option<f32>,
}

/// The scene scores of the parts of a video decoded so far.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SceneMap {
    /// The stream's time base (`num`, `den`).
    pub time_base: (i64, i64),
    /// Sorted by time.
    pub frames: Vec<SceneFrame>,
    /// Decoded spans (seconds), sorted and merged.
    pub spans: Vec<(f64, f64)>,
}

/// Where a time sits against the scenes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Placement {
    /// The frame the time falls in is the first frame of a scene.
    pub on_start: bool,
    /// That frame's timestamp.
    pub frame: Option<f64>,
    /// The scene start to use (the frame itself when `on_start`, else the
    /// nearest start in reach).
    pub start: Option<f64>,
    /// Frames from the time's frame to `start` (positive: the scene
    /// starts later, the chapter is early).
    pub frames_off: i64,
}

impl SceneMap {
    pub fn new(time_base: (i64, i64)) -> Self {
        Self {
            time_base,
            ..Default::default()
        }
    }

    /// Whether `[a, b]` was decoded.
    pub fn covers(&self, a: f64, b: f64) -> bool {
        self.spans
            .iter()
            .any(|&(x, y)| x <= a + EPS && y >= b - EPS)
    }

    /// The windows of `want` not decoded yet, merged.
    pub fn missing(&self, want: &[(f64, f64)]) -> Vec<(f64, f64)> {
        let mut w: Vec<(f64, f64)> = want
            .iter()
            .copied()
            .filter(|&(a, b)| !self.covers(a.max(0.0), b))
            .map(|(a, b)| (a.max(0.0), b))
            .collect();
        w.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut out: Vec<(f64, f64)> = Vec::new();
        for (a, b) in w {
            match out.last_mut() {
                Some(l) if a <= l.1 + 0.5 => l.1 = l.1.max(b),
                _ => out.push((a, b)),
            }
        }
        out
    }

    /// Merges a scan of `span`: frames by timestamp (a known score wins
    /// over a missing one) and the span.
    pub fn add(&mut self, scanned: &[SceneFrame], span: (f64, f64)) {
        for f in scanned {
            match self
                .frames
                .binary_search_by(|x| x.t.total_cmp(&f.t))
                .or_else(|i| {
                    // The same frame read twice can differ in the last bit.
                    for j in [i.wrapping_sub(1), i] {
                        if self.frames.get(j).is_some_and(|x| (x.t - f.t).abs() < 1e-6) {
                            return Ok(j);
                        }
                    }
                    Err(i)
                }) {
                Ok(i) => {
                    if f.score.is_some() {
                        self.frames[i].score = f.score;
                    }
                }
                Err(i) => self.frames.insert(i, *f),
            }
        }
        // The first scanned frame has no score: the span starts at the
        // second one (unless the scan began at the video's start).
        let first_known = scanned.iter().find(|f| f.score.is_some()).map(|f| f.t);
        let last = scanned.last().map(|f| f.t);
        if let (Some(a), Some(b)) = (first_known, last) {
            let a = if span.0 <= EPS { 0.0 } else { a };
            // Up to the end asked for: past the last frame there is none.
            let b = span.1.max(b);
            self.spans.push((a, b));
            self.spans.sort_by(|x, y| x.0.total_cmp(&y.0));
            let mut m: Vec<(f64, f64)> = Vec::new();
            for (x, y) in std::mem::take(&mut self.spans) {
                match m.last_mut() {
                    Some(l) if x <= l.1 + EPS => l.1 = l.1.max(y),
                    _ => m.push((x, y)),
                }
            }
            self.spans = m;
        }
    }

    /// The frame `t` falls in: the last frame with timestamp ≤ t + 0.5 ms.
    pub fn frame_at(&self, t: f64) -> Option<usize> {
        let i = self.frames.partition_point(|f| f.t <= t + EPS);
        i.checked_sub(1)
    }

    /// Frame `i` is the first frame of a scene.
    pub fn is_start(&self, i: usize, threshold: f64) -> bool {
        self.frames
            .get(i)
            .and_then(|f| f.score)
            .is_some_and(|s| f64::from(s) > threshold)
    }

    /// The scene start for `t`: its own frame when that starts a scene,
    /// else the start nearest in time within `reach`.
    pub fn nearest_start(&self, t: f64, reach: f64, threshold: f64) -> Option<usize> {
        if let Some(i) = self.frame_at(t)
            && self.is_start(i, threshold)
        {
            return Some(i);
        }
        let lo = self.frames.partition_point(|f| f.t < t - reach - EPS);
        let hi = self.frames.partition_point(|f| f.t <= t + reach + EPS);
        (lo..hi)
            .filter(|&i| self.is_start(i, threshold))
            .min_by(|&a, &b| {
                (self.frames[a].t - t)
                    .abs()
                    .total_cmp(&(self.frames[b].t - t).abs())
            })
    }

    /// Where `t` sits: on a scene's first frame, or how many frames off
    /// the nearest start within `reach`. A time at or before the first
    /// frame of the video counts as on a start.
    pub fn place(&self, t: f64, reach: f64, threshold: f64) -> Placement {
        let Some(i) = self.frame_at(t) else {
            let first = self.frames.first().map(|f| f.t);
            let at_start = self.spans.first().is_some_and(|s| s.0 <= EPS);
            return Placement {
                on_start: at_start,
                frame: first,
                start: first.filter(|_| at_start),
                frames_off: 0,
            };
        };
        let frame = Some(self.frames[i].t);
        if self.is_start(i, threshold) {
            return Placement {
                on_start: true,
                frame,
                start: frame,
                frames_off: 0,
            };
        }
        match self.nearest_start(t, reach, threshold) {
            Some(s) => Placement {
                on_start: false,
                frame,
                start: Some(self.frames[s].t),
                frames_off: s as i64 - i as i64,
            },
            None => Placement {
                on_start: false,
                frame,
                start: None,
                frames_off: 0,
            },
        }
    }
}

/// "6 frames before the first frame of a scene", "on the first frame of
/// a scene", "mid-scene".
pub fn placement_words(p: &Placement) -> String {
    let n = p.frames_off.unsigned_abs();
    let fr = if n == 1 { "frame" } else { "frames" };
    match (p.on_start, p.start) {
        (true, _) => "on the first frame of a scene".into(),
        (false, Some(_)) if p.frames_off > 0 => {
            format!("{n} {fr} before the first frame of a scene")
        }
        (false, Some(_)) => format!("{n} {fr} after the first frame of a scene"),
        (false, None) => "mid-scene".into(),
    }
}

/// The parts of ffmpeg's `metadata=print` log a scan needs: (pts, score)
/// per frame, in order.
pub fn parse_scores(log: &str) -> Vec<(i64, Option<f32>)> {
    let mut out: Vec<(i64, Option<f32>)> = Vec::new();
    for l in log.lines() {
        if let Some(p) = l.split(" pts:").nth(1) {
            if let Some(v) = p.split_whitespace().next().and_then(|x| x.parse().ok()) {
                out.push((v, None));
            }
        } else if let Some(v) = l.split("lavfi.scene_score=").nth(1)
            && let Some(last) = out.last_mut()
        {
            last.1 = v.trim().parse().ok();
        }
    }
    out
}

fn tb_secs(pts: i64, tb: (i64, i64)) -> f64 {
    pts as f64 * tb.0 as f64 / tb.1.max(1) as f64
}

/// The first video stream's time base, frame rate and start time.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct VideoClock {
    pub time_base: (i64, i64),
    pub fps: f64,
    pub start: f64,
}

impl VideoClock {
    /// A frame's number at the stream's frame rate from its start.
    pub fn number(&self, t: f64) -> i64 {
        ((t - self.start) * self.fps).round() as i64
    }
}

fn ratio(s: &str) -> Option<(i64, i64)> {
    let (a, b) = s.trim().split_once('/')?;
    Some((a.parse().ok()?, b.parse().ok()?))
}

pub fn video_clock(tools: &Tools, file: &Path) -> Result<VideoClock, MuxError> {
    let o = tools
        .command(ToolId::Ffprobe)?
        .args(["-v", "error", "-select_streams", "v:0", "-show_entries"])
        .arg("stream=time_base,r_frame_rate,avg_frame_rate,start_time")
        .args(["-of", "default=nw=1"])
        .path_arg(file)
        .timeout(Duration::from_secs(60))
        .run()?;
    if !o.success() {
        return Err(MuxError::Tool {
            tool: "ffprobe".into(),
            code: o.status.code(),
            tail: o.stderr_lossy(),
        });
    }
    let text = o.stdout_lossy();
    let get = |k: &str| {
        text.lines()
            .find_map(|l| l.strip_prefix(&format!("{k}=")).map(str::to_string))
    };
    let tb = get("time_base")
        .and_then(|v| ratio(&v))
        .filter(|t| t.0 > 0 && t.1 > 0)
        .ok_or_else(|| MuxError::Spec("the base has no video stream".into()))?;
    let fps = ["r_frame_rate", "avg_frame_rate"]
        .iter()
        .filter_map(|k| get(k).and_then(|v| ratio(&v)))
        .find(|r| r.0 > 0 && r.1 > 0)
        .map_or(24.0, |(a, b)| a as f64 / b as f64);
    let start = get("start_time")
        .and_then(|v| v.parse().ok())
        .unwrap_or(0.0);
    Ok(VideoClock {
        time_base: tb,
        fps,
        start,
    })
}

/// Decodes `[from, to]` of the first video stream and reads each frame's
/// scene score (real timestamps: `-copyts`, pts × time base).
pub fn scan(
    tools: &Tools,
    file: &Path,
    from: f64,
    to: f64,
    time_base: (i64, i64),
) -> Result<Vec<SceneFrame>, MuxError> {
    let from = from.max(0.0);
    let o = tools
        .command(ToolId::Ffmpeg)?
        .args(["-hide_banner", "-nostats", "-copyts", "-ss"])
        .arg(format!("{from:.6}"))
        .arg("-to")
        .arg(format!("{to:.6}"))
        .arg("-i")
        .path_arg(file)
        .args([
            "-map",
            "0:v:0",
            "-an",
            "-sn",
            "-dn",
            "-vf",
            "select='gte(scene,0)',metadata=print",
            "-f",
            "null",
            "-",
        ])
        .timeout(Duration::from_secs(600))
        .run()?;
    if !o.success() {
        return Err(MuxError::Tool {
            tool: "ffmpeg".into(),
            code: o.status.code(),
            tail: o.stderr_tail(20),
        });
    }
    let mut v: Vec<SceneFrame> = parse_scores(&o.stderr_lossy())
        .into_iter()
        .map(|(p, s)| SceneFrame {
            t: tb_secs(p, time_base),
            score: s,
        })
        .collect();
    v.sort_by(|a, b| a.t.total_cmp(&b.t));
    if let Some(f) = v.first_mut() {
        // No frame before the first one: a score only at the video's start.
        f.score = (from <= EPS).then_some(1.0);
    }
    Ok(v)
}

/// The timestamps of the video frames within `reach` of `t` (packets
/// only, no decoding), sorted.
pub fn frame_times(
    tools: &Tools,
    file: &Path,
    t: f64,
    reach: f64,
    time_base: (i64, i64),
) -> Result<Vec<f64>, MuxError> {
    let from = (t - reach).max(0.0);
    let o = tools
        .command(ToolId::Ffprobe)?
        .args(["-v", "error", "-select_streams", "v:0", "-read_intervals"])
        .arg(format!("{from:.6}%{:.6}", t + reach))
        .args(["-show_entries", "packet=pts", "-of", "csv=p=0"])
        .path_arg(file)
        .timeout(Duration::from_secs(120))
        .run()?;
    if !o.success() {
        return Err(MuxError::Tool {
            tool: "ffprobe".into(),
            code: o.status.code(),
            tail: o.stderr_lossy(),
        });
    }
    let mut v: Vec<f64> = o
        .stdout_lossy()
        .lines()
        .filter_map(|l| l.trim().trim_end_matches(',').parse::<i64>().ok())
        .map(|p| tb_secs(p, time_base))
        .filter(|x| *x >= from - EPS && *x <= t + reach + EPS)
        .collect();
    v.sort_by(f64::total_cmp);
    v.dedup_by(|a, b| (*a - *b).abs() < 1e-7);
    Ok(v)
}

/// JPEG thumbnails of the frames at `times` (sorted timestamps of
/// consecutive frames), `width` pixels wide, written into `dir`; in the
/// order of `times` (a frame ffmpeg didn't give is `None`).
pub fn thumbs(
    tools: &Tools,
    file: &Path,
    times: &[f64],
    width: u32,
    dir: &Path,
) -> Result<Vec<Option<PathBuf>>, MuxError> {
    let (Some(&a), Some(&b)) = (times.first(), times.last()) else {
        return Ok(vec![]);
    };
    std::fs::create_dir_all(dir).map_err(|e| MuxError::Spec(format!("{}: {e}", dir.display())))?;
    let o = tools
        .command(ToolId::Ffmpeg)?
        .args(["-v", "error", "-copyts", "-ss"])
        .arg(format!("{:.6}", (a - 1.0).max(0.0)))
        .arg("-to")
        .arg(format!("{:.6}", b + 0.05))
        .arg("-i")
        .path_arg(file)
        .args(["-map", "0:v:0", "-an", "-sn", "-dn", "-vf"])
        .arg(format!(
            "select='between(t\\,{:.6}\\,{:.6})',scale={}:-2",
            a - EPS,
            b + EPS,
            width.clamp(32, 640)
        ))
        .args(["-fps_mode", "passthrough", "-q:v", "5", "-y"])
        .path_arg(dir.join("%03d.jpg"))
        .timeout(Duration::from_secs(300))
        .run()?;
    if !o.success() {
        return Err(MuxError::Tool {
            tool: "ffmpeg".into(),
            code: o.status.code(),
            tail: o.stderr_tail(20),
        });
    }
    Ok((1..=times.len())
        .map(|i| {
            let p = dir.join(format!("{i:03}.jpg"));
            p.is_file().then_some(p)
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn map(scores: &[(f64, Option<f32>)], span: (f64, f64)) -> SceneMap {
        let mut m = SceneMap::new((1, 1000));
        let f: Vec<SceneFrame> = scores
            .iter()
            .map(|&(t, score)| SceneFrame { t, score })
            .collect();
        m.add(&f, span);
        m
    }

    /// 24 fps frames from `a` to `b` (ms timestamps), a cut at each of `cuts`.
    fn film(a: usize, b: usize, cuts: &[usize], first: Option<f32>) -> Vec<(f64, Option<f32>)> {
        (a..b)
            .map(|i| {
                let t = (i as f64 * 1001.0 / 24.0).round() / 1000.0;
                let s = if i == a {
                    first
                } else if cuts.contains(&i) {
                    Some(0.8)
                } else {
                    Some(0.02)
                };
                (t, s)
            })
            .collect()
    }

    #[test]
    fn parses_ffmpeg_scene_scores() {
        let log = "[Parsed_metadata_1 @ 0x6403] frame:0    pts:27027   pts_time:27.027\n\
            [Parsed_metadata_1 @ 0x6403] lavfi.scene_score=0.000000\n\
            [Parsed_metadata_1 @ 0x6403] frame:1    pts:27069   pts_time:27.069\n\
            [Parsed_metadata_1 @ 0x6403] lavfi.scene_score=0.285803\n\
            frame=  2 fps=0.0 q=-0.0 Lsize=N/A time=00:00:00.08\n";
        assert_eq!(
            parse_scores(log),
            vec![(27027, Some(0.0)), (27069, Some(0.285_803))]
        );
        // A long film: pts in a fine time base, no rounding of pts_time.
        let log = "[x] frame:0 pts:576122812 pts_time:10002.1\n[x] lavfi.scene_score=0.5\n";
        let p = parse_scores(log);
        assert_eq!(tb_secs(p[0].0, (1, 57600)), 576_122_812.0 / 57600.0);
        assert_eq!(ratio("24000/1001"), Some((24000, 1001)));
        let c = VideoClock {
            time_base: (1, 1000),
            fps: 24000.0 / 1001.0,
            start: 0.0,
        };
        assert_eq!(c.number(29.279), 702);
    }

    #[test]
    fn first_frame_of_a_scene_and_frames_off() {
        // Frames 200..280, a cut at frame 240 (10.010 s).
        let m = map(&film(200, 280, &[240], None), (8.3, 11.6));
        let cut = m.frames.iter().find(|f| f.score == Some(0.8)).unwrap().t;
        assert_eq!(cut, 10.01);
        let thr = DEFAULT_THRESHOLD;
        // 5 frames before the cut (the time falls in frame 235).
        let p = m.place(9.81, SCENE_REACH, thr);
        assert_eq!((p.on_start, p.start, p.frames_off), (false, Some(cut), 5));
        assert_eq!(
            placement_words(&p),
            "5 frames before the first frame of a scene"
        );
        // On the cut's frame, also a bit after its timestamp.
        assert!(m.place(cut, SCENE_REACH, thr).on_start);
        assert!(m.place(cut + 0.02, SCENE_REACH, thr).on_start);
        // The last frame of the old scene: one frame early.
        let p = m.place(cut - 0.001, SCENE_REACH, thr);
        assert_eq!((p.on_start, p.frames_off), (false, 1));
        assert_eq!(
            placement_words(&p),
            "1 frame before the first frame of a scene"
        );
        // Late.
        let p = m.place(10.2, SCENE_REACH, thr);
        assert_eq!(p.frames_off, -4);
        assert!(placement_words(&p).contains("after"));
        // A higher threshold: no start in reach.
        let p = m.place(9.81, SCENE_REACH, 0.9);
        assert_eq!((p.on_start, p.start), (false, None));
        assert_eq!(placement_words(&p), "mid-scene");
        // Snapping: the frame itself when it starts a scene, else nearest.
        assert_eq!(
            m.nearest_start(cut + 0.03, 2.0, thr).map(|i| m.frames[i].t),
            Some(cut)
        );
        assert_eq!(m.nearest_start(9.8, 0.1, thr), None);
        // The video's first frame is a start.
        let m = map(&film(0, 30, &[], Some(1.0)), (0.0, 1.2));
        assert!(m.place(0.0, SCENE_REACH, thr).on_start);
    }

    #[test]
    fn cache_merges_windows() {
        let mut m = map(&film(200, 280, &[240], None), (8.3, 11.6));
        // The first scanned frame has no score: the span starts after it.
        assert!(m.covers(8.4, 11.6));
        assert!(!m.covers(8.0, 9.0));
        assert_eq!(
            m.missing(&[(9.0, 11.0), (20.0, 24.0), (23.5, 26.0)]),
            vec![(20.0, 26.0)]
        );
        // An overlapping scan: no duplicate frames, the missing score filled.
        let n = m.frames.len();
        let more: Vec<SceneFrame> = film(150, 210, &[], None)
            .into_iter()
            .map(|(t, score)| SceneFrame { t, score })
            .collect();
        m.add(&more, (6.2, 8.8));
        assert_eq!(m.frames.len(), n + 50);
        assert_eq!(m.frames[50].score, Some(0.02));
        assert_eq!(m.spans.len(), 1);
        assert!(m.covers(6.3, 11.0));
        let j = serde_json::to_string(&m).unwrap();
        assert_eq!(serde_json::from_str::<SceneMap>(&j).unwrap(), m);
    }
}
