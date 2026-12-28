//! Library side of the `dubfit` CLI. The pipeline lives in `dubfit-core`;
//! these re-exports keep the `cli::pipeline` / `cli::release` paths short.

pub mod approver;
pub mod timearg;

pub use dubfit_core::{pipeline, release};
