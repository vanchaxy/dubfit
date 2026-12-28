use std::path::PathBuf;

#[derive(Debug, thiserror::Error)]
pub enum ProbeError {
    #[error(transparent)]
    Tool(#[from] tools::ToolError),
    #[error(transparent)]
    Process(#[from] tools::ProcessError),
    #[error(transparent)]
    Pcm(#[from] pcm::PcmError),
    #[error("parsing {what}: {source}")]
    Json {
        what: &'static str,
        #[source]
        source: serde_json::Error,
    },
    #[error("I/O on {}: {source}", path.display())]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("stream {index}: {message}")]
    Stream { index: u32, message: String },
    #[error("indexing {}: {source}", path.display())]
    Bitstream {
        path: PathBuf,
        #[source]
        source: bitstream::Error,
    },
}

pub(crate) fn io_err(path: &std::path::Path) -> impl FnOnce(std::io::Error) -> ProbeError + '_ {
    move |e| ProbeError::Io {
        path: path.to_owned(),
        source: e,
    }
}
