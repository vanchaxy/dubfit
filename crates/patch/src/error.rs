use thiserror::Error;

#[derive(Debug, Error)]
pub enum PatchError {
    #[error("channel matching: {0}")]
    Channels(String),
    #[error("{0}")]
    Unsupported(String),
    #[error("gain estimation: {0}")]
    Gain(String),
    #[error(transparent)]
    Edl(#[from] edl::EdlError),
}
