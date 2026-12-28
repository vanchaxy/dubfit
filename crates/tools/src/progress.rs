//! Progress-line parsers for the tools we drive. Feed them the lines from
//! [`crate::ToolCommand::run_with`].

/// ffmpeg `-progress pipe:1` output: `out_time_us=12345678` (also
/// `out_time_ms`, which ffmpeg fills with microseconds too, and
/// `out_time=00:00:12.345678`). Also parses `time=HH:MM:SS.xx` from the
/// classic stats line. Returns seconds of output written.
pub fn ffmpeg_out_time(line: &str) -> Option<f64> {
    let line = line.trim();
    for key in ["out_time_us=", "out_time_ms="] {
        if let Some(v) = line.strip_prefix(key) {
            return v
                .trim()
                .parse::<i64>()
                .ok()
                .filter(|&us| us >= 0)
                .map(|us| us as f64 / 1e6);
        }
    }
    if let Some(v) = line.strip_prefix("out_time=") {
        return parse_hms(v.trim());
    }
    let i = line.find("time=")?;
    let rest = &line[i + 5..];
    let end = rest.find(' ').unwrap_or(rest.len());
    parse_hms(&rest[..end])
}

/// `HH:MM:SS.frac` (hours may be negative-free only).
pub fn parse_hms(s: &str) -> Option<f64> {
    let mut it = s.split(':');
    let h: f64 = it.next()?.parse().ok()?;
    let m: f64 = it.next()?.parse().ok()?;
    let sec: f64 = it.next()?.parse().ok()?;
    if it.next().is_some() || h < 0.0 {
        return None;
    }
    Some(h * 3600.0 + m * 60.0 + sec)
}

/// The last `NN%` in a line, as a fraction: mkvtoolnix `Progress: 45%`,
/// eac3to `process: 44%` / `analyze: 44%`, deew, DEE (`[====>  ] 51 %`) and qaac percentages.
pub fn percent(line: &str) -> Option<f64> {
    let b = line.as_bytes();
    let mut pos = line.rfind('%')?;
    // DEE writes `51 %`.
    while pos > 0 && b[pos - 1] == b' ' {
        pos -= 1;
    }
    let mut start = pos;
    while start > 0 && (b[start - 1].is_ascii_digit() || b[start - 1] == b'.') {
        start -= 1;
    }
    let v: f64 = line[start..pos].parse().ok()?;
    (0.0..=100.0).contains(&v).then_some(v / 100.0)
}

/// A tool's own progress inside a job step: a fraction, or done of total in
/// `unit`, and the rate (units per second of wall time).
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ToolProgress {
    pub tool: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fraction: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub done: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unit: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rate: Option<f64>,
}

/// faster-whisper-xxl's `--print_progress` line (tqdm):
/// `48% | 29/60 | 00:03<<00:03 | 8.63 audio seconds/s` → (done, total
/// audio seconds, rate). The last such part of a line counts.
pub fn whisper_line(line: &str) -> Option<(f64, f64, Option<f64>)> {
    let parts: Vec<&str> = line.split('|').map(str::trim).collect();
    let mut found = None;
    for (i, p) in parts.iter().enumerate() {
        if let Some((a, b)) = p.split_once('/')
            && let (Ok(d), Ok(t)) = (a.trim().parse::<f64>(), b.trim().parse::<f64>())
            && t > 0.0
            && i > 0
            && parts[i - 1].ends_with('%')
        {
            let rate = parts.get(i + 2).and_then(|r| {
                let r = r.trim();
                let n: String = r
                    .chars()
                    .take_while(|c| c.is_ascii_digit() || *c == '.')
                    .collect();
                r.contains("seconds/s").then(|| n.parse().ok()).flatten()
            });
            found = Some((d, t, rate));
        }
    }
    found
}

/// ffmpeg's `speed=10.5x` (realtime factor).
fn ffmpeg_speed(line: &str) -> Option<f64> {
    let i = line.find("speed=")?;
    let r = line[i + 6..].trim_start();
    let n: String = r
        .chars()
        .take_while(|c| c.is_ascii_digit() || *c == '.')
        .collect();
    n.parse().ok()
}

