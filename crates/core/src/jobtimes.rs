//! How long each kind of job takes on this computer: the app keeps the last
//! runs of every kind (seconds, the stages it went through, the rate its
//! tools reported) in `job-times.json` in its data folder, for "usually ~6
//! min", "x of ~y" and "slow" before and while a job runs.

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// Runs kept per kind.
pub const KEPT: usize = 20;

/// One finished run.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Run {
    pub secs: f64,
    pub stages: usize,
    /// Tool → the last rate it reported (e.g. whisper's audio s/s).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub rates: BTreeMap<String, f64>,
    pub ts: i64,
}

/// What the UI reads per kind.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct KindTimes {
    pub median_secs: f64,
    pub runs: usize,
    pub stages: Option<usize>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub rates: BTreeMap<String, f64>,
}

fn median(mut v: Vec<f64>) -> Option<f64> {
    if v.is_empty() {
        return None;
    }
    v.sort_by(f64::total_cmp);
    let m = v.len() / 2;
    Some(if v.len() % 2 == 1 {
        v[m]
    } else {
        (v[m - 1] + v[m]) / 2.0
    })
}

/// Medians per kind.
pub fn summarize(all: &BTreeMap<String, Vec<Run>>) -> BTreeMap<String, KindTimes> {
    all.iter()
        .filter(|(_, r)| !r.is_empty())
        .map(|(k, runs)| {
            let mut tools: BTreeMap<String, Vec<f64>> = BTreeMap::new();
            for r in runs {
                for (t, v) in &r.rates {
                    tools.entry(t.clone()).or_default().push(*v);
                }
            }
            (
                k.clone(),
                KindTimes {
                    median_secs: median(runs.iter().map(|r| r.secs).collect()).unwrap_or(0.0),
                    runs: runs.len(),
                    stages: median(runs.iter().map(|r| r.stages as f64).collect())
                        .map(|x| x.round() as usize),
                    rates: tools
                        .into_iter()
                        .filter_map(|(t, v)| Some((t, median(v)?)))
                        .collect(),
                },
            )
        })
        .collect()
}

/// Adds a run of `kind`, keeping the last [`KEPT`].
pub fn add(all: &mut BTreeMap<String, Vec<Run>>, kind: &str, run: Run) {
    let v = all.entry(kind.to_string()).or_default();
    v.push(run);
    let n = v.len();
    if n > KEPT {
        v.drain(..n - KEPT);
    }
}

fn path() -> Option<PathBuf> {
    applog::data_dir().map(|d| d.join("job-times.json"))
}

/// The stored history (empty when there is none or it can't be read).
pub fn load() -> BTreeMap<String, Vec<Run>> {
    path()
        .and_then(|p| std::fs::read(p).ok())
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

/// Records a finished run of `kind` (best effort).
pub fn record(kind: &str, run: Run) {
    let Some(p) = path() else { return };
    let mut all = load();
    add(&mut all, kind, run);
    if let Some(d) = p.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    let tmp = p.with_extension("json.partial");
    if let Ok(b) = serde_json::to_vec(&all)
        && std::fs::write(&tmp, b).is_ok()
    {
        let _ = std::fs::rename(&tmp, &p);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(secs: f64, stages: usize, rate: Option<f64>) -> Run {
        Run {
            secs,
            stages,
            rates: rate
                .map(|r| [("whisper".to_string(), r)].into())
                .unwrap_or_default(),
            ts: 0,
        }
    }

    #[test]
    fn medians_and_the_last_twenty() {
        let mut all = BTreeMap::new();
        for (i, s) in [300.0, 360.0, 420.0, 9000.0].into_iter().enumerate() {
            add(&mut all, "analyze", run(s, 6 + i % 2, Some(4.0 + i as f64)));
        }
        let k = &summarize(&all)["analyze"];
        assert_eq!(k.median_secs, 390.0);
        assert_eq!(k.runs, 4);
        assert_eq!(k.stages, Some(7));
        assert_eq!(k.rates["whisper"], 5.5);
        for _ in 0..30 {
            add(&mut all, "render", run(10.0, 3, None));
        }
        assert_eq!(all["render"].len(), KEPT);
        let back: BTreeMap<String, Vec<Run>> =
            serde_json::from_str(&serde_json::to_string(&all).unwrap()).unwrap();
        assert_eq!(back, all);
    }
}
