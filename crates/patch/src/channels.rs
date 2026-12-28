//! Channel matching of the reference to the dub's layout. Channel order is
//! ffmpeg's (5.1: L R C LFE Ls Rs).

use serde::{Deserialize, Serialize};

use crate::error::PatchError;

const M3DB: f32 = std::f32::consts::FRAC_1_SQRT_2;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChannelMap {
    /// `matrix[out][in]`.
    pub matrix: Vec<Vec<f32>>,
    pub description: String,
    pub warning: Option<String>,
}

impl ChannelMap {
    pub fn inputs(&self) -> usize {
        self.matrix.first().map_or(0, Vec::len)
    }

    pub fn outputs(&self) -> usize {
        self.matrix.len()
    }

    /// The mapping for `ref_ch` → `dub_ch` channels.
    pub fn new(ref_ch: usize, dub_ch: usize) -> Result<Self, PatchError> {
        let zero = |o: usize, i: usize| vec![vec![0f32; i]; o];
        Ok(match (ref_ch, dub_ch) {
            (a, b) if a == b => {
                let mut m = zero(b, a);
                for (k, row) in m.iter_mut().enumerate() {
                    row[k] = 1.0;
                }
                Self {
                    matrix: m,
                    description: "identity".into(),
                    warning: None,
                }
            }
            (6, 2) => {
                // ITU-R BS.775 Lo/Ro: C and surrounds at −3 dB, LFE dropped.
                let mut m = zero(2, 6);
                m[0][0] = 1.0;
                m[0][2] = M3DB;
                m[0][4] = M3DB;
                m[1][1] = 1.0;
                m[1][2] = M3DB;
                m[1][5] = M3DB;
                Self {
                    matrix: m,
                    description: "5.1 → 2.0 Lo/Ro (BS.775, LFE dropped)".into(),
                    warning: None,
                }
            }
            (a, 1) => Self {
                matrix: vec![vec![1.0 / a as f32; a]],
                description: format!("{a} → mono average"),
                warning: None,
            },
            (2, b) if b > 2 => {
                let mut m = zero(b, 2);
                m[0][0] = 1.0;
                m[1][1] = 1.0;
                Self {
                    matrix: m,
                    description: format!("2.0 → {b} ch: L/R only"),
                    warning: Some(
                        "no upmixing: the fill goes to L/R only, other channels are silent".into(),
                    ),
                }
            }
            (a, b) => {
                return Err(PatchError::Channels(format!(
                    "no channel mapping from {a} to {b} channels"
                )));
            }
        })
    }

    /// Any → dual mono: L+R sum at −6 dB on both channels (TV dual-mono
    /// dubs).
    pub fn dual_mono(ref_ch: usize) -> Self {
        let mut row = vec![0f32; ref_ch];
        row[0] = 0.5;
        if ref_ch > 1 {
            row[1] = 0.5;
        }
        Self {
            matrix: vec![row.clone(), row],
            description: "dual mono (L+R −6 dB)".into(),
            warning: None,
        }
    }

    /// Applies the matrix to interleaved input.
    pub fn apply(&self, input: &[f32]) -> Vec<f32> {
        let (ni, no) = (self.inputs(), self.outputs());
        let frames = input.len() / ni.max(1);
        let mut out = vec![0f32; frames * no];
        for f in 0..frames {
            let x = &input[f * ni..(f + 1) * ni];
            for (o, row) in self.matrix.iter().enumerate() {
                out[f * no + o] = row.iter().zip(x).map(|(a, b)| a * b).sum();
            }
        }
        out
    }
}
