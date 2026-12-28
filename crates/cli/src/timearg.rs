//! Times and offsets typed on the command line.

/// Seconds from `12.5`, `1:02.3` or `0:10:09.195`.
pub fn parse_time(s: &str) -> Result<f64, String> {
    let t = s.trim();
    let bad = || format!("'{s}' is not a time: use seconds (12.5) or h:mm:ss.mmm (0:10:09.195)");
    let parts: Vec<&str> = t.split(':').collect();
    if parts.is_empty() || parts.len() > 3 || t.starts_with('-') {
        return Err(bad());
    }
    let mut v = 0.0;
    for (i, p) in parts.iter().enumerate() {
        let x: f64 = p.parse().map_err(|_| bad())?;
        if !x.is_finite() || x < 0.0 || (i > 0 && x >= 60.0) {
            return Err(bad());
        }
        v = v * 60.0 + x;
    }
    Ok(v)
}

/// An offset, file − base seconds (positive: the dub is late), from
/// `late 3.43`, `early 0.2`, `+3.43`, `-0.2` or `3.43`.
pub fn parse_offset(s: &str) -> Result<f64, String> {
    let t = s.trim().to_lowercase();
    let bad = || {
        format!(
            "'{s}' is not an offset: use \"late 3.43\", \"early 0.2\" or a signed number of seconds"
        )
    };
    let (sign, rest) = if let Some(r) = t.strip_prefix("late") {
        (1.0, r)
    } else if let Some(r) = t.strip_prefix("early") {
        (-1.0, r)
    } else {
        (1.0, t.as_str())
    };
    let rest = rest.trim().trim_end_matches('s').trim();
    let x: f64 = rest.parse().map_err(|_| bad())?;
    if !x.is_finite() || (sign < 0.0 && x < 0.0) {
        return Err(bad());
    }
    Ok(sign * x)
}
