//! PGS (`.sup`) PTS/DTS rewrite per epoch (the Squash `syncsups`
//! approach).
//!
//! A `.sup` is a sequence of segments `"PG" PTS DTS type size data` (90 kHz
//! clocks). Display sets end with an END segment and start with a PCS whose
//! `composition_state` 0x80 opens a new **epoch** (object/palette memory).
//! The epoch structure is kept: every display set of an epoch is mapped
//! through the same piece of the time map (the one covering most of the
//! epoch), so a same-fps shift moves the whole epoch by one delta, and a
//! retime scales its PTS by the ratio. `PTS − DTS` (the decode lead) is
//! kept. Epochs entirely inside a cut are dropped.

use crate::ShiftReport;
use crate::error::SubsError;
use crate::map::TimeMap;

pub const SEG_PDS: u8 = 0x14;
pub const SEG_ODS: u8 = 0x15;
pub const SEG_PCS: u8 = 0x16;
pub const SEG_WDS: u8 = 0x17;
pub const SEG_END: u8 = 0x80;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Segment {
    pub pts: u32,
    pub dts: u32,
    pub kind: u8,
    pub data: Vec<u8>,
}

impl Segment {
    pub fn write(&self, out: &mut Vec<u8>) {
        out.extend_from_slice(b"PG");
        out.extend_from_slice(&self.pts.to_be_bytes());
        out.extend_from_slice(&self.dts.to_be_bytes());
        out.push(self.kind);
        out.extend_from_slice(&(self.data.len() as u16).to_be_bytes());
        out.extend_from_slice(&self.data);
    }

    /// PCS `composition_state` (0x80 epoch start, 0x40 acquisition point).
    pub fn composition_state(&self) -> Option<u8> {
        (self.kind == SEG_PCS)
            .then(|| self.data.get(7).copied())
            .flatten()
    }

    /// Number of composition objects in a PCS (0 = clears the screen).
    pub fn pcs_objects(&self) -> Option<u8> {
        (self.kind == SEG_PCS)
            .then(|| self.data.get(10).copied())
            .flatten()
    }
}

pub fn parse(bytes: &[u8]) -> Result<Vec<Segment>, SubsError> {
    let mut v = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if bytes.len() - i < 13 || &bytes[i..i + 2] != b"PG" {
            return Err(SubsError::Format(format!(
                "PGS: bad segment header at byte {i}"
            )));
        }
        let pts = u32::from_be_bytes(bytes[i + 2..i + 6].try_into().expect("4"));
        let dts = u32::from_be_bytes(bytes[i + 6..i + 10].try_into().expect("4"));
        let kind = bytes[i + 10];
        let size = u16::from_be_bytes([bytes[i + 11], bytes[i + 12]]) as usize;
        let end = i + 13 + size;
        if end > bytes.len() {
            return Err(SubsError::Format(format!(
                "PGS: truncated segment at byte {i}"
            )));
        }
        v.push(Segment {
            pts,
            dts,
            kind,
            data: bytes[i + 13..end].to_vec(),
        });
        i = end;
    }
    Ok(v)
}

/// Display sets (PCS … END) grouped into epochs.
pub fn epochs(segs: &[Segment]) -> Vec<Vec<Vec<Segment>>> {
    let mut eps: Vec<Vec<Vec<Segment>>> = Vec::new();
    let mut ds: Vec<Segment> = Vec::new();
    for s in segs {
        ds.push(s.clone());
        if s.kind == SEG_END {
            let new_epoch = ds.first().and_then(Segment::composition_state) == Some(0x80);
            if new_epoch || eps.is_empty() {
                eps.push(Vec::new());
            }
            eps.last_mut().expect("epoch").push(std::mem::take(&mut ds));
        }
    }
    if !ds.is_empty() {
        if eps.is_empty() {
            eps.push(Vec::new());
        }
        eps.last_mut().expect("epoch").push(ds);
    }
    eps
}

const CLOCK: f64 = 90_000.0;

pub fn shift_pgs(bytes: &[u8], map: &TimeMap) -> Result<(Vec<u8>, ShiftReport), SubsError> {
    let segs = parse(bytes)?;
    let mut rep = ShiftReport::new("pgs");
    let mut out = Vec::with_capacity(bytes.len());
    for ep in epochs(&segs) {
        let n_ds = ep.len();
        rep.events_in += n_ds;
        let first = ep
            .first()
            .and_then(|d| d.first())
            .map(|s| s.pts as f64 / CLOCK);
        let last = ep
            .last()
            .and_then(|d| d.first())
            .map(|s| s.pts as f64 / CLOCK);
        let (Some(a), Some(b)) = (first, last) else {
            continue;
        };
        let Some(piece) = map.best_piece(a, b.max(a)) else {
            rep.dropped += n_ds;
            continue;
        };
        let mut mapped = Vec::new();
        let mut ok = true;
        for ds in &ep {
            let mut v = Vec::new();
            for s in ds {
                let t = s.pts as f64 / CLOCK;
                let nt = piece.map(t);
                let npts = (nt * CLOCK).round();
                if npts < 0.0 || npts > u32::MAX as f64 {
                    ok = false;
                }
                let npts = npts.clamp(0.0, u32::MAX as f64) as u32;
                let ndts = if s.dts == 0 {
                    0
                } else {
                    let lead = s.pts as i64 - s.dts as i64;
                    (npts as i64 - lead).clamp(0, u32::MAX as i64) as u32
                };
                v.push(Segment {
                    pts: npts,
                    dts: ndts,
                    kind: s.kind,
                    data: s.data.clone(),
                });
            }
            mapped.push(v);
        }
        if !ok {
            rep.dropped += n_ds;
            continue;
        }
        if a < piece.src_start || b >= piece.src_end {
            rep.clamped += 1;
        }
        rep.epochs += 1;
        rep.events_out += n_ds;
        for ds in mapped {
            for s in ds {
                s.write(&mut out);
            }
        }
    }
    Ok((out, rep))
}
