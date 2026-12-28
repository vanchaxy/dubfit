use std::path::PathBuf;

#[derive(Debug, thiserror::Error)]
pub enum SubsError {
    #[error("{0}")]
    Format(String),
    #[error("I/O on {0}: {1}")]
    Io(PathBuf, std::io::Error),
}
