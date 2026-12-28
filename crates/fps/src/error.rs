use std::path::PathBuf;

#[derive(Debug, thiserror::Error)]
pub enum FpsError {
    #[error("unsupported: {0}")]
    Unsupported(String),
    #[error("{0}")]
    Plan(String),
    #[error("I/O on {path}: {source}")]
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error(transparent)]
    Pcm(#[from] pcm::PcmError),
    #[error(transparent)]
    Resample(#[from] resample::ResampleError),
    #[error(transparent)]
    Encode(#[from] encode::EncodeError),
    #[error(transparent)]
    Patch(#[from] patch::PatchError),
    #[error(transparent)]
    Probe(#[from] probe::ProbeError),
    #[error(transparent)]
    Tool(#[from] tools::ToolError),
    #[error(transparent)]
    Process(#[from] tools::ProcessError),
    #[error(transparent)]
    Bitstream(#[from] bitstream::Error),
}

pub(crate) fn io_err(path: &std::path::Path) -> impl FnOnce(std::io::Error) -> FpsError + '_ {
    move |source| FpsError::Io {
        path: path.to_owned(),
        source,
    }
}
