//! A mixer of any number of named lanes: decoded tracks (placed by a
//! shift) and fitted results (the edit list rendered from the dub and the
//! reference by `patch::OutputModel`), with mute / solo / gain per lane
//! and the listening modes of the editor:
//!
//! * **Normal:** the audible lanes mixed: the soloed ones if any, never a
//!   muted one.
//! * **Together:** lanes `a` + `b` at once with a balance (result + reference,
//!   the "broken piano" check).
//! * **A/B:** lane `a` or lane `b`, switched at the same moment.
//! * **Split:** the base folded to mono in the left ear, the dub folded to
//!   mono in the right: an offset is a flam between the ears.

use std::collections::HashMap;
use std::sync::Arc;

use edl::Edl;
use patch::{FilePcm, OutputModel, PcmSource};

use crate::MixSource;

/// Where a lane's sound comes from.
#[derive(Clone)]
pub enum LaneSrc {
    /// Lane second `t` plays stream second `t + shift`.
    Pcm { pcm: Arc<FilePcm>, shift: f64 },
    /// A fit's result.
    Result {
        edl: Arc<Edl>,
        dub: Arc<FilePcm>,
        reference: Arc<FilePcm>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LaneMix {
    pub mute: bool,
    pub solo: bool,
    /// Linear gain.
    pub gain: f32,
}

impl Default for LaneMix {
    fn default() -> Self {
        Self {
            mute: false,
            solo: false,
            gain: 1.0,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Mode {
    Normal,
    /// `a` + `b`; `balance` 0 = only `a`, 1 = only `b`, 0.5 = equal.
    Together {
        a: String,
        b: String,
        balance: f32,
    },
    /// `false` plays `a`, `true` plays `b`.
    Ab {
        a: String,
        b: String,
        b_on: bool,
    },
    /// `base` folded to mono on the left only, `dub` on the right only.
    Split {
        base: String,
        dub: String,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct MixSettings {
    pub lanes: HashMap<String, LaneMix>,
    pub mode: Mode,
    pub master: f32,
    /// Lanes the mix does not name are silent (the front end names every
    /// lane it knows; one loaded since then must not play unseen).
    pub only_listed: bool,
}

impl Default for MixSettings {
    fn default() -> Self {
        Self {
            lanes: HashMap::new(),
            mode: Mode::Normal,
            master: 1.0,
            only_listed: false,
        }
    }
}

impl MixSettings {
    /// The lanes heard now (of `ids`), with their gains.
    pub fn audible(&self, ids: &[String]) -> Vec<(String, f32)> {
        let unlisted = LaneMix {
            mute: self.only_listed,
            ..Default::default()
        };
        let m = |id: &str| self.lanes.get(id).copied().unwrap_or(unlisted);
        match &self.mode {
            Mode::Together { a, b, balance } => {
                let bal = balance.clamp(0.0, 1.0);
                vec![
                    (a.clone(), m(a).gain * (1.0 - bal).min(0.5) * 2.0),
                    (b.clone(), m(b).gain * bal.min(0.5) * 2.0),
                ]
            }
            Mode::Ab { a, b, b_on } => {
                let x = if *b_on { b } else { a };
                vec![(x.clone(), m(x).gain)]
            }
            Mode::Split { base, dub } => {
                vec![(base.clone(), m(base).gain), (dub.clone(), m(dub).gain)]
            }
            Mode::Normal => {
                let any_solo = ids.iter().any(|i| m(i).solo);
                // A muted lane is silent, soloed or not.
                ids.iter()
                    .filter(|i| !m(i).mute && (!any_solo || m(i).solo))
                    .map(|i| (i.clone(), m(i).gain))
                    .collect()
            }
        }
    }
}

/// The fixed master gain shared by every lane (−6 dB of headroom): never a
/// per-lane or per-layout normalisation, so a lane is as loud as its
/// material is in the render.
pub const MASTER_GAIN: f32 = 0.501_187_2;

/// The soft clip's knee: −1 dBFS.
const CLIP_KNEE: f32 = 0.891_250_9;

/// A tanh soft clip above −1 dBFS; the output never leaves ±1.0.
pub fn soft_clip(x: f32) -> f32 {
    let a = x.abs();
    if a <= CLIP_KNEE {
        x
    } else {
        let room = 1.0 - CLIP_KNEE;
        x.signum() * (CLIP_KNEE + room * ((a - CLIP_KNEE) / room).tanh())
    }
}

/// The stereo fold-down matrix for `ch` channels (ffmpeg order: 5.1 is
/// L R C LFE Ls Rs, 7.1 adds Lb Rb before the sides as ffmpeg's
/// FL FR FC LFE BL BR SL SR): the render's own (`patch::channels`, ITU-R
/// BS.775 Lo/Ro, un-normalised) where it has one, else the same rule —
/// L/R as they are, C and every surround at −3 dB to their side, LFE
/// dropped; mono on both sides.
fn fold_matrix(ch: usize) -> [Vec<f32>; 2] {
    if ch >= 2
        && let Ok(m) = patch::ChannelMap::new(ch, 2)
        && m.outputs() == 2
    {
        return [m.matrix[0].clone(), m.matrix[1].clone()];
    }
    let mut l = vec![0f32; ch];
    let mut r = vec![0f32; ch];
    const M3DB: f32 = std::f32::consts::FRAC_1_SQRT_2;
    match ch {
        0 => {}
        1 => {
            l[0] = 1.0;
            r[0] = 1.0;
        }
        _ => {
            l[0] = 1.0;
            r[1] = 1.0;
            if ch >= 3 {
                l[2] = M3DB;
                r[2] = M3DB;
            }
            // Index 3 is the LFE (dropped); surrounds pair up after it.
            for k in 4..ch {
                if (k - 4) % 2 == 0 {
                    l[k] = M3DB;
                } else {
                    r[k] = M3DB;
                }
            }
        }
    }
    [l, r]
}

/// Interleaved `ch`-channel frames → stereo with the render's fold-down: the
/// same material is as loud on a 5.1 lane as on a 2.0 lane that carries it
/// as a fill.
pub fn to_stereo(v: &[f32], ch: usize) -> Vec<f32> {
    let n = v.len() / ch.max(1);
    let mut out = vec![0f32; n * 2];
    if ch == 2 {
        out.copy_from_slice(&v[..n * 2]);
        return out;
    }
    let [ml, mr] = fold_matrix(ch);
    // `ch.max(1)`: with no channels the matrix is empty and every frame
    // folds to silence, as `n` above counts.
    for (o, x) in out
        .as_chunks_mut::<2>()
        .0
        .iter_mut()
        .zip(v.chunks_exact(ch.max(1)))
    {
        o[0] = ml.iter().zip(x).map(|(a, b)| a * b).sum();
        o[1] = mr.iter().zip(x).map(|(a, b)| a * b).sum();
    }
    out
}

/// The lanes plus the settings; cheap to clone (Arcs).
#[derive(Clone)]
pub struct LaneMixer {
    pub rate: u32,
    pub ids: Vec<String>,
    pub lanes: Arc<HashMap<String, LaneSrc>>,
    pub settings: MixSettings,
    pub end: Option<i64>,
}

impl LaneMixer {
    pub fn new(rate: u32, mut lanes: HashMap<String, LaneSrc>, end: Option<i64>) -> Self {
        // A fit on another grid (a 44.1 kHz same-fps dub: its edit list
        // counts the dub's own samples) over previews at the mixer's rate
        // is heard on the mixer's grid; `OutputModel` refuses mixed rates.
        for src in lanes.values_mut() {
            if let LaneSrc::Result {
                edl,
                dub,
                reference,
            } = src
                && edl.rate != rate
                && dub.rate() == rate
                && reference.rate() == rate
            {
                *edl = Arc::new(edl.at_rate(rate));
            }
        }
        let mut ids: Vec<String> = lanes.keys().cloned().collect();
        ids.sort();
        Self {
            rate,
            ids,
            lanes: Arc::new(lanes),
            settings: MixSettings::default(),
            end,
        }
    }

    pub fn with_settings(&self, s: MixSettings) -> Self {
        Self {
            settings: s,
            ..self.clone()
        }
    }

    /// One lane's frames `[pos, pos+n)` as stereo (silence for an unknown
    /// lane or a result whose rates do not match).
    pub fn lane(&self, id: &str, pos: i64, n: usize) -> Vec<f32> {
        match self.lanes.get(id) {
            Some(LaneSrc::Pcm { pcm, shift }) => {
                let r = pcm.rate() as f64;
                let s = ((pos as f64 / self.rate as f64 + shift) * r).round() as i64;
                to_stereo(&pcm.read(s, n), pcm.channels())
            }
            Some(LaneSrc::Result {
                edl,
                dub,
                reference,
            }) => match OutputModel::new(edl, &**dub, &**reference) {
                Ok(m) => to_stereo(&m.render(pos, n), m.channels()),
                Err(_) => vec![0.0; n * 2],
            },
            None => vec![0.0; n * 2],
        }
    }
}

impl LaneMixer {
    /// Split: `base` folded to mono ((L+R)/2 after the render's
    /// fold-down) on the left only, `dub` likewise on the right only, each
    /// at its lane gain (before the master).
    fn split_into(&self, out: &mut [f32], base: &str, dub: &str, pos: i64, n: usize) {
        let gains = self.settings.audible(&self.ids);
        for (side, id) in [(0usize, base), (1, dub)] {
            let g = gains.iter().find(|(i, _)| i == id).map_or(0.0, |(_, g)| *g);
            if g == 0.0 {
                continue;
            }
            let v = self.lane(id, pos, n);
            let frames = v.as_chunks::<2>().0;
            for (o, &[l, r]) in out.as_chunks_mut::<2>().0.iter_mut().zip(frames) {
                o[side] = g * 0.5 * (l + r);
            }
        }
    }
}

impl MixSource for LaneMixer {
    fn rate(&self) -> u32 {
        self.rate
    }

    fn end(&self) -> Option<i64> {
        self.end
    }

    /// The mix at the shared −6 dB master, soft-clipped above −1 dBFS.
    fn mix(&self, pos: i64, n: usize) -> Vec<f32> {
        let mut out = vec![0f32; n * 2];
        if let Mode::Split { base, dub } = &self.settings.mode {
            self.split_into(&mut out, base, dub, pos, n);
        } else {
            for (id, g) in self.settings.audible(&self.ids) {
                if g == 0.0 {
                    continue;
                }
                for (o, x) in out.iter_mut().zip(self.lane(&id, pos, n)) {
                    *o += g * x;
                }
            }
        }
        let m = self.settings.master * MASTER_GAIN;
        for o in &mut out {
            *o = soft_clip(*o * m);
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids() -> Vec<String> {
        ["ref:a", "res:b", "src:b"].map(String::from).to_vec()
    }

    #[test]
    fn solo_mute_together_ab() {
        let mut s = MixSettings::default();
        assert_eq!(s.audible(&ids()).len(), 3);
        s.lanes.insert(
            "ref:a".into(),
            LaneMix {
                mute: true,
                ..Default::default()
            },
        );
        assert_eq!(s.audible(&ids()).len(), 2);
        s.lanes.insert(
            "res:b".into(),
            LaneMix {
                solo: true,
                ..Default::default()
            },
        );
        assert_eq!(s.audible(&ids()), vec![("res:b".to_string(), 1.0)]);
        s.mode = Mode::Together {
            a: "res:b".into(),
            b: "ref:a".into(),
            balance: 0.5,
        };
        let a = s.audible(&ids());
        assert_eq!(
            a.iter().map(|x| x.0.as_str()).collect::<Vec<_>>(),
            ["res:b", "ref:a"]
        );
        assert!(a.iter().all(|x| x.1 == 1.0), "equal balance, mute ignored");
        s.mode = Mode::Ab {
            a: "res:b".into(),
            b: "src:b".into(),
            b_on: true,
        };
        assert_eq!(s.audible(&ids())[0].0, "src:b");
    }

    /// A tone of `secs` seconds at `rate` (stereo) as a PCM file.
    fn tone(dir: &std::path::Path, name: &str, rate: u32, secs: f64, amp: f32) -> Arc<FilePcm> {
        let p = dir.join(name);
        let mut w = pcm::Rf64Writer::create(&p, 2, rate, None).unwrap();
        let n = (secs * rate as f64) as usize;
        let v: Vec<f32> = (0..n)
            .flat_map(|i| {
                let x = amp * (i as f32 * 440.0 * std::f32::consts::TAU / rate as f32).sin();
                [x, x]
            })
            .collect();
        w.write(&v).unwrap();
        w.finish().unwrap();
        Arc::new(FilePcm::new(pcm::PcmFile::open(&p).unwrap(), 0))
    }

    fn rms(v: &[f32]) -> f32 {
        (v.iter().map(|x| x * x).sum::<f32>() / v.len().max(1) as f32).sqrt()
    }

    /// The edit list of a fit: dub for 1 s, silence for 1 s, the
    /// reference for 1 s (as the editor gets it: 48 kHz previews).
    fn result_lane(dir: &std::path::Path, rate: u32) -> LaneSrc {
        let mut e = Edl::new(rate, 1024, 2);
        let r = rate as i64;
        e.items.push_back(edl::EdlItem::Dub {
            out_start: 0,
            dub_start: 0,
            len: r,
            speed: None,
        });
        e.items.push_back(edl::EdlItem::Silence {
            out_start: r,
            len: r,
        });
        e.items.push_back(edl::EdlItem::Fill {
            out_start: 2 * r,
            ref_start: 2 * r,
            len: r,
            gain: edl::Gains::unity(2),
            xfade_in_ms: 0.0,
            xfade_out_ms: 0.0,
        });
        LaneSrc::Result {
            edl: Arc::new(e),
            dub: tone(dir, "dub.rf64", 48_000, 3.0, 0.5),
            reference: tone(dir, "ref.rf64", 48_000, 3.0, 0.25),
        }
    }

    /// A 44.1 kHz same-fps fit (its edit list on the dub's own grid) plays
    /// over the 48 kHz previews: dub, then silence, then the reference,
    /// each at its own second, as a 48 kHz fit does.
    #[test]
    fn result_of_a_44k1_fit_is_heard() {
        let tmp = tempfile::tempdir().unwrap();
        for rate in [48_000, 44_100] {
            let lanes = HashMap::from([("res:1:1".to_string(), result_lane(tmp.path(), rate))]);
            let m = LaneMixer::new(48_000, lanes, None);
            let at = |s: f64| rms(&m.mix((s * 48_000.0) as i64, 4800));
            assert!(at(0.4) > 0.15, "{rate} Hz: the dub plays ({})", at(0.4));
            assert!(at(1.4) < 1e-4, "{rate} Hz: the silence is silent");
            assert!(
                (at(2.4) - 0.177 * MASTER_GAIN).abs() < 0.01,
                "{rate} Hz: the reference plays ({})",
                at(2.4)
            );
        }
    }

    /// A muted lane is silent even when soloed; with `only_listed` a lane
    /// the mix does not name is silent.
    #[test]
    fn mute_wins_and_unlisted_lanes_stay_quiet() {
        let mut s = MixSettings::default();
        s.lanes.insert(
            "res:b".into(),
            LaneMix {
                mute: true,
                solo: true,
                gain: 1.0,
            },
        );
        assert!(s.audible(&ids()).is_empty(), "muted and soloed: silent");
        s.lanes.clear();
        s.lanes.insert(
            "ref:a".into(),
            LaneMix {
                mute: true,
                ..Default::default()
            },
        );
        assert_eq!(s.audible(&ids()).len(), 2, "unlisted lanes play");
        s.only_listed = true;
        assert!(s.audible(&ids()).is_empty(), "only the lanes named play");
    }

    #[test]
    fn downmix() {
        assert_eq!(to_stereo(&[0.5], 1), vec![0.5, 0.5]);
        let v = to_stereo(&[1.0, 0.0, 0.0, 9.0, 0.0, 0.0], 6);
        assert!(v[0] == 1.0 && v[1] == 0.0, "LFE dropped, L unscaled");
        // 7.1: back and side surrounds both to their side at −3 dB.
        let v = to_stereo(&[0.0, 0.0, 0.0, 9.0, 1.0, 0.0, 0.0, 1.0], 8);
        assert!(
            (v[0] - std::f32::consts::FRAC_1_SQRT_2).abs() < 1e-3
                && (v[1] - std::f32::consts::FRAC_1_SQRT_2).abs() < 1e-3
        );
    }

    /// Deterministic noise in [-amp, amp].
    fn noise(n: usize, seed: u32, amp: f32) -> Vec<f32> {
        let mut x = seed.wrapping_mul(2_654_435_761).max(1);
        (0..n)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 17;
                x ^= x << 5;
                amp * ((x as f32 / u32::MAX as f32) * 2.0 - 1.0)
            })
            .collect()
    }

    fn db(x: f32) -> f32 {
        20.0 * x.log10()
    }

    /// 5.1 noise folded by playback is as loud as the render's
    /// Lo/Ro of the same frames (a fill in a 2.0 dub), within 0.1 dB, per
    /// side; a 7.1 lane with the same front and surrounds matches too.
    #[test]
    fn fold_down_matches_the_render() {
        let v = noise(48_000 * 6, 7, 0.3);
        let ours = to_stereo(&v, 6);
        let render = patch::ChannelMap::new(6, 2).unwrap().apply(&v);
        for side in 0..2 {
            let a: Vec<f32> = ours.iter().skip(side).step_by(2).copied().collect();
            let b: Vec<f32> = render.iter().skip(side).step_by(2).copied().collect();
            let d = db(rms(&a)) - db(rms(&b));
            assert!(d.abs() < 0.1, "side {side}: {d:+.3} dB");
        }
        // The same material on a 2.0 lane plays at the render's level.
        let two = to_stereo(&render, 2);
        assert!((db(rms(&two)) - db(rms(&ours))).abs() < 0.1);
    }

    /// One fixed −6 dB master for every lane and a soft clip:
    /// full-scale 5.1 (all channels at ±1, folding to ±2.4) never leaves
    /// ±1.0; a quiet lane passes at exactly −6 dB.
    #[test]
    fn master_headroom_and_soft_clip() {
        let tmp = tempfile::tempdir().unwrap();
        let rate = 48_000u32;
        let mk = |name: &str, ch: u16, v: &[f32]| {
            let p = tmp.path().join(name);
            let mut w = pcm::Rf64Writer::create(&p, ch, rate, None).unwrap();
            w.write(v).unwrap();
            w.finish().unwrap();
            Arc::new(FilePcm::new(pcm::PcmFile::open(&p).unwrap(), 0))
        };
        let n = 4800;
        let full: Vec<f32> = (0..n)
            .flat_map(|i| {
                let s = if (i / 24) % 2 == 0 { 1.0 } else { -1.0 };
                [s; 6]
            })
            .collect();
        let quiet: Vec<f32> = noise(n * 2, 3, 0.1);
        let lanes = HashMap::from([
            (
                "ref:0:1".to_string(),
                LaneSrc::Pcm {
                    pcm: mk("full.rf64", 6, &full),
                    shift: 0.0,
                },
            ),
            (
                "src:1:1".to_string(),
                LaneSrc::Pcm {
                    pcm: mk("quiet.rf64", 2, &quiet),
                    shift: 0.0,
                },
            ),
        ]);
        let m = LaneMixer::new(rate, lanes, None);
        let mut s = MixSettings::default();
        s.lanes.insert(
            "src:1:1".into(),
            LaneMix {
                mute: true,
                ..Default::default()
            },
        );
        let out = m.with_settings(s.clone()).mix(0, n);
        let peak = out.iter().fold(0f32, |a, x| a.max(x.abs()));
        assert!(peak <= 1.0, "peak {peak}");
        assert!(peak > 0.95, "loud material still loud: {peak}");
        s.lanes.insert(
            "ref:0:1".into(),
            LaneMix {
                mute: true,
                ..Default::default()
            },
        );
        s.lanes.insert("src:1:1".into(), LaneMix::default());
        let out = m.with_settings(s).mix(0, n);
        assert!((db(rms(&out)) - db(rms(&quiet)) + 6.0).abs() < 0.01);
    }

    /// Split puts the base (folded, then (L+R)/2) on the left only
    /// and the dub likewise on the right only, sample exact (at levels
    /// below the soft clip's knee).
    #[test]
    fn split_puts_the_base_left_and_the_dub_right() {
        let tmp = tempfile::tempdir().unwrap();
        let rate = 48_000u32;
        let n = 9600;
        let base = noise(n * 6, 11, 0.2);
        let dub = noise(n * 2, 12, 0.3);
        let mk = |name: &str, ch: u16, v: &[f32]| {
            let p = tmp.path().join(name);
            let mut w = pcm::Rf64Writer::create(&p, ch, rate, None).unwrap();
            w.write(v).unwrap();
            w.finish().unwrap();
            Arc::new(FilePcm::new(pcm::PcmFile::open(&p).unwrap(), 0))
        };
        let lanes = HashMap::from([
            (
                "ref:0:1".to_string(),
                LaneSrc::Pcm {
                    pcm: mk("base.rf64", 6, &base),
                    shift: 0.0,
                },
            ),
            (
                "src:1:1".to_string(),
                LaneSrc::Pcm {
                    pcm: mk("dub.rf64", 2, &dub),
                    shift: 0.0,
                },
            ),
        ]);
        let m = LaneMixer::new(rate, lanes, None).with_settings(MixSettings {
            mode: Mode::Split {
                base: "ref:0:1".into(),
                dub: "src:1:1".into(),
            },
            ..Default::default()
        });
        let out = m.mix(0, n);
        let fb = to_stereo(&base, 6);
        for f in 0..n {
            let l = MASTER_GAIN * 0.5 * (fb[f * 2] + fb[f * 2 + 1]);
            let r = MASTER_GAIN * 0.5 * (dub[f * 2] + dub[f * 2 + 1]);
            assert!((out[f * 2] - l).abs() < 1e-6, "left at {f}");
            assert!((out[f * 2 + 1] - r).abs() < 1e-6, "right at {f}");
        }
    }
}