/// The progress in one output line of `tool` (the program's file stem):
/// whisper, ffmpeg (seconds written and its speed), mkvmerge and
/// mkvextract (`Progress: N%`), qaac, deew / DEE and eac3to (percent).
pub fn tool_line(tool: &str, line: &str) -> Option<ToolProgress> {
    let t = tool.to_ascii_lowercase();
    let mk = |name: &str| ToolProgress {
        tool: name.into(),
        ..Default::default()
    };
    if t.contains("whisper") {
        let (d, total, rate) = whisper_line(line)?;
        return Some(ToolProgress {
            done: Some(d),
            total: Some(total),
            fraction: Some((d / total).clamp(0.0, 1.0)),
            unit: Some("s".into()),
            rate,
            ..mk("whisper")
        });
    }
    if t == "ffmpeg" {
        let d = ffmpeg_out_time(line)?;
        return Some(ToolProgress {
            done: Some(d),
            unit: Some("s".into()),
            rate: ffmpeg_speed(line),
            ..mk("ffmpeg")
        });
    }
    let name = if t.starts_with("mkv") {
        if !line.trim_start().starts_with("Progress:") {
            return None;
        }
        "mkvmerge"
    } else if t.starts_with("qaac") {
        "qaac"
    } else if t == "deew" || t.starts_with("dee") {
        "DEE"
    } else if t == "eac3to" {
        let l = line.trim_start();
        if !(l.starts_with("process:") || l.starts_with("analyze:")) {
            return None;
        }
        "eac3to"
    } else {
        return None;
    };
    Some(ToolProgress {
        fraction: Some(percent(line)?),
        ..mk(name)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ffmpeg_lines() {
        assert_eq!(ffmpeg_out_time("out_time_us=1500000"), Some(1.5));
        assert_eq!(ffmpeg_out_time("out_time_ms=2500000"), Some(2.5));
        assert_eq!(ffmpeg_out_time("out_time_us=N/A"), None);
        assert_eq!(ffmpeg_out_time("out_time=00:01:02.500000"), Some(62.5));
        assert_eq!(
            ffmpeg_out_time("size=  1024kB time=01:00:00.25 bitrate= 1.0kbits/s speed=10x"),
            Some(3600.25)
        );
        assert_eq!(ffmpeg_out_time("progress=continue"), None);
    }

    #[test]
    fn percent_lines() {
        assert_eq!(percent("Progress: 45%"), Some(0.45));
        assert_eq!(percent("process: 100%"), Some(1.0));
        assert_eq!(percent("analyze: 7.5%"), Some(0.075));
        assert_eq!(percent("no percent here"), None);
        assert_eq!(percent("%"), None);
        assert_eq!(percent("[====================>      ] 51 %"), Some(0.51));
        assert_eq!(percent("  %"), None);
    }

    /// Whisper's tqdm parts, the other tools' lines.
    #[test]
    fn whisper_lines() {
        assert_eq!(
            whisper_line(" 48% | 29/60 | 00:03<<00:03 |  8.63 audio seconds/s"),
            Some((29.0, 60.0, Some(8.63)))
        );
        assert_eq!(
            whisper_line("100% | 1453/1453 | 05:16<<00:00 |  4.58 audio seconds/s"),
            Some((1453.0, 1453.0, Some(4.58)))
        );
        assert_eq!(
            whisper_line("Transcription speed: 4.58 audio seconds/s"),
            None
        );
        assert_eq!(whisper_line("a | 1/2 | b"), None);
    }

    #[test]
    fn tool_lines() {
        let w = tool_line(
            "faster-whisper-xxl",
            " 48% | 29/60 | 00:03<<00:03 |  8.63 audio seconds/s",
        )
        .unwrap();
        assert_eq!(
            (w.tool.as_str(), w.done, w.total, w.rate),
            ("whisper", Some(29.0), Some(60.0), Some(8.63))
        );
        let f = tool_line(
            "ffmpeg",
            "size=  1024kB time=00:01:00.00 bitrate= 1.0kbits/s speed=12.5x",
        )
        .unwrap();
        assert_eq!((f.done, f.rate), (Some(60.0), Some(12.5)));
        assert_eq!(
            tool_line("mkvmerge", "Progress: 45%").unwrap().fraction,
            Some(0.45)
        );
        assert_eq!(tool_line("mkvmerge", "Warning: 45% of something"), None);
        assert_eq!(
            tool_line("qaac64", "[45.2%] 0:10/0:22").unwrap().fraction,
            Some(0.452)
        );
        assert_eq!(tool_line("deew", "[=====>    ] 51 %").unwrap().tool, "DEE");
        assert_eq!(
            tool_line("eac3to", "process: 44%").unwrap().fraction,
            Some(0.44)
        );
        assert_eq!(tool_line("sox", "50%"), None);
    }
}
