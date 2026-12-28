//! Render executor: patches are encoded in parallel from the intended
//! output PCM, then everything is spliced from whole units by
//! `bitstream::Splicer`, and the result is re-scanned.

use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::Instant;

use bitstream::{FrameIndex, SpliceReport, Splicer};
use encode::{Calibration, EncodeParams, EncodedPatch, Encoder, PatchSpan, encode_patch};
use patch::OutputModel;
use serde::{Deserialize, Serialize};

use crate::error::RenderError;
use crate::plan::{Plan, Unit};

pub struct RenderInputs<'a> {
    pub plan: &'a Plan,
    pub dub_data: &'a [u8],
    pub dub_index: &'a FrameIndex,
    pub model: &'a OutputModel<'a>,
    pub encoder: &'a dyn Encoder,
    pub calibration: &'a Calibration,
    pub params: &'a EncodeParams,
    /// One silence unit (required when the plan has Silence units).
    pub silence: Option<&'a [u8]>,
    /// Scratch folder for patch WAVs and encodes.
    pub scratch: &'a Path,
    pub threads: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PatchRecord {
    pub unit: usize,
    pub span: PatchSpan,
    pub produced_units: usize,
    pub kept_bytes: usize,
    pub command: String,
    pub encoder_output: String,
    pub secs: f64,
}

#[derive(Debug, Clone)]
pub struct RenderOutput {
    pub bytes: Vec<u8>,
    pub splice: SpliceReport,
    pub patches: Vec<PatchRecord>,
    pub secs: f64,
}

type PatchResult = Result<(EncodedPatch, f64), RenderError>;

/// Half the cores, at least one (deew's own default).
pub fn default_threads() -> usize {
    std::thread::available_parallelism()
        .map(|n| n.get() / 2)
        .unwrap_or(1)
        .max(1)
}

pub fn execute(inp: &RenderInputs<'_>) -> Result<RenderOutput, RenderError> {
    let t0 = Instant::now();
    let plan = inp.plan;
    let n = plan.frame_samples;
    let jobs: Vec<(usize, PatchSpan)> = plan
        .patches()
        .map(|(i, u)| {
            let o = u.out();
            (
                i,
                PatchSpan {
                    a: o.start,
                    b: o.end,
                    pre: plan.settings.pre_roll,
                    post: plan.settings.post_roll,
                },
            )
        })
        .collect();
    let results: Mutex<Vec<(usize, PatchResult)>> = Mutex::new(Vec::new());
    let next_job = AtomicUsize::new(0);
    let render = |s: i64, frames: usize| inp.model.render(s, frames);
    std::thread::scope(|scope| {
        for _ in 0..inp.threads.max(1) {
            scope.spawn(|| {
                while let Some(&(i, span)) = jobs.get(next_job.fetch_add(1, Ordering::Relaxed)) {
                    let t = Instant::now();
                    let r = encode_patch(
                        inp.encoder,
                        inp.calibration,
                        inp.params,
                        span,
                        &render,
                        inp.scratch,
                        &format!("patch-{i:04}"),
                    )
                    .map(|p| (p, t.elapsed().as_secs_f64()))
                    .map_err(RenderError::from);
                    results
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .push((i, r));
                }
            });
        }
    });
    let results = results.into_inner().unwrap_or_else(PoisonError::into_inner);
    let mut encoded: Vec<(usize, EncodedPatch, f64)> = Vec::with_capacity(results.len());
    for (i, r) in results {
        let (p, secs) = r?;
        encoded.push((i, p, secs));
    }
    encoded.sort_by_key(|e| e.0);

    let mut sp = Splicer::new(inp.dub_data, inp.dub_index);
    let sources = encoded
        .iter()
        .map(|(_, p, _)| sp.add_source(&p.bytes, &p.index))
        .collect::<Result<Vec<_>, _>>()?;
    let mut next_patch = 0usize;
    for u in &plan.units {
        match u {
            Unit::Copy { dub, .. } => {
                sp.copy(dub.start as usize..dub.end as usize);
            }
            Unit::Silence { out } => {
                let s = inp.silence.ok_or_else(|| {
                    RenderError::Plan("the plan has silence but no silence unit was given".into())
                })?;
                sp.repeat(s, (out.end - out.start) as u32);
            }
            Unit::Patch { out, .. } => {
                let (_, p, _) = &encoded[next_patch];
                let units = p.index.units.len();
                if units as i64 != out.end - out.start {
                    return Err(RenderError::Plan(format!(
                        "patch for frames {out:?} has {units} units"
                    )));
                }
                sp.copy_from(sources[next_patch], 0..units);
                next_patch += 1;
            }
        }
    }
    let (bytes, splice) = sp.to_vec()?;
    if splice.samples != plan.out_frames as u64 * n as u64 {
        return Err(RenderError::Plan(format!(
            "spliced {} samples, planned {}",
            splice.samples,
            plan.out_frames as u64 * n as u64
        )));
    }
    let patches = encoded
        .into_iter()
        .map(|(i, p, secs)| PatchRecord {
            unit: i,
            span: p.span,
            produced_units: p.produced_units,
            kept_bytes: p.bytes.len(),
            command: p.log.command,
            encoder_output: p.log.output_tail,
            secs,
        })
        .collect();
    Ok(RenderOutput {
        bytes,
        splice,
        patches,
        secs: t0.elapsed().as_secs_f64(),
    })
}
