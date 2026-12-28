use std::path::PathBuf;

use thiserror::Error;

#[derive(Debug, Error)]
pub enum EncodeError {
    #[error(transparent)]
    Tool(#[from] tools::ToolError),
    #[error(transparent)]
    Process(#[from] tools::ProcessError),
    #[error(transparent)]
    Pcm(#[from] pcm::PcmError),
    #[error("bitstream: {0}")]
    Bitstream(#[from] bitstream::Error),
    #[error("{path}: {source}")]
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("json: {0}")]
    Json(#[from] serde_json::Error),
    #[error("unsupported: {0}")]
    Unsupported(String),
    #[error("encoder output: {0}")]
    Output(String),
    #[error("calibration failed: {0}")]
    Calibration(String),
}

pub(crate) fn io_err(path: &std::path::Path) -> impl FnOnce(std::io::Error) -> EncodeError + '_ {
    move |source| EncodeError::Io {
        path: path.to_owned(),
        source,
    }
}
