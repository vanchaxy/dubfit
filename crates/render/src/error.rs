use thiserror::Error;

#[derive(Debug, Error)]
pub enum RenderError {
    #[error("plan: {0}")]
    Plan(String),
    #[error("unsupported: {0}")]
    Unsupported(String),
    #[error(transparent)]
    Edl(#[from] edl::EdlError),
    #[error(transparent)]
    Encode(#[from] encode::EncodeError),
    #[error("splice: {0}")]
    Bitstream(#[from] bitstream::Error),
}
