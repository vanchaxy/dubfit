use thiserror::Error;

#[derive(Debug, Error)]
pub enum EdlError {
    #[error("invalid EDL: {0}")]
    Invalid(String),
    #[error("cannot derive an EDL: {0}")]
    Derive(String),
    #[error("op rejected: {0}")]
    Op(String),
}
