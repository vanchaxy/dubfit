use std::path::PathBuf;

#[derive(Debug, thiserror::Error)]
pub enum MuxError {
    #[error("{0}")]
    Parse(String),
    #[error("{0}")]
    Spec(String),
    #[error("mkvmerge -J of {path}: {message}")]
    Identify { path: PathBuf, message: String },
    #[error("{tool} failed (exit {code:?}): {tail}")]
    Tool {
        tool: String,
        code: Option<i32>,
        tail: String,
    },
    #[error(transparent)]
    ToolMissing(#[from] tools::ToolError),
    #[error(transparent)]
    Process(#[from] tools::ProcessError),
    #[error("I/O on {0}: {1}")]
    Io(PathBuf, std::io::Error),
}
