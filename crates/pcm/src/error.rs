use std::path::{Path, PathBuf};

#[derive(Debug, thiserror::Error)]
pub enum PcmError {
    #[error("I/O on {}: {source}", path.display())]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("{}: {message}", path.display())]
    Format { path: PathBuf, message: String },
    #[error(transparent)]
    Tool(#[from] tools::ToolError),
    #[error(transparent)]
    Process(#[from] tools::ProcessError),
    #[error("{tool} finished but wrote no output to {}", path.display())]
    NoOutput { tool: String, path: PathBuf },
}

pub(crate) fn io_err(path: &Path) -> impl FnOnce(std::io::Error) -> PcmError + '_ {
    move |e| PcmError::Io {
        path: path.to_owned(),
        source: e,
    }
}

pub(crate) fn format_err(path: &Path, message: impl Into<String>) -> PcmError {
    PcmError::Format {
        path: path.to_owned(),
        message: message.into(),
    }
}
