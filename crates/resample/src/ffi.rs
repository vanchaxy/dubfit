//! Raw libsoxr bindings (only what [`crate::Resampler`] needs) and the
//! owning handle. Every `unsafe` block in the crate is here or in `lib.rs`
//! and carries a SAFETY note.
#![allow(
    unsafe_code,
    reason = "raw libsoxr bindings; every block has a SAFETY note"
)]

use std::ffi::{CStr, c_char, c_uint, c_ulong, c_void};

use crate::Quality;

type SoxrT = *mut c_void;
type SoxrError = *const c_char;

#[repr(C)]
struct IoSpec {
    itype: c_uint,
    otype: c_uint,
    scale: f64,
    e: *mut c_void,
    flags: c_ulong,
}

#[repr(C)]
struct QualitySpec {
    precision: f64,
    phase_response: f64,
    passband_end: f64,
    stopband_begin: f64,
    e: *mut c_void,
    flags: c_ulong,
}

#[repr(C)]
struct RuntimeSpec {
    log2_min_dft_size: c_uint,
    log2_large_dft_size: c_uint,
    coef_size_kbytes: c_uint,
    num_threads: c_uint,
    e: *mut c_void,
    flags: c_ulong,
}

const SOXR_FLOAT32_I: c_uint = 0;
const SOXR_VHQ: c_ulong = 6;
const SOXR_HQ: c_ulong = 4;
const SOXR_LINEAR_PHASE: c_ulong = 0x00;
const SOXR_STEEP_FILTER: c_ulong = 0x40;
const SOXR_HI_PREC_CLOCK: c_ulong = 8;
const SOXR_DOUBLE_PRECISION: c_ulong = 16;
const SOXR_ROLLOFF_SMALL: c_ulong = 0;

unsafe extern "C" {
    fn soxr_create(
        input_rate: f64,
        output_rate: f64,
        num_channels: c_uint,
        err: *mut SoxrError,
        io: *const IoSpec,
        q: *const QualitySpec,
        rt: *const RuntimeSpec,
    ) -> SoxrT;
    fn soxr_process(
        s: SoxrT,
        input: *const c_void,
        ilen: usize,
        idone: *mut usize,
        out: *mut c_void,
        olen: usize,
        odone: *mut usize,
    ) -> SoxrError;
    fn soxr_delete(s: SoxrT);
    fn soxr_engine(s: SoxrT) -> *const c_char;
    fn soxr_quality_spec(recipe: c_ulong, flags: c_ulong) -> QualitySpec;
    fn soxr_io_spec(itype: c_uint, otype: c_uint) -> IoSpec;
    fn soxr_runtime_spec(num_threads: c_uint) -> RuntimeSpec;
}

fn err_text(e: SoxrError) -> Option<String> {
    if e.is_null() {
        None
    } else {
        // SAFETY: libsoxr errors are static NUL-terminated strings.
        Some(unsafe { CStr::from_ptr(e) }.to_string_lossy().into_owned())
    }
}

/// Owning soxr handle.
pub(crate) struct Soxr {
    ptr: SoxrT,
    channels: usize,
}

impl Soxr {
    pub(crate) fn create(
        in_rate: f64,
        out_rate: f64,
        channels: usize,
        quality: Quality,
    ) -> Result<Self, String> {
        let (recipe, flags) = match quality {
            Quality::VeryHighSteep => (
                SOXR_VHQ | SOXR_LINEAR_PHASE | SOXR_STEEP_FILTER,
                SOXR_ROLLOFF_SMALL | SOXR_HI_PREC_CLOCK | SOXR_DOUBLE_PRECISION,
            ),
            Quality::High => (SOXR_HQ | SOXR_LINEAR_PHASE, SOXR_ROLLOFF_SMALL),
        };
        let mut err: SoxrError = std::ptr::null();
        // SAFETY: plain value-returning constructors; the spec structs are
        // passed by pointer and only read during `soxr_create`.
        let ptr = unsafe {
            let q = soxr_quality_spec(recipe, flags);
            let io = soxr_io_spec(SOXR_FLOAT32_I, SOXR_FLOAT32_I);
            let rt = soxr_runtime_spec(1);
            soxr_create(
                in_rate,
                out_rate,
                channels as c_uint,
                &mut err,
                &io,
                &q,
                &rt,
            )
        };
        if let Some(e) = err_text(err) {
            if !ptr.is_null() {
                // SAFETY: `ptr` came from `soxr_create` and is not used again.
                unsafe { soxr_delete(ptr) };
            }
            return Err(e);
        }
        if ptr.is_null() {
            return Err("soxr_create returned NULL".into());
        }
        Ok(Self { ptr, channels })
    }

    pub(crate) fn engine(&self) -> *const c_char {
        // SAFETY: `self.ptr` is a live handle.
        unsafe { soxr_engine(self.ptr) }
    }

    /// One `soxr_process` call; `input = None` flushes. Returns
    /// `(input frames used, output frames written)`.
    pub(crate) fn process(
        &mut self,
        input: Option<&[f32]>,
        ilen: usize,
        out: &mut [f32],
    ) -> Result<(usize, usize), String> {
        let ch = self.channels;
        let olen = out.len() / ch;
        let (ip, il) = match input {
            Some(i) => {
                assert!(i.len() >= ilen * ch);
                (i.as_ptr() as *const c_void, ilen)
            }
            None => (std::ptr::null(), 0),
        };
        let (mut idone, mut odone) = (0usize, 0usize);
        // SAFETY: the input slice holds at least `il·ch` samples and the
        // output slice `olen·ch`; libsoxr reads/writes within those bounds
        // and keeps no pointer past the call.
        let e = unsafe {
            soxr_process(
                self.ptr,
                ip,
                il,
                &mut idone,
                out.as_mut_ptr() as *mut c_void,
                olen,
                &mut odone,
            )
        };
        match err_text(e) {
            Some(e) => Err(e),
            None => Ok((idone, odone)),
        }
    }
}

impl Drop for Soxr {
    fn drop(&mut self) {
        // SAFETY: `ptr` is a live handle owned by `self`.
        unsafe { soxr_delete(self.ptr) };
    }
}
